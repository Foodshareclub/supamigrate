use clap::{Parser, Subcommand};
use std::path::PathBuf;

fn parse_positive_usize(value: &str) -> Result<usize, String> {
    let parsed: usize = value
        .parse()
        .map_err(|e| format!("invalid number '{value}': {e}"))?;
    if parsed == 0 {
        return Err("must be at least 1".to_string());
    }
    Ok(parsed)
}

#[derive(Parser)]
#[command(
    name = "supamigrate",
    author,
    version,
    about = "CLI tool for migrating Supabase projects",
    long_about = "Migrate database schema, data, and storage between Supabase projects.\n\n\
                  Supports full migrations, schema-only, data-only, and storage transfers."
)]
pub struct Cli {
    #[command(subcommand)]
    pub command: Commands,

    /// Config file path
    #[arg(short, long, global = true, env = "SUPAMIGRATE_CONFIG")]
    pub config: Option<PathBuf>,

    /// Enable verbose output
    #[arg(short, long, global = true)]
    pub verbose: bool,
}

#[derive(Subcommand)]
pub enum Commands {
    /// Migrate between two Supabase projects
    Migrate(MigrateArgs),

    /// Backup a Supabase project
    Backup(BackupArgs),

    /// Restore from a backup
    Restore(RestoreArgs),

    /// Storage-only operations
    Storage(StorageArgs),

    /// Manage edge function secrets
    Secrets(SecretsArgs),

    /// Manage Supabase Vault secrets (encrypted database secrets)
    Vault(VaultArgs),

    /// Manage configuration
    Config(ConfigArgs),

    /// Check system dependencies and show installation instructions
    Doctor(DoctorArgs),
}

#[derive(Parser)]
pub struct DoctorArgs {
    /// Attempt to automatically install missing dependencies
    #[arg(long, default_value = "false")]
    pub fix: bool,
}

#[derive(Parser)]
pub struct MigrateArgs {
    /// Source project reference or alias
    #[arg(long, env = "SUPAMIGRATE_SOURCE")]
    pub from: String,

    /// Target project reference or alias
    #[arg(long, env = "SUPAMIGRATE_TARGET")]
    pub to: String,

    /// Include storage objects
    #[arg(long, default_value = "false")]
    pub include_storage: bool,

    /// Include edge functions (requires access_token on both projects)
    #[arg(long, default_value = "false")]
    pub include_functions: bool,

    /// Schema only (no data)
    #[arg(long, conflicts_with = "data_only")]
    pub schema_only: bool,

    /// Data only (no schema)
    #[arg(long, conflicts_with = "schema_only")]
    pub data_only: bool,

    /// Exclude specific tables (comma-separated)
    #[arg(long, value_delimiter = ',')]
    pub exclude_tables: Option<Vec<String>>,

    /// Exclude additional schemas (comma-separated, added to configured defaults)
    #[arg(long, value_delimiter = ',')]
    pub exclude_schemas: Option<Vec<String>>,

    /// Dry run - show what would be done
    #[arg(long, default_value = "false")]
    pub dry_run: bool,

    /// Skip confirmation prompt
    #[arg(short = 'y', long, default_value = "false")]
    pub yes: bool,
}

#[derive(Parser)]
pub struct BackupArgs {
    /// Project reference or alias to backup
    #[arg(long, env = "SUPAMIGRATE_PROJECT")]
    pub project: String,

    /// Output directory for backup files
    #[arg(short, long, default_value = "./backup")]
    pub output: PathBuf,

    /// Include storage objects in backup
    #[arg(long, default_value = "false")]
    pub include_storage: bool,

    /// Include Supabase Vault secrets (with actual values)
    #[arg(long, default_value = "false")]
    pub include_vault: bool,

    /// Exclude edge functions from backup (functions included by default)
    #[arg(long, default_value = "false")]
    pub no_functions: bool,

    /// Include edge functions (included by default; kept for compatibility)
    #[arg(long, default_value = "false", conflicts_with = "no_functions")]
    pub include_functions: bool,

    /// Dry run - validate the backup plan without writing files
    #[arg(long, default_value = "false")]
    pub dry_run: bool,

    /// Schema only (no data)
    #[arg(long, default_value = "false")]
    pub schema_only: bool,

    /// Compress database dump with gzip (defaults to config compress_backups)
    #[arg(long)]
    pub compress: bool,

