use crate::cli::MigrateArgs;
use crate::config::{Config, ProjectConfig};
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

    // Validate required credentials and verify the destination is distinct
    // before the user confirms or the target database is modified.
    validate_migration_plan(&args, source, target)?;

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

    // Fail before dumping if the target restore tool is unavailable.
    PgRestore::check_available()?;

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

fn validate_migration_plan(
    args: &MigrateArgs,
    source: &ProjectConfig,
    target: &ProjectConfig,
) -> Result<()> {
    if source
        .project_ref
        .trim()
        .eq_ignore_ascii_case(target.project_ref.trim())
    {
        bail!(
            "Source and target must be different projects (both use '{}')",
            source.project_ref
        );
    }
    if args.include_functions {
        if !source.has_access_token() {
            bail!("Source project requires access_token for edge functions migration");
        }
        if !target.has_access_token() {
            bail!("Target project requires access_token for edge functions migration");
        }
    }
    if args.include_storage {
        if !source.has_service_key() {
            bail!("Source project requires service_key for storage migration");
        }
        if !target.has_service_key() {
            bail!("Target project requires service_key for storage migration");
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn project(ref_name: &str, token: Option<&str>, key: Option<&str>) -> ProjectConfig {
        ProjectConfig {
            project_ref: ref_name.to_string(),
            db_password: "secret".to_string(),
            service_key: key.map(String::from),
            db_host: None,
            db_port: None,
            db_user: None,
            api_url: None,
            access_token: token.map(String::from),
        }
    }

    fn args(include_storage: bool, include_functions: bool) -> MigrateArgs {
        MigrateArgs {
            from: "source".to_string(),
            to: "target".to_string(),
            include_storage,
            include_functions,
            schema_only: false,
            data_only: false,
            exclude_tables: None,
            exclude_schemas: None,
            dry_run: false,
            yes: false,
        }
    }

    #[test]
    fn rejects_migration_to_the_same_project_ref() {
        let source = project("same-ref", None, None);
        let target = project("SAME-REF", None, None);
        let result = validate_migration_plan(&args(false, false), &source, &target);
        assert!(result.is_err());
        assert!(result
            .unwrap_err()
            .to_string()
            .contains("different projects"));
    }

    #[test]
    fn preflight_requires_both_function_tokens_before_migration() {
        let source = project("source-ref", None, None);
        let target = project("target-ref", Some("token"), None);
        let result = validate_migration_plan(&args(false, true), &source, &target);
        assert!(result.is_err());
        assert!(result
            .unwrap_err()
            .to_string()
            .contains("Source project requires access_token"));

        let source = project("source-ref", Some("token"), None);
        let target = project("target-ref", Some(" "), None);
        let result = validate_migration_plan(&args(false, true), &source, &target);
        assert!(result.is_err());
        assert!(result
            .unwrap_err()
            .to_string()
            .contains("Target project requires access_token"));
    }

    #[test]
    fn preflight_requires_both_storage_keys_before_migration() {
        let source = project("source-ref", None, None);
        let target = project("target-ref", None, Some("key"));
        let result = validate_migration_plan(&args(true, false), &source, &target);
        assert!(result.is_err());
        assert!(result
            .unwrap_err()
            .to_string()
            .contains("Source project requires service_key"));

        let source = project("source-ref", None, Some("key"));
        let target = project("target-ref", None, None);
        let result = validate_migration_plan(&args(true, false), &source, &target);
        assert!(result.is_err());
        assert!(result
            .unwrap_err()
            .to_string()
            .contains("Target project requires service_key"));
    }

    #[test]
    fn preflight_accepts_valid_database_only_plan() {
        let source = project("source-ref", None, None);
        let target = project("target-ref", None, None);
        assert!(validate_migration_plan(&args(false, false), &source, &target).is_ok());
    }
}
