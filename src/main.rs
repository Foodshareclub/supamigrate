// Allow common pedantic lints that are too noisy for this codebase
#![allow(clippy::uninlined_format_args)]
#![allow(clippy::doc_markdown)]
#![allow(clippy::cast_precision_loss)]
#![allow(clippy::struct_excessive_bools)]
#![allow(clippy::too_many_lines)]
#![allow(clippy::single_match_else)]

use anyhow::Result;
use clap::Parser;
use tracing_subscriber::{fmt, prelude::*, EnvFilter};

mod backup_metadata;
mod cli;
mod commands;
mod config;
mod db;
mod error;
mod functions;
mod storage;
mod util;

use cli::{Cli, Commands};
use config::Config;

#[tokio::main]
async fn main() -> Result<()> {
    let cli = Cli::parse();

    let mut filter =
        EnvFilter::try_from_default_env().unwrap_or_else(|_| EnvFilter::new("supamigrate=info"));
    if cli.verbose {
        filter = filter.add_directive("supamigrate=debug".parse()?);
    }
    tracing_subscriber::registry()
        .with(fmt::layer())
        .with(filter)
        .init();

    let config_path = cli.config.as_deref();

    match cli.command {
        Commands::Migrate(args) => {
            let config = Config::load(config_path)?;
            commands::migrate::run(args, &config).await
        }
        Commands::Backup(args) => {
            let config = Config::load(config_path)?;
            commands::backup::run(args, &config).await
        }
        Commands::Restore(args) => {
            let config = Config::load(config_path)?;
            commands::restore::run(args, &config).await
        }
        Commands::Storage(args) => {
            let config = Config::load(config_path)?;
            commands::storage::run(args, &config).await
        }
        Commands::Secrets(args) => {
            let config = Config::load(config_path)?;
            commands::secrets::run(args, &config).await
        }
        Commands::Vault(args) => {
            let config = Config::load(config_path)?;
            commands::vault::run(args, &config)
        }
        Commands::Config(args) => commands::config::run(args, config_path),
        Commands::Doctor(args) => {
            commands::doctor::run(commands::doctor::DoctorArgs { fix: args.fix })
        }
    }
}
