use crate::config::DatabaseTarget;
use crate::db::psql_query;
use crate::error::{Result, SupamigrateError};
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use tracing::{debug, info, warn};

pub struct PgDump {
    target: DatabaseTarget,
    binary_path: PathBuf,
    excluded_schemas: Vec<String>,
    excluded_tables: Vec<String>,
    schema_only: bool,
    data_only: bool,
}

/// Query remote server for PostgreSQL major version using the safe psql wrapper.
fn get_server_version(target: &DatabaseTarget) -> Option<u32> {
    let output = psql_query(target, "SHOW server_version_num").ok()?;

    // server_version_num returns e.g. "150001" for 15.0.1
    // Major version = first 2 digits for PG >= 10
    let version_num: u32 = output.trim().parse().ok()?;
    Some(version_num / 10_000) // 150001 -> 15
}

/// Find pg_dump binary compatible with server version
fn find_compatible_pg_dump(server_major: u32) -> PathBuf {
    // Check versions from exact match up to +3 (pg_dump is forward-compatible)
    let versions_to_try: Vec<u32> = (server_major..=server_major + 3).collect();

    for version in versions_to_try {
        let paths = if cfg!(target_os = "macos") {
            vec![
                // Apple Silicon Homebrew
                format!("/opt/homebrew/opt/postgresql@{}/bin/pg_dump", version),
                // Intel Homebrew
                format!("/usr/local/opt/postgresql@{}/bin/pg_dump", version),
                // Postgres.app
                format!(
                    "/Applications/Postgres.app/Contents/Versions/{}/bin/pg_dump",
                    version
                ),
            ]
        } else {
            // Linux paths
            vec![
                format!("/usr/lib/postgresql/{}/bin/pg_dump", version),
                format!("/usr/pgsql-{}/bin/pg_dump", version),
            ]
        };

        for path in paths {
            if Path::new(&path).exists() {
                debug!("Found compatible pg_dump v{} at: {}", version, path);
                return PathBuf::from(path);
            }
        }
    }

    // Fall back to PATH
    debug!("No version-specific pg_dump found, using PATH");
    PathBuf::from("pg_dump")
}

impl PgDump {
    pub fn new(target: DatabaseTarget) -> Self {
        // Try to auto-detect compatible pg_dump
        let binary_path = match get_server_version(&target) {
            Some(major) => {
                info!("Detected PostgreSQL server version: {}", major);
                find_compatible_pg_dump(major)
            }
            None => {
                warn!("Could not detect server version, using pg_dump from PATH");
                PathBuf::from("pg_dump")
            }
        };

        Self {
            target,
            binary_path,
            excluded_schemas: Vec::new(),
            excluded_tables: Vec::new(),
            schema_only: false,
            data_only: false,
        }
    }

    #[cfg(test)]
    fn with_binary(target: DatabaseTarget, binary_path: PathBuf) -> Self {
        Self {
            target,
            binary_path,
            excluded_schemas: Vec::new(),
            excluded_tables: Vec::new(),
            schema_only: false,
            data_only: false,
        }
    }

    pub fn exclude_schemas(mut self, schemas: Vec<String>) -> Self {
        self.excluded_schemas = schemas;
        self
    }

    pub fn exclude_tables(mut self, tables: Vec<String>) -> Self {
        self.excluded_tables = tables;
        self
    }

    pub fn schema_only(mut self, value: bool) -> Self {
        self.schema_only = value;
        self
    }

    pub fn data_only(mut self, value: bool) -> Self {
        self.data_only = value;
        self
    }

    fn validate(&self) -> Result<()> {
        if self.schema_only && self.data_only {
            return Err(SupamigrateError::PgDumpFailed(
                "schema-only and data-only cannot be used together".to_string(),
            ));
        }
        Ok(())
    }

