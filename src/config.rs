use crate::error::{Result, SupamigrateError};
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::fmt;
use std::path::Path;
use std::process::Command;

const DEFAULT_CONFIG_PATHS: &[&str] = &[
    "./supamigrate.toml",
    "~/.config/supamigrate/config.toml",
    "~/.supamigrate.toml",
];

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct Config {
    #[serde(default)]
    pub projects: HashMap<String, ProjectConfig>,

    #[serde(default)]
    pub defaults: DefaultsConfig,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ProjectConfig {
    /// Supabase project reference (e.g., "abcdefghijklmnop")
    pub project_ref: String,

    /// Database password
    pub db_password: String,

    /// Service role key (required for storage operations)
    #[serde(skip_serializing_if = "Option::is_none")]
    pub service_key: Option<String>,

    /// Custom database host (defaults to db.{project_ref}.supabase.co)
    #[serde(skip_serializing_if = "Option::is_none")]
    pub db_host: Option<String>,

    /// Custom database port (defaults to 5432)
    #[serde(skip_serializing_if = "Option::is_none")]
    pub db_port: Option<u16>,

    /// Custom database user (defaults to postgres; Supabase pooler uses postgres.{project_ref})
    #[serde(skip_serializing_if = "Option::is_none")]
    pub db_user: Option<String>,

    /// Custom API URL (defaults to https://{project_ref}.supabase.co)
    #[serde(skip_serializing_if = "Option::is_none")]
    pub api_url: Option<String>,

    /// Personal access token (required for edge functions and secrets operations)
    /// Generate at: <https://supabase.com/dashboard/account/tokens>
    #[serde(skip_serializing_if = "Option::is_none")]
    pub access_token: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DefaultsConfig {
    /// Default number of parallel storage transfers
    #[serde(default = "default_parallel")]
    pub parallel_transfers: usize,

    /// Default schemas to exclude
    #[serde(default = "default_excluded_schemas")]
    pub excluded_schemas: Vec<String>,

    /// Compress backups by default
    #[serde(default = "default_compress")]
    pub compress_backups: bool,
}

impl Default for DefaultsConfig {
    fn default() -> Self {
        Self {
            parallel_transfers: default_parallel(),
            excluded_schemas: default_excluded_schemas(),
            compress_backups: default_compress(),
        }
    }
}

fn default_parallel() -> usize {
    4
}

fn default_compress() -> bool {
    true
}

fn default_excluded_schemas() -> Vec<String> {
    vec![
        "extensions".to_string(),
        "graphql".to_string(),
        "graphql_public".to_string(),
        "net".to_string(),
        "pgbouncer".to_string(),
        "pgsodium".to_string(),
        "pgsodium_masks".to_string(),
        "realtime".to_string(),
        "supabase_functions".to_string(),
        "storage".to_string(),
        "auth".to_string(),
        "pg_*".to_string(),
        "information_schema".to_string(),
    ]
}

/// Connection parameters for psql/pg_dump. The password is only passed through
/// the `PGPASSWORD` environment variable, never through argv or logs.
#[derive(Clone)]
pub struct DatabaseTarget {
    host: String,
    port: u16,
    user: String,
    password: String,
    database: String,
}

impl DatabaseTarget {
    /// Apply connection settings to a psql or pg_dump command.
    pub fn configure(&self, cmd: &mut Command) {
        cmd.env("PGPASSWORD", &self.password)
            .env("PGAPPNAME", "supamigrate")
            .env("PGCONNECT_TIMEOUT", "15")
            .arg("--host")
            .arg(&self.host)
            .arg("--port")
            .arg(self.port.to_string())
            .arg("--username")
            .arg(&self.user)
            .arg("--dbname")
            .arg(&self.database)
            .arg("--no-password");
    }

    /// Safe description for logs. Never includes the password.
    pub fn description(&self) -> String {
        format!(
            "{}@{}/{}:{}",
            self.user, self.database, self.host, self.port
        )
    }
}

impl fmt::Debug for DatabaseTarget {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("DatabaseTarget")
            .field("host", &self.host)
            .field("port", &self.port)
            .field("user", &self.user)
            .field("database", &self.database)
            .field("password", &"<redacted>")
            .finish()
    }
}

impl Config {
    /// Load config from file or default locations
    pub fn load(path: Option<&Path>) -> Result<Self> {
        if let Some(p) = path {
            return Self::load_from_path(p);
        }

        // Try default locations
        for default_path in DEFAULT_CONFIG_PATHS {
            let expanded = shellexpand::tilde(default_path);
            let path = Path::new(expanded.as_ref());
            if path.exists() {
                return Self::load_from_path(path);
            }
        }

        // Return default config if no file found
        Ok(Self::default())
    }

    fn load_from_path(path: &Path) -> Result<Self> {
        let content = std::fs::read_to_string(path).map_err(|e| {
            SupamigrateError::Config(format!(
                "Failed to read config file '{}': {}",
                path.display(),
                e
            ))
        })?;
        let config: Config = toml::from_str(&content).map_err(|e| {
            SupamigrateError::Config(format!(
                "Failed to parse config file '{}': {}",
                path.display(),
                e
            ))
        })?;
        config.validate()?;
        Ok(config)
    }

    fn validate(&self) -> Result<()> {
        if self.defaults.parallel_transfers == 0 {
            return Err(SupamigrateError::Config(
                "defaults.parallel_transfers must be at least 1".to_string(),
            ));
        }
        for (alias, project) in &self.projects {
            if project.project_ref.trim().is_empty() {
                return Err(SupamigrateError::Config(format!(
                    "projects.{alias}.project_ref cannot be empty"
                )));
            }
        }
        Ok(())
    }

    /// Save config to file with owner-only permissions.
    pub fn save(&self, path: &Path) -> Result<()> {
        let content = toml::to_string_pretty(self)?;
        crate::util::write_private_file(path, content)?;
        Ok(())
    }

    /// Get project config by alias or project_ref
    pub fn get_project(&self, name: &str) -> Result<&ProjectConfig> {
        // First try as alias
        if let Some(project) = self.projects.get(name) {
            return Ok(project);
        }

        // Then try as project_ref
        for project in self.projects.values() {
            if project.project_ref == name {
                return Ok(project);
            }
        }

        Err(SupamigrateError::ProjectNotFound(name.to_string()))
    }

    /// Add a project to config
    pub fn add_project(&mut self, alias: String, project: ProjectConfig) {
        self.projects.insert(alias, project);
    }
}

impl ProjectConfig {
    /// Build database connection parameters from this project.
    ///
    /// The default host is the IPv6-only direct Supabase host. Set `db_host`,
    /// `db_port`, and `db_user` to use the Supavisor session pooler on
    /// IPv4-only networks (for example, host `aws-0-<region>.pooler.supabase.com`,
    /// port 5432, user `postgres.<project_ref>`).
    pub fn database_target(&self) -> DatabaseTarget {
        let host = self
            .db_host
            .clone()
            .unwrap_or_else(|| format!("db.{}.supabase.co", self.project_ref));
        let port = self.db_port.unwrap_or(5432);
        let user = self
            .db_user
            .clone()
            .unwrap_or_else(|| "postgres".to_string());

        DatabaseTarget {
            host,
            port,
            user,
            password: self.db_password.clone(),
            database: "postgres".to_string(),
        }
    }

    /// Get the Supabase API URL (without a trailing slash)
    pub fn api_url(&self) -> String {
        self.api_url
            .clone()
            .unwrap_or_else(|| format!("https://{}.supabase.co", self.project_ref))
            .trim_end_matches('/')
            .to_string()
    }

    /// Return the trimmed service key when configured.
    pub fn service_key_value(&self) -> Option<&str> {
        self.service_key
            .as_deref()
            .map(str::trim)
            .filter(|value| !value.is_empty())
    }

    /// Return the trimmed personal access token when configured.
    pub fn access_token_value(&self) -> Option<&str> {
        self.access_token
            .as_deref()
            .map(str::trim)
            .filter(|value| !value.is_empty())
    }

    /// Check whether the service key has a non-empty value.
    pub fn has_service_key(&self) -> bool {
        self.service_key_value().is_some()
    }

    /// Check whether the access token has a non-empty value.
    pub fn has_access_token(&self) -> bool {
        self.access_token_value().is_some()
    }

    /// Check whether both configurations point to the same Supabase project.
    pub fn same_project_ref(&self, other: &Self) -> bool {
        self.project_ref
            .trim()
            .eq_ignore_ascii_case(other.project_ref.trim())
    }

    /// Check if storage operations are available
    pub fn has_storage_access(&self) -> bool {
        self.has_service_key()
    }

    /// Check if secrets/edge function operations are available
    pub fn has_secrets_access(&self) -> bool {
        self.has_access_token()
    }
}

/// Generate a sample config file
pub fn generate_sample_config() -> String {
    r#"# Supamigrate Configuration
# https://github.com/Foodshareclub/supamigrate

# Define your Supabase projects here
[projects.production]
project_ref = "your-prod-project-ref"
db_password = "your-db-password"
# For IPv4-only networks, use the Supabase Supavisor session pooler:
# db_host = "aws-0-<region>.pooler.supabase.com"
# db_port = 5432
# db_user = "postgres.your-prod-project-ref"
service_key = "your-service-role-key"  # Optional, needed for storage
access_token = "sbp_xxx"  # Optional, needed for edge functions and secrets (https://supabase.com/dashboard/account/tokens)

[projects.staging]
project_ref = "your-staging-project-ref"
db_password = "your-db-password"
service_key = "your-service-role-key"
access_token = "sbp_xxx"

# Default settings
[defaults]
parallel_transfers = 4
compress_backups = true
# Supabase-managed schemas are excluded from database dumps by default.
excluded_schemas = [
    "extensions",
    "graphql",
    "graphql_public",
    "net",
    "pgbouncer",
    "pgsodium",
    "pgsodium_masks",
    "realtime",
    "supabase_functions",
    "storage",
    "auth",
    "pg_*",
    "information_schema"
]
"#
    .to_string()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn project() -> ProjectConfig {
        ProjectConfig {
            project_ref: "abcdefghijklmnop".to_string(),
            db_password: "secret".to_string(),
            service_key: None,
            db_host: None,
            db_port: None,
            db_user: None,
            api_url: None,
            access_token: None,
        }
    }

    #[test]
    fn database_target_uses_direct_host_and_postgres_user_by_default() {
        let target = project().database_target();
        assert_eq!(target.host, "db.abcdefghijklmnop.supabase.co");
        assert_eq!(target.port, 5432);
        assert_eq!(target.user, "postgres");
        assert_eq!(target.password, "secret");
        assert_eq!(target.database, "postgres");
    }

    #[test]
    fn database_target_supports_supabase_session_pooler() {
        let mut p = project();
        p.db_host = Some("aws-0-eu-central-1.pooler.supabase.com".to_string());
        p.db_port = Some(5432);
        p.db_user = Some("postgres.abcdefghijklmnop".to_string());
        let target = p.database_target();
        assert_eq!(target.host, "aws-0-eu-central-1.pooler.supabase.com");
        assert_eq!(target.port, 5432);
        assert_eq!(target.user, "postgres.abcdefghijklmnop");
    }

    #[test]
    fn database_target_keeps_credentials_out_of_argv() {
        let mut p = project();
        p.db_user = Some("user@example".to_string());
        p.db_password = "p@ss:w/rd with spaces".to_string();
        let target = p.database_target();
        let mut command = Command::new("psql");
        target.configure(&mut command);
        let args: Vec<String> = command
            .get_args()
            .map(|a| a.to_string_lossy().into_owned())
            .collect();
        assert!(!args
            .iter()
            .any(|a| a.contains("p@ss") || a.contains("secret")));
        assert!(args.contains(&"user@example".to_string()));
        assert!(args.contains(&"--no-password".to_string()));
        assert!(command.get_envs().any(|(key, value)| {
            key.to_str() == Some("PGPASSWORD")
                && value.and_then(|v| v.to_str()) == Some("p@ss:w/rd with spaces")
        }));
        assert!(!format!("{target:?}").contains("p@ss"));
    }

    #[test]
    fn defaults_are_valid_without_defaults_section() {
        let defaults = DefaultsConfig::default();
        assert_eq!(defaults.parallel_transfers, 4);
        assert!(defaults.compress_backups);
        assert!(defaults.excluded_schemas.contains(&"auth".to_string()));
        assert!(defaults.excluded_schemas.contains(&"storage".to_string()));
    }

    #[test]
    fn serde_defaults_fill_missing_defaults_fields() {
        let config: Config = toml::from_str(
            r"
            [defaults]
            parallel_transfers = 7
            ",
        )
        .unwrap();
        assert_eq!(config.defaults.parallel_transfers, 7);
        assert!(config.defaults.compress_backups);
        assert!(config
            .defaults
            .excluded_schemas
            .contains(&"auth".to_string()));
    }

    #[test]
    fn load_reads_explicit_path_and_rejects_invalid_values() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("custom.toml");
        std::fs::write(
            &path,
            r#"
            [projects.prod]
            project_ref = "abc"
            db_password = "pw"
            "#,
        )
        .unwrap();
        let config = Config::load(Some(&path)).unwrap();
        assert_eq!(config.get_project("prod").unwrap().project_ref, "abc");
        assert_eq!(config.get_project("abc").unwrap().project_ref, "abc");

        let invalid = dir.path().join("invalid.toml");
        std::fs::write(&invalid, "[defaults]\nparallel_transfers = 0\n").unwrap();
        assert!(Config::load(Some(&invalid)).is_err());
        assert!(Config::load(Some(&dir.path().join("missing.toml"))).is_err());
    }

    #[test]
    fn save_writes_private_file() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("nested").join("config.toml");
        let mut config = Config::default();
        config.add_project("prod".to_string(), project());
        config.save(&path).unwrap();
        let loaded = Config::load(Some(&path)).unwrap();
        assert_eq!(loaded.get_project("prod").unwrap().db_password, "secret");
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = std::fs::metadata(&path).unwrap().permissions().mode() & 0o777;
            assert_eq!(mode, 0o600);
        }
    }

    #[test]
    fn blank_optional_credentials_are_not_configured() {
        let mut p = project();
        p.service_key = Some("   ".to_string());
        p.access_token = Some(String::new());
        assert!(!p.has_service_key());
        assert!(!p.has_access_token());
        assert!(!p.has_storage_access());
        assert!(!p.has_secrets_access());
        assert_eq!(p.service_key_value(), None);
        assert_eq!(p.access_token_value(), None);

        p.service_key = Some("  service-key\n".to_string());
        p.access_token = Some(" access-token ".to_string());
        assert!(p.has_storage_access());
        assert!(p.has_secrets_access());
        assert_eq!(p.service_key_value(), Some("service-key"));
        assert_eq!(p.access_token_value(), Some("access-token"));
    }

    #[test]
    fn same_project_ref_ignores_case_and_whitespace() {
        let mut p = project();
        p.project_ref = "  abcdefghijklmnop ".to_string();
        let mut q = project();
        q.project_ref = "ABCDEFGHIJKLMNOP".to_string();
        assert!(p.same_project_ref(&q));
        q.project_ref = "different".to_string();
        assert!(!p.same_project_ref(&q));
    }

    #[test]
    fn api_url_trims_trailing_slashes() {
        let mut p = project();
        p.api_url = Some("https://api.example.com/".to_string());
        assert_eq!(p.api_url(), "https://api.example.com");
    }
}
