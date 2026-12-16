use crate::cli::BackupArgs;
use crate::commands::secrets::backup_secrets;
use crate::commands::vault::backup_vault;
use crate::config::{Config, ProjectConfig};
use crate::db::{PgDump, VaultClient};
use crate::functions::FunctionsClient;
use crate::storage::{StorageClient, StorageTransfer};
use crate::util::{
    create_private_file, safe_relative_path, sanitize_file_component, write_private_file,
};
use anyhow::{bail, Result};
use chrono::Utc;
use console::style;
use std::fs;
use std::io::{BufWriter, Write};
use tracing::info;

pub async fn run(args: BackupArgs, config: &Config) -> Result<()> {
    let project = config.get_project(&args.project)?;
    let compress = if args.compress {
        true
    } else if args.no_compress {
        false
    } else {
        config.defaults.compress_backups
    };
    let include_functions = args.include_functions || !args.no_functions;

    // Fail before creating output directories or running a long database dump.
    validate_backup_plan(project, include_functions, args.include_storage)?;

    // Plan the output directory path without creating it yet.
    let timestamp = Utc::now().format("%Y%m%d_%H%M%S");
    let safe_project = sanitize_file_component(&args.project);
    let backup_dir = args.output.join(format!("{}_{}", safe_project, timestamp));

    println!("\n{} Backup Plan", style("📋").bold());
    println!("  Project: {} ({})", args.project, project.project_ref);
    println!("  Output: {}", backup_dir.display());
    println!("  Schema only: {}", args.schema_only);
    println!("  Include storage: {}", args.include_storage);
    println!("  Include functions: {}", include_functions);
    println!("  Include vault: {}", args.include_vault);
    println!("  Compress: {}", compress);

    if args.dry_run {
        println!(
            "\n{} Dry run - configuration validated; no files will be written",
            style("ℹ️").cyan()
        );
        return Ok(());
    }

    // Check runtime dependencies before creating output directories.
    if args.include_vault {
        let vault = VaultClient::new(project.database_target());
        vault.is_vault_enabled()?;
    }
    let dump = PgDump::new(project.database_target())
        .exclude_schemas(config.defaults.excluded_schemas.clone())
        .schema_only(args.schema_only);
    dump.check_available()?;

    fs::create_dir_all(&backup_dir)?;

    // Database backup
    println!("\n{} Backing up database...", style("🗄️").bold());

    let dump_file = if compress {
        backup_dir.join("database.sql.gz")
    } else {
        backup_dir.join("database.sql")
    };

    if compress {
        let file = create_private_file(&dump_file)?;
        let mut encoder =
            flate2::write::GzEncoder::new(BufWriter::new(file), flate2::Compression::default());
        dump.dump_to_writer(&mut encoder)?;
        let mut buffered = encoder.finish()?;
        buffered.flush()?;
    } else {
        dump.dump_to_file(&dump_file)?;
    }

    info!("Database backup saved to: {}", dump_file.display());
    println!("{} Database backup complete!", style("✓").green());

    // Edge Functions backup (included by default)
    if include_functions {
        println!("\n{} Backing up edge functions...", style("⚡").bold());

        let access_token = project.access_token.as_ref().ok_or_else(|| {
            anyhow::anyhow!(
                "Project requires access_token for edge functions backup. Add access_token to config or pass --no-functions."
            )
        })?;

        let functions_client =
            FunctionsClient::new(project.project_ref.clone(), access_token.clone());

        let functions = functions_client.backup_all().await?;
        let functions_dir = backup_dir.join("functions");
        fs::create_dir_all(&functions_dir)?;

        for func in &functions {
            let safe_slug = safe_relative_path(&func.slug).map_err(|error| {
                anyhow::anyhow!("Unsafe function slug '{}': {error}", func.slug)
            })?;
            if safe_slug.components().count() != 1 {
                bail!("Unsafe function slug '{}'", func.slug);
            }
            let func_dir = functions_dir.join(&safe_slug);
            fs::create_dir_all(&func_dir)?;

            // Save function metadata
            let metadata = serde_json::json!({
                "slug": func.slug,
                "name": func.name,
                "verify_jwt": func.verify_jwt,
                "entrypoint_path": func.entrypoint_path,
                "import_map_path": func.import_map_path,
            });
            write_private_file(
                &func_dir.join("metadata.json"),
                serde_json::to_string_pretty(&metadata)?,
            )?;

            // Save function files
            for file in &func.files {
                let safe_name = safe_relative_path(&file.name).map_err(|error| {
                    anyhow::anyhow!(
                        "Unsafe file path '{}' in function '{}': {error}",
                        file.name,
                        func.slug
                    )
                })?;
                let file_path = func_dir.join(&safe_name);
                if let Some(parent) = file_path.parent() {
                    fs::create_dir_all(parent)?;
                }
                write_private_file(&file_path, file.content.as_bytes())?;
            }

            info!("Backed up function: {}", func.slug);
        }

        println!(
            "{} Edge functions backup complete: {} functions",
            style("✓").green(),
            functions.len()
        );
    }

    // Secrets backup (if access_token available)
    let mut secrets_count = 0;
    if project.has_secrets_access() {
        println!("\n{} Backing up secrets...", style("🔐").bold());

        match backup_secrets(project).await? {
            Some(secrets_backup) => {
                secrets_count = secrets_backup.secrets.len();
                let secrets_file = backup_dir.join("secrets.json");
                write_private_file(
                    &secrets_file,
                    serde_json::to_string_pretty(&secrets_backup)?,
                )?;
                info!("Secrets backup saved to: {}", secrets_file.display());
                println!(
                    "{} Secrets backup complete: {} secret names (values not backed up for security)",
                    style("✓").green(),
                    secrets_count
                );
            }
            None => {
                println!(
                    "{} Skipping secrets (no access_token configured)",
                    style("⚠").yellow()
                );
            }
        }
    } else {
        println!(
            "\n{} Skipping secrets backup (no access_token configured)",
            style("ℹ").blue()
        );
        println!(
            "  Add access_token to config to backup secret names: https://supabase.com/dashboard/account/tokens"
        );
    }

    // Vault backup (if --include-vault flag is set)
    let mut vault_count = 0;
    if args.include_vault {
        println!("\n{} Backing up vault secrets...", style("🔐").bold());

        match backup_vault(project)? {
            Some(vault_backup) => {
                vault_count = vault_backup.secrets.len();
                let vault_file = backup_dir.join("vault_secrets.json");
                write_private_file(&vault_file, serde_json::to_string_pretty(&vault_backup)?)?;
                info!("Vault backup saved to: {}", vault_file.display());
                println!(
                    "{} Vault backup complete: {} secrets (with values)",
                    style("✓").green(),
                    vault_count
                );
                println!(
                    "  {} vault_secrets.json contains decrypted values - store securely!",
                    style("⚠").yellow()
                );
            }
            None => {
                println!(
                    "{} No vault secrets found or vault not enabled",
                    style("ℹ").blue()
                );
            }
        }
    }

    // Storage backup
    if args.include_storage {
        println!("\n{} Backing up storage...", style("📦").bold());

        let service_key = project
            .service_key
            .as_ref()
            .ok_or_else(|| anyhow::anyhow!("Project requires service_key for storage backup"))?;

        let storage = StorageClient::new(project.api_url(), service_key.clone());
        let storage_dir = backup_dir.join("storage");
        fs::create_dir_all(&storage_dir)?;

        let transfer = StorageTransfer::new(storage).parallel(config.defaults.parallel_transfers);

        let stats = transfer.download_all(&storage_dir).await?;
        if stats.errors > 0 {
            println!(
                "{} Storage backup finished with errors: {}",
                style("⚠").yellow(),
                stats
            );
            bail!("Storage backup failed for {} object(s)", stats.errors);
        }
        println!("{} Storage backup complete: {}", style("✓").green(), stats);
    }

    // Write metadata
    let metadata = BackupMetadata {
        project_ref: project.project_ref.clone(),
        timestamp: Utc::now().to_rfc3339(),
        schema_only: args.schema_only,
        include_storage: args.include_storage,
        include_functions,
        include_secrets: secrets_count > 0,
        secrets_count,
        include_vault: vault_count > 0,
        vault_count,
        compressed: compress,
    };

    let metadata_file = backup_dir.join("metadata.json");
    fs::write(&metadata_file, serde_json::to_string_pretty(&metadata)?)?;

    println!("\n{} Backup completed successfully!", style("🎉").bold());
    println!("  Location: {}", backup_dir.display());

    Ok(())
}