    /// Do not compress database dump with gzip
    #[arg(long, conflicts_with = "compress")]
    pub no_compress: bool,
}

#[derive(Parser)]
pub struct RestoreArgs {
    /// Backup directory to restore from
    #[arg(long)]
    pub from: PathBuf,

    /// Target project reference or alias
    #[arg(long, env = "SUPAMIGRATE_TARGET")]
    pub to: String,

    /// Include storage objects
    #[arg(long, default_value = "false")]
    pub include_storage: bool,

    /// Include edge functions
    #[arg(long, default_value = "false")]
    pub include_functions: bool,

    /// Include secrets (prompts for values if no secrets-file provided)
    #[arg(long, default_value = "false")]
    pub include_secrets: bool,

    /// Env file with secret values for restore (NAME=value format)
    #[arg(long)]
    pub secrets_file: Option<PathBuf>,

    /// Include Supabase Vault secrets from backup
    #[arg(long, default_value = "false")]
    pub include_vault: bool,

    /// Dry run - validate the backup and show what would be restored
    #[arg(long, default_value = "false")]
    pub dry_run: bool,

    /// Skip confirmation prompt
    #[arg(short = 'y', long, default_value = "false")]
    pub yes: bool,
}

#[derive(Parser)]
pub struct StorageArgs {
    #[command(subcommand)]
    pub command: StorageCommands,
}

#[derive(Subcommand)]
pub enum StorageCommands {
    /// List buckets in a project
    List {
        /// Project reference or alias
        #[arg(long)]
        project: String,
    },

    /// Sync storage between projects
    Sync {
        /// Source project
        #[arg(long)]
        from: String,

        /// Target project
        #[arg(long)]
        to: String,

        /// Specific bucket to sync (all if not specified)
        #[arg(long)]
        bucket: Option<String>,

        /// Number of parallel transfers (defaults to config parallel_transfers)
        #[arg(long, value_parser = parse_positive_usize)]
        parallel: Option<usize>,
    },

    /// Download storage to local directory
    Download {
        /// Project reference or alias
        #[arg(long)]
        project: String,

        /// Output directory
        #[arg(short, long, default_value = "./storage-backup")]
        output: PathBuf,

        /// Specific bucket (all if not specified)
        #[arg(long)]
        bucket: Option<String>,
    },

    /// Upload local directory to storage
    Upload {
        /// Source directory
        #[arg(long)]
        from: PathBuf,

        /// Target project
        #[arg(long)]
        to: String,

        /// Target bucket
        #[arg(long)]
        bucket: String,
    },
}

#[derive(Parser)]
pub struct SecretsArgs {
    #[command(subcommand)]
    pub command: SecretsCommands,
}

#[derive(Subcommand)]
pub enum SecretsCommands {
    /// List secret names in a project
    List {
        /// Project reference or alias
        #[arg(long)]
        project: String,
    },

    /// Export secret names to an env file template
    Export {
        /// Project reference or alias
        #[arg(long)]
        project: String,

        /// Output file path
        #[arg(short, long, default_value = "./secrets.env.template")]
        output: PathBuf,
    },

    /// Import secrets from an env file
    Import {
        /// Target project reference or alias
        #[arg(long)]
        project: String,

        /// Env file with secrets (NAME=value format)
        #[arg(long)]
        file: PathBuf,
    },

    /// Copy secrets between projects (prompts for values)
    Copy {
        /// Source project
        #[arg(long)]
        from: String,

        /// Target project
        #[arg(long)]
        to: String,
    },
}

#[derive(Parser)]
pub struct VaultArgs {
    #[command(subcommand)]
    pub command: VaultCommands,
}

#[derive(Subcommand)]
pub enum VaultCommands {
    /// List vault secrets in a project (with decrypted values info)
    List {
        /// Project reference or alias
        #[arg(long)]
        project: String,
    },

    /// Export vault secrets to a JSON file (contains actual values!)
    Export {
        /// Project reference or alias
        #[arg(long)]
        project: String,

        /// Output file path
        #[arg(short, long, default_value = "./vault-secrets.json")]
        output: PathBuf,
    },

    /// Import vault secrets from a JSON file
    Import {
        /// Target project reference or alias
        #[arg(long)]
        project: String,

        /// JSON file with vault secrets
        #[arg(long)]
        file: PathBuf,
    },