    /// Build the pg_dump command. Credentials are passed through the
    /// environment by `DatabaseTarget::configure`, never through argv.
    fn build_command(&self) -> Command {
        let mut cmd = Command::new(&self.binary_path);
        self.target.configure(&mut cmd);

        if !self.data_only {
            cmd.arg("--clean").arg("--if-exists");
        }
        cmd.arg("--quote-all-identifiers");

        if self.schema_only {
            cmd.arg("--schema-only");
        }
        if self.data_only {
            cmd.arg("--data-only");
        }

        // Exclude storage.objects data (storage schema is normally excluded too)
        cmd.arg("--exclude-table-data=storage.objects");

        // pg_dump patterns are not regexes: pass each schema as its own flag.
        for schema in &self.excluded_schemas {
            let schema = schema.trim();
            if !schema.is_empty() {
                cmd.arg("--exclude-schema").arg(schema);
            }
        }

        for table in &self.excluded_tables {
            let table = table.trim();
            if !table.is_empty() {
                cmd.arg("--exclude-table").arg(table);
            }
        }

        cmd.arg("--schema=*");
        cmd
    }

    /// Check if pg_dump is available
    pub fn check_available(&self) -> Result<()> {
        let output = Command::new(&self.binary_path).arg("--version").output();

        match output {
            Ok(o) if o.status.success() => {
                let version = String::from_utf8_lossy(&o.stdout);
                debug!(
                    "Using pg_dump: {} ({})",
                    self.binary_path.display(),
                    version.trim()
                );
                Ok(())
            }
            _ => Err(SupamigrateError::PgDumpNotFound),
        }
    }

    /// Stream a database dump into any writer without buffering the whole dump in memory.
    pub fn dump_to_writer<W: Write>(&self, mut writer: W) -> Result<()> {
        self.check_available()?;
        self.validate()?;

        info!(
            "Starting database dump from {}...",
            self.target.description()
        );

        let mut cmd = self.build_command();
        cmd.stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());

        let mut child = cmd.spawn().map_err(|e| {
            if e.kind() == std::io::ErrorKind::NotFound {
                SupamigrateError::PgDumpNotFound
            } else {
                SupamigrateError::PgDumpFailed(format!("Failed to start pg_dump: {e}"))
            }
        })?;

        let mut stdout = child.stdout.take().ok_or_else(|| {
            SupamigrateError::PgDumpFailed("pg_dump stdout was not piped".to_string())
        })?;
        let stderr = child.stderr.take().ok_or_else(|| {
            SupamigrateError::PgDumpFailed("pg_dump stderr was not piped".to_string())
        })?;

        let stderr_handle = std::thread::spawn(move || {
            let mut stderr = stderr;
            let mut buffer = Vec::new();
            let _ = stderr.read_to_end(&mut buffer);
            buffer
        });

        let copy_result = std::io::copy(&mut stdout, &mut writer);
        if copy_result.is_err() {
            let _ = child.kill();
        }
        let status = child.wait().map_err(|e| {
            SupamigrateError::PgDumpFailed(format!("Failed to wait for pg_dump: {e}"))
        })?;
        let stderr_bytes = stderr_handle.join().unwrap_or_default();
        let stderr = String::from_utf8_lossy(&stderr_bytes).trim().to_string();

        match copy_result {
            Ok(_) => {
                if !status.success() {
                    return Err(SupamigrateError::PgDumpFailed(if stderr.is_empty() {
                        format!("pg_dump exited with {status}")
                    } else {
                        stderr
                    }));
                }
                writer.flush()?;
                if !stderr.is_empty() {
                    debug!("pg_dump warnings: {}", stderr);
                }
            }
            Err(error) => {
                if !status.success() && !stderr.is_empty() {
                    return Err(SupamigrateError::PgDumpFailed(stderr));
                }
                return Err(SupamigrateError::PgDumpFailed(format!(
                    "Failed to write dump output: {error}"
                )));
            }
        }

