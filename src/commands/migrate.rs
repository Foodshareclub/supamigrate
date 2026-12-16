use crate::cli::MigrateArgs;
use crate::config::Config;
use crate::db::{PgDump, PgRestore, SqlTransformer};
use crate::functions::FunctionsClient;
use crate::storage::{StorageClient, StorageTransfer};
use anyhow::{bail, Result};
use console::style;
use std::io::{self, Write};
use tracing::info;

pub async fn run(args: MigrateArgs, config: &Config) -> Result<()> {
    let source = config.get_project(&args.from)?;
    let target = config.get_project(&args.to)?;

    println!("\n{} Migration Plan", style("📋").bold());
    println!("  Source: {} ({})", args.from, source.project_ref);
    println!("  Target: {} ({})", args.to, target.project_ref);
    println!("  Schema only: {}", args.schema_only);
    println!("  Data only: {}", args.data_only);
    println!("  Include storage: {}", args.include_storage);
    println!("  Include functions: {}", args.include_functions);

    if args.dry_run {
        println!("\n{} Dry run - no changes will be made", style("ℹ️").cyan());
        return Ok(());
    }

    if !args.yes {
        print!("\nProceed with migration? [y/N] ");
        io::stdout().flush()?;

        let mut input = String::new();
        io::stdin().read_line(&mut input)?;

        if !input.trim().eq_ignore_ascii_case("y") {
            println!("Migration cancelled.");
            return Ok(());
        }
    }

    // Database migration
    println!("\n{} Starting database migration...", style("🗄️").bold());

    // Defaults always apply; CLI --exclude-schemas adds extra exclusions.
    let mut excluded_schemas = config.defaults.excluded_schemas.clone();
    if let Some(extra_schemas) = args.exclude_schemas {
        for schema in extra_schemas {
            let schema = schema.trim();
            if !schema.is_empty() && !excluded_schemas.iter().any(|existing| existing == schema) {
                excluded_schemas.push(schema.to_string());
            }
        }
    }

    let excluded_tables: Vec<String> = args
        .exclude_tables
        .unwrap_or_default()
        .into_iter()
        .map(|table| table.trim().to_string())
        .filter(|table| !table.is_empty())
        .collect();

    // Dump source database
    info!("Dumping source database...");
    let dump = PgDump::new(source.database_target())
        .exclude_schemas(excluded_schemas)
        .exclude_tables(excluded_tables)
        .schema_only(args.schema_only)
        .data_only(args.data_only)
        .dump_to_string()?;

    // Transform SQL for Supabase compatibility
    info!("Transforming SQL...");
    let transformed = SqlTransformer::transform(&dump);

    // Restore to target through psql stdin (no temporary dump file on disk)
    info!("Restoring to target database...");
    let restore = PgRestore::new(target.database_target());
    restore.restore_from_string(&transformed)?;

    println!("{} Database migration complete!", style("✓").green());

    // Edge Functions migration
    if args.include_functions {
        println!(
            "\n{} Starting edge functions migration...",
            style("⚡").bold()
        );

        let source_token = source.access_token.as_ref().ok_or_else(|| {
            anyhow::anyhow!("Source project requires access_token for edge functions migration")
        })?;
        let target_token = target.access_token.as_ref().ok_or_else(|| {
            anyhow::anyhow!("Target project requires access_token for edge functions migration")
        })?;

        let source_functions =
            FunctionsClient::new(source.project_ref.clone(), source_token.clone());
        let target_functions =
            FunctionsClient::new(target.project_ref.clone(), target_token.clone());

        let backups = source_functions.backup_all().await?;
        let mut migrated = 0;
        for backup in &backups {
            target_functions.deploy_function(backup).await?;
            migrated += 1;
            println!("  {} {}", style("✓").green(), backup.slug);
        }

        println!(
            "{} Edge functions migration complete: {} functions",
            style("✓").green(),
            migrated
        );
    }

    // Storage migration
    if args.include_storage {
        println!("\n{} Starting storage migration...", style("📦").bold());

        let source_key = source.service_key.as_ref().ok_or_else(|| {
            anyhow::anyhow!("Source project requires service_key for storage migration")
        })?;
        let target_key = target.service_key.as_ref().ok_or_else(|| {
            anyhow::anyhow!("Target project requires service_key for storage migration")
        })?;

        let source_storage = StorageClient::new(source.api_url(), source_key.clone());
        let target_storage = StorageClient::new(target.api_url(), target_key.clone());

        let transfer = StorageTransfer::new(source_storage)
            .with_target(target_storage)
            .parallel(config.defaults.parallel_transfers);

        let stats = transfer.sync_all().await?;
        if stats.errors > 0 {
            println!(
                "{} Storage migration finished with errors: {}",
                style("⚠").yellow(),
                stats
            );
            bail!("Storage migration failed for {} object(s)", stats.errors);
        }
        println!(
            "{} Storage migration complete: {}",
            style("✓").green(),
            stats
        );
    }

    println!("\n{} Migration completed successfully!", style("🎉").bold());

    Ok(())
}