    /// Copy vault secrets between projects
    Copy {
        /// Source project
        #[arg(long)]
        from: String,

        /// Target project
        #[arg(long)]
        to: String,
    },
}

#[derive(Parser)]
pub struct ConfigArgs {
    #[command(subcommand)]
    pub command: ConfigCommands,
}

#[derive(Subcommand)]
pub enum ConfigCommands {
    /// Initialize a new config file
    Init {
        /// Output path
        #[arg(short, long, default_value = "./supamigrate.toml")]
        output: PathBuf,
    },

    /// Add a project to config
    Add {
        /// Project alias
        #[arg(long)]
        alias: String,

        /// Project reference (e.g., abcdefghijklmnop)
        #[arg(long)]
        project_ref: String,

        /// Database password (prompted securely if omitted)
        #[arg(long, env = "SUPAMIGRATE_DB_PASSWORD", hide_env_values = true)]
        db_password: Option<String>,

        /// Custom database host (for example, the Supabase Supavisor session pooler)
        #[arg(long)]
        db_host: Option<String>,

        /// Custom database port (defaults to 5432)
        #[arg(long)]
        db_port: Option<u16>,

        /// Custom database user (Supabase pooler uses postgres.{project_ref})
        #[arg(long)]
        db_user: Option<String>,

        /// Custom API URL (defaults to https://{project_ref}.supabase.co)
        #[arg(long)]
        api_url: Option<String>,

        /// Service role key (for storage operations)
        #[arg(long, env = "SUPAMIGRATE_SERVICE_KEY", hide_env_values = true)]
        service_key: Option<String>,

        /// Personal access token (for edge functions and secrets operations)
        #[arg(long, env = "SUPAMIGRATE_ACCESS_TOKEN", hide_env_values = true)]
        access_token: Option<String>,
    },

    /// List configured projects
    List,

    /// Show current config
    Show,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_global_config_and_verbose_flags() {
        let cli = Cli::try_parse_from([
            "supamigrate",
            "--config",
            "custom.toml",
            "--verbose",
            "config",
            "list",
        ])
        .unwrap();
        assert_eq!(
            cli.config.as_deref(),
            Some(std::path::Path::new("custom.toml"))
        );
        assert!(cli.verbose);
        assert!(matches!(cli.command, Commands::Config(_)));
    }

    #[test]
    fn rejects_schema_only_with_data_only() {
        let result = Cli::try_parse_from([
            "supamigrate",
            "migrate",
            "--from",
            "prod",
            "--to",
            "staging",
            "--schema-only",
            "--data-only",
        ]);
        assert!(result.is_err());
    }

    #[test]
    fn rejects_zero_parallel_transfers() {
        let result = Cli::try_parse_from([
            "supamigrate",
            "storage",
            "sync",
            "--from",
            "prod",
            "--to",
            "staging",
            "--parallel",
            "0",
        ]);
        assert!(result.is_err());
    }

    #[test]
    fn backup_compress_flags_conflict_and_default_to_config() {
        let conflict = Cli::try_parse_from([
            "supamigrate",
            "backup",
            "--project",
            "prod",
            "--compress",
            "--no-compress",
        ]);
        assert!(conflict.is_err());

        let args = Cli::try_parse_from(["supamigrate", "backup", "--project", "prod"]).unwrap();
        match args.command {
            Commands::Backup(args) => {
                assert!(!args.compress);
                assert!(!args.no_compress);
            }
            _ => panic!("expected backup command"),
        }
    }

    #[test]
    fn backup_and_restore_accept_dry_run_flags() {
        let backup =
            Cli::try_parse_from(["supamigrate", "backup", "--project", "prod", "--dry-run"])
                .unwrap();
        assert!(matches!(backup.command, Commands::Backup(args) if args.dry_run));

        let restore = Cli::try_parse_from([
            "supamigrate",
            "restore",
            "--from",
            "backup",
            "--to",
            "staging",
            "--dry-run",
        ])
        .unwrap();
        assert!(matches!(restore.command, Commands::Restore(args) if args.dry_run));
    }

    #[test]
    fn backup_accepts_legacy_include_functions_flag() {
        let args = Cli::try_parse_from([
            "supamigrate",
            "backup",
            "--project",
            "prod",
            "--include-functions",
        ])
        .unwrap();
        assert!(matches!(args.command, Commands::Backup(args) if args.include_functions));
    }
}