        info!("Database dump completed");
        Ok(())
    }

    /// Execute pg_dump and write to a private file.
    pub fn dump_to_file(&self, output_path: &Path) -> Result<()> {
        let file = crate::util::create_private_file(output_path)?;
        let mut writer = std::io::BufWriter::new(file);
        self.dump_to_writer(&mut writer)?;
        writer.flush()?;
        info!("Database dump saved to: {}", output_path.display());
        Ok(())
    }

    /// Execute pg_dump and return SQL as string
    pub fn dump_to_string(&self) -> Result<String> {
        let mut buffer = Vec::new();
        self.dump_to_writer(&mut buffer)?;
        String::from_utf8(buffer).map_err(|_| {
            SupamigrateError::PgDumpFailed("pg_dump output was not valid UTF-8".to_string())
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::ProjectConfig;

    fn target() -> DatabaseTarget {
        ProjectConfig {
            project_ref: "abcdefghijklmnop".to_string(),
            db_password: "p@ss:w/rd with spaces".to_string(),
            service_key: None,
            db_host: Some("aws-0-eu-central-1.pooler.supabase.com".to_string()),
            db_port: Some(5432),
            db_user: Some("postgres.abcdefghijklmnop".to_string()),
            api_url: None,
            access_token: None,
        }
        .database_target()
    }

    fn dump() -> PgDump {
        PgDump::with_binary(target(), PathBuf::from("pg_dump"))
    }

    fn args(cmd: &Command) -> Vec<String> {
        cmd.get_args()
            .map(|arg| arg.to_string_lossy().into_owned())
            .collect()
    }

    #[test]
    fn passes_each_excluded_schema_as_a_separate_flag() {
        let cmd = dump()
            .exclude_schemas(vec![
                "storage".to_string(),
                "auth".to_string(),
                " ".to_string(),
            ])
            .build_command();
        let args = args(&cmd);
        assert!(args
            .windows(2)
            .any(|pair| pair[0] == "--exclude-schema" && pair[1] == "storage"));
        assert!(args
            .windows(2)
            .any(|pair| pair[0] == "--exclude-schema" && pair[1] == "auth"));
        assert!(!args.iter().any(|arg| arg.contains("storage|auth")));
        assert_eq!(
            args.iter()
                .filter(|arg| arg.as_str() == "--exclude-schema")
                .count(),
            2
        );
    }

    #[test]
    fn data_only_does_not_use_clean_flags() {
        let args = args(&dump().data_only(true).build_command());
        assert!(!args.iter().any(|arg| arg == "--clean"));
        assert!(!args.iter().any(|arg| arg == "--if-exists"));
        assert!(args.iter().any(|arg| arg == "--data-only"));
        assert!(!args.iter().any(|arg| arg == "--schema-only"));
    }

    #[test]
    fn schema_only_uses_clean_flags_and_schema_only() {
        let args = args(&dump().schema_only(true).build_command());
        assert!(args.iter().any(|arg| arg == "--clean"));
        assert!(args.iter().any(|arg| arg == "--if-exists"));
        assert!(args.iter().any(|arg| arg == "--schema-only"));
        assert!(!args.iter().any(|arg| arg == "--data-only"));
    }

    #[test]
    fn schema_and_data_only_cannot_be_combined() {
        assert!(dump().schema_only(true).data_only(true).validate().is_err());
    }

    #[test]
    fn credentials_stay_out_of_argv_and_use_pgpassword() {
        let cmd = dump().build_command();
        let args = args(&cmd);
        assert!(!args.iter().any(|arg| arg.contains("p@ss")));
        assert!(args.iter().any(|arg| arg == "--no-password"));
        assert!(args.iter().any(|arg| arg == "--host"));
        assert!(args
            .iter()
            .any(|arg| arg == "aws-0-eu-central-1.pooler.supabase.com"));
        let envs: Vec<_> = cmd.get_envs().collect();
        assert!(envs.iter().any(|(key, value)| {
            key.to_str() == Some("PGPASSWORD")
                && value.and_then(|v| v.to_str()) == Some("p@ss:w/rd with spaces")
        }));
    }
}