fn validate_backup_plan(
    project: &ProjectConfig,
    include_functions: bool,
    include_storage: bool,
) -> Result<()> {
    if include_functions && !project.has_access_token() {
        bail!(
            "Project requires access_token for edge functions backup. Add access_token to config or pass --no-functions."
        );
    }
    if include_storage && !project.has_service_key() {
        bail!("Project requires service_key for storage backup");
    }
    Ok(())
}

#[derive(serde::Serialize)]
struct BackupMetadata {
    project_ref: String,
    timestamp: String,
    schema_only: bool,
    include_storage: bool,
    include_functions: bool,
    include_secrets: bool,
    secrets_count: usize,
    include_vault: bool,
    vault_count: usize,
    compressed: bool,
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::Path;

    fn project(access_token: Option<&str>, service_key: Option<&str>) -> ProjectConfig {
        ProjectConfig {
            project_ref: "abcdefghijklmnop".to_string(),
            db_password: "secret".to_string(),
            service_key: service_key.map(String::from),
            db_host: None,
            db_port: None,
            db_user: None,
            api_url: None,
            access_token: access_token.map(String::from),
        }
    }

    fn args(output: &Path) -> BackupArgs {
        BackupArgs {
            project: "prod".to_string(),
            output: output.to_path_buf(),
            include_storage: false,
            include_vault: false,
            no_functions: false,
            include_functions: false,
            dry_run: false,
            schema_only: false,
            compress: false,
            no_compress: false,
        }
    }

