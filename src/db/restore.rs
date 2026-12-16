use crate::config::DatabaseTarget;
use crate::db::psql_command;
use crate::error::{Result, SupamigrateError};
use std::io::Write;
use std::process::{Command, Output, Stdio};
use tracing::{debug, info};

pub struct PgRestore {
    target: DatabaseTarget,
}

impl PgRestore {
    pub fn new(target: DatabaseTarget) -> Self {
        Self { target }
    }

    /// Check if psql is available
    pub fn check_available() -> Result<()> {
        let output = Command::new("psql").arg("--version").output();

        match output {
            Ok(o) if o.status.success() => {
                let version = String::from_utf8_lossy(&o.stdout);
                debug!("Found psql: {}", version.trim());
                Ok(())
            }
            _ => Err(SupamigrateError::PsqlNotFound),
        }
    }

    /// Build the base psql restore command with fail-fast error handling.
    fn build_command(&self) -> Command {
        psql_command(&self.target)
    }

    fn failure_error(output: &Output) -> SupamigrateError {
        let stderr = String::from_utf8_lossy(&output.stderr).trim().to_string();
        let detail = if stderr.is_empty() {
            format!("psql exited with {}", output.status)
        } else {
            stderr
        };
        SupamigrateError::PsqlFailed(detail)
    }

    fn spawn_error(error: &std::io::Error) -> SupamigrateError {
        if error.kind() == std::io::ErrorKind::NotFound {
            SupamigrateError::PsqlNotFound
        } else {
            SupamigrateError::PsqlFailed(format!("Failed to start psql: {error}"))
        }
    }

    /// Restore from SQL string through psql stdin.
    ///
    /// `ON_ERROR_STOP=1` is set, so any SQL error makes psql exit non-zero and
    /// the restore fails instead of silently reporting success.
    pub fn restore_from_string(&self, sql: &str) -> Result<()> {
        Self::check_available()?;

        info!(
            "Starting database restore to {}...",
            self.target.description()
        );

        let mut cmd = self.build_command();
        cmd.stdin(Stdio::piped())
            .stdout(Stdio::null())
            .stderr(Stdio::piped());

        let mut child = cmd.spawn().map_err(|error| Self::spawn_error(&error))?;
        let mut stdin = child
            .stdin
            .take()
            .ok_or_else(|| SupamigrateError::PsqlFailed("psql stdin was not piped".to_string()))?;

        let (output, write_outcome) = std::thread::scope(|scope| {
            let writer = scope.spawn(move || stdin.write_all(sql.as_bytes()));
            let output = child.wait_with_output();
            let write_outcome = writer
                .join()
                .unwrap_or_else(|_| Err(std::io::Error::other("psql stdin writer panicked")));
            (output, write_outcome)
        });

        let output = output
            .map_err(|e| SupamigrateError::PsqlFailed(format!("Failed to wait for psql: {e}")))?;
        if !output.status.success() {
            return Err(Self::failure_error(&output));
        }
        write_outcome.map_err(|e| {
            SupamigrateError::PsqlFailed(format!("Failed to send SQL to psql: {e}"))
        })?;

        info!("Database restore completed");
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::ProjectConfig;

    fn restore() -> PgRestore {
        let project = ProjectConfig {
            project_ref: "abcdefghijklmnop".to_string(),
            db_password: "secret-value".to_string(),
            service_key: None,
            db_host: Some("db.example.com".to_string()),
            db_port: Some(5433),
            db_user: Some("postgres.abcdefghijklmnop".to_string()),
            api_url: None,
            access_token: None,
        };
        PgRestore::new(project.database_target())
    }

    #[test]
    fn restore_command_uses_on_error_stop_and_hides_password() {
        let cmd = restore().build_command();
        let args: Vec<String> = cmd
            .get_args()
            .map(|arg| arg.to_string_lossy().into_owned())
            .collect();
        assert!(args
            .windows(2)
            .any(|pair| pair[0] == "-v" && pair[1] == "ON_ERROR_STOP=1"));
        assert!(args.iter().any(|arg| arg == "-X"));
        assert!(args.iter().any(|arg| arg == "--no-password"));
        assert!(!args.iter().any(|arg| arg.contains("secret-value")));
        assert!(cmd.get_envs().any(|(key, value)| {
            key.to_str() == Some("PGPASSWORD")
                && value.and_then(|v| v.to_str()) == Some("secret-value")
        }));
    }
}