    fn config(project: ProjectConfig) -> Config {
        let mut config = Config::default();
        config.add_project("prod".to_string(), project);
        config
    }

    #[test]
    fn preflight_requires_access_token_for_default_functions() {
        let result = validate_backup_plan(&project(None, None), true, false);
        assert!(result.is_err());
        assert!(result.unwrap_err().to_string().contains("access_token"));
        assert!(validate_backup_plan(&project(Some("   "), None), true, false).is_err());
        assert!(validate_backup_plan(&project(Some("token"), None), true, false).is_ok());
    }

    #[test]
    fn preflight_allows_database_only_backup_without_token() {
        assert!(validate_backup_plan(&project(None, None), false, false).is_ok());
    }

    #[test]
    fn preflight_requires_service_key_for_storage() {
        let result = validate_backup_plan(&project(None, None), false, true);
        assert!(result.is_err());
        assert!(result.unwrap_err().to_string().contains("service_key"));
        assert!(validate_backup_plan(&project(None, Some("service-key")), false, true).is_ok());
    }

    #[tokio::test]
    async fn failed_preflight_does_not_create_backup_directory() {
        let dir = tempfile::tempdir().unwrap();
        let config = config(project(None, None));
        let result = run(args(dir.path()), &config).await;
        assert!(result.is_err());
        assert_eq!(fs::read_dir(dir.path()).unwrap().count(), 0);
    }

    #[tokio::test]
    async fn dry_run_validates_without_creating_backup_directory() {
        let dir = tempfile::tempdir().unwrap();
        let config = config(project(Some("token"), None));
        let mut backup_args = args(dir.path());
        backup_args.dry_run = true;
        run(backup_args, &config).await.unwrap();
        assert_eq!(fs::read_dir(dir.path()).unwrap().count(), 0);
    }
}
