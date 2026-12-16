use crate::backup_metadata::BackupMetadata;
use crate::cli::RestoreArgs;
use crate::commands::secrets::restore_secrets;
use crate::commands::vault::restore_vault;
use crate::config::{Config, ProjectConfig};
use crate::db::{PgRestore, SqlTransformer, VaultBackup, VaultClient};
use crate::error::SupamigrateError;
use crate::functions::secrets::{parse_env_file, Secret, SecretsBackup};
use crate::functions::{validate_slug, FunctionBackup, FunctionFile, FunctionsClient};
use crate::storage::{prepare_storage_restore, restore_storage, StorageClient, StorageRestorePlan};
use crate::util::{path_to_slash_string, safe_relative_path};
use anyhow::{bail, Result};
use console::style;
use std::fs;
use std::io::{self, Read, Write};
use std::path::{Path, PathBuf};
use tracing::info;

pub async fn run(args: RestoreArgs, config: &Config) -> Result<()> {
    let target = config.get_project(&args.to)?;

    // Validate backup exists
    if !args.from.exists() {
        return Err(SupamigrateError::BackupNotFound(args.from.display().to_string()).into());
    }

    // Load metadata
    let metadata_path = args.from.join("metadata.json");
    let metadata: BackupMetadata = if metadata_path.exists() {
        let content = fs::read_to_string(&metadata_path)?;
        serde_json::from_str(&content)?
    } else {
        return Err(SupamigrateError::InvalidBackup("metadata.json not found".to_string()).into());
    };

    println!("\n{} Restore Plan", style("📋").bold());
    println!("  From: {}", args.from.display());
    println!("  Target: {} ({})", args.to, target.project_ref);
    println!(
        "  Include storage: {}",
        args.include_storage && metadata.include_storage
    );
    println!(
        "  Include functions: {}",
        args.include_functions && metadata.include_functions
    );
    println!(
        "  Include secrets: {} ({})",
        args.include_secrets && metadata.include_secrets,
        if metadata.include_secrets {
            format!("{} secret names in backup", metadata.secrets_count)
        } else {
            "no secrets in backup".to_string()
        }
    );
    if args.include_secrets && metadata.include_secrets {
        if let Some(ref secrets_file) = args.secrets_file {
            println!("  Secrets file: {}", secrets_file.display());
        } else {
            println!("  Secrets file: (will prompt for values)");
        }
    }
    println!(
        "  Include vault: {} ({})",
        args.include_vault && metadata.include_vault,
        if metadata.include_vault {
            format!("{} vault secrets in backup", metadata.vault_count)
        } else {
            "no vault secrets in backup".to_string()
        }
    );

    let plan = prepare_restore_plan(&args, &metadata, target)?;

    if args.dry_run {
        println!(
            "\n{} Dry run - backup validated; no changes will be made",
            style("ℹ️").cyan()
        );
        return Ok(());
    }

    PgRestore::check_available()?;

    if plan.vault.is_some() {
        let vault_client = VaultClient::new(target.database_target());
        if !vault_client.is_vault_enabled()? {
            bail!(
                "Vault extension is not enabled in target project. Enable it with: CREATE EXTENSION IF NOT EXISTS supabase_vault"
            );
        }
    }

    if !args.yes {
        print!("\n⚠️  This will overwrite data in the target project. Proceed? [y/N] ");
        io::stdout().flush()?;

        let mut input = String::new();
        io::stdin().read_line(&mut input)?;

        if !input.trim().eq_ignore_ascii_case("y") {
            println!("Restore cancelled.");
            return Ok(());
        }
    }

    // Database restore
    println!("\n{} Restoring database...", style("🗄️").bold());

    // Transform SQL for Supabase compatibility
    info!("Transforming SQL...");
    let transformed = SqlTransformer::transform(&plan.sql);

    // Restore to target
    info!("Restoring to target database...");
    let restore = PgRestore::new(target.database_target());
    restore.restore_from_string(&transformed)?;

    println!("{} Database restore complete!", style("✓").green());

    // Storage restore
    if let Some(storage_plan) = plan.storage.as_ref() {
        println!("\n{} Restoring storage...", style("📦").bold());

        let service_key = target.service_key_value().ok_or_else(|| {
            anyhow::anyhow!("Target project requires service_key for storage restore")
        })?;

        let storage = StorageClient::new(target.api_url(), service_key.to_string());
        let stats = restore_storage(&storage, storage_plan).await?;
        println!("{} Storage restore complete: {}", style("✓").green(), stats);
    }

    // Edge Functions restore
    if let Some(function_backups) = plan.functions.as_deref() {
        println!("\n{} Restoring edge functions...", style("⚡").bold());

        let access_token = target.access_token_value().ok_or_else(|| {
            anyhow::anyhow!("Target project requires access_token for edge functions restore")
        })?;

        let functions_client =
            FunctionsClient::new(target.project_ref.clone(), access_token.to_string());
        let stats = restore_functions(&functions_client, function_backups).await?;
        println!(
            "{} Edge functions restore complete: {}",
            style("✓").green(),
            stats
        );
    }

    // Secrets restore
    if let Some(secrets_backup) = plan.secrets.as_ref() {
        println!("\n{} Restoring secrets...", style("🔐").bold());

        if secrets_backup.secrets.is_empty() {
            println!("{} No secrets in backup, skipping", style("ℹ").blue());
        } else {
            let count =
                restore_secrets(secrets_backup, target, plan.secret_values.as_deref()).await?;

            if count > 0 {
                println!(
                    "{} Secrets restore complete: {} secrets set",
                    style("✓").green(),
                    count
                );
            } else {
                println!(
                    "{} No secrets were set (all skipped or empty values)",
                    style("⚠").yellow()
                );
            }
        }
    }

    // Vault restore
    if let Some(vault_backup) = plan.vault.as_ref() {
        println!("\n{} Restoring vault secrets...", style("🔐").bold());

        if vault_backup.secrets.is_empty() {
            println!("{} No vault secrets in backup, skipping", style("ℹ").blue());
        } else {
            let count = restore_vault(vault_backup, target)?;
            println!(
                "{} Vault restore complete: {} secrets created (skipped {} existing)",
                style("✓").green(),
                count,
                vault_backup.secrets.len() - count
            );
        }
    }

    println!("\n{} Restore completed successfully!", style("🎉").bold());

    Ok(())
}

fn database_dump_path(backup_dir: &Path, compressed: bool) -> PathBuf {
    backup_dir.join(if compressed {
        "database.sql.gz"
    } else {
        "database.sql"
    })
}

#[derive(Debug)]
struct RestorePlan {
    sql: String,
    storage: Option<StorageRestorePlan>,
    functions: Option<Vec<FunctionBackup>>,
    secrets: Option<SecretsBackup>,
    secret_values: Option<Vec<Secret>>,
    vault: Option<VaultBackup>,
}

fn read_database_dump(path: &Path, compressed: bool) -> Result<String> {
    if compressed {
        let file = fs::File::open(path)?;
        let mut decoder = flate2::read::GzDecoder::new(file);
        let mut content = String::new();
        decoder.read_to_string(&mut content).map_err(|error| {
            SupamigrateError::InvalidBackup(format!(
                "Invalid compressed database dump '{}': {error}",
                path.display()
            ))
        })?;
        Ok(content)
    } else {
        match fs::read_to_string(path) {
            Ok(content) => Ok(content),
            Err(error) => Err(SupamigrateError::InvalidBackup(format!(
                "Invalid database dump '{}': {error}",
                path.display()
            ))
            .into()),
        }
    }
}

fn prepare_restore_plan(
    args: &RestoreArgs,
    metadata: &BackupMetadata,
    target: &ProjectConfig,
) -> Result<RestorePlan> {
    let dump_file = database_dump_path(&args.from, metadata.compressed);
    if !dump_file.is_file() {
        return Err(SupamigrateError::InvalidBackup(format!(
            "Database dump not found: {}",
            dump_file.display()
        ))
        .into());
    }
    if fs::metadata(&dump_file)?.len() == 0 {
        return Err(SupamigrateError::InvalidBackup(format!(
            "Database dump is empty: {}",
            dump_file.display()
        ))
        .into());
    }
    let sql = read_database_dump(&dump_file, metadata.compressed)?;
    if sql.is_empty() {
        return Err(SupamigrateError::InvalidBackup(format!(
            "Database dump is empty: {}",
            dump_file.display()
        ))
        .into());
    }

    let storage = if args.include_storage && metadata.include_storage {
        if !target.has_service_key() {
            bail!("Target project requires service_key for storage restore");
        }
        let storage_dir = args.from.join("storage");
        if !storage_dir.is_dir() {
            return Err(SupamigrateError::InvalidBackup(format!(
                "Storage backup directory not found: {}",
                storage_dir.display()
            ))
            .into());
        }
        Some(prepare_storage_restore(&storage_dir)?)
    } else {
        None
    };

    let functions = if args.include_functions && metadata.include_functions {
        if !target.has_access_token() {
            bail!("Target project requires access_token for edge functions restore");
        }
        let functions_dir = args.from.join("functions");
        if !functions_dir.is_dir() {
            return Err(SupamigrateError::InvalidBackup(format!(
                "Functions backup directory not found: {}",
                functions_dir.display()
            ))
            .into());
        }
        Some(load_function_backups(&functions_dir)?)
    } else {
        None
    };

    let mut secret_values = None;
    let secrets = if args.include_secrets && metadata.include_secrets {
        if !target.has_access_token() {
            bail!("Project requires access_token for secrets operations");
        }
        let secrets_file = args.from.join("secrets.json");
        if !secrets_file.is_file() {
            return Err(SupamigrateError::InvalidBackup(format!(
                "Secrets backup not found: {}",
                secrets_file.display()
            ))
            .into());
        }
        let content = fs::read_to_string(&secrets_file)?;
        let backup: SecretsBackup = serde_json::from_str(&content).map_err(|error| {
            SupamigrateError::InvalidBackup(format!(
                "Invalid secrets backup '{}': {error}",
                secrets_file.display()
            ))
        })?;
        if !backup.secrets.is_empty() {
            if let Some(file) = args.secrets_file.as_deref() {
                let file_content = fs::read_to_string(file).map_err(|error| {
                    anyhow::anyhow!("Failed to read secrets file '{}': {error}", file.display())
                })?;
                secret_values = Some(parse_env_file(&file_content));
            }
        }
        Some(backup)
    } else {
        None
    };

    let vault = if args.include_vault && metadata.include_vault {
        let vault_file = args.from.join("vault_secrets.json");
        if !vault_file.is_file() {
            return Err(SupamigrateError::InvalidBackup(format!(
                "Vault backup not found: {}",
                vault_file.display()
            ))
            .into());
        }
        let content = fs::read_to_string(&vault_file)?;
        let backup: VaultBackup = serde_json::from_str(&content).map_err(|error| {
            SupamigrateError::InvalidBackup(format!(
                "Invalid vault backup '{}': {error}",
                vault_file.display()
            ))
        })?;
        Some(backup)
    } else {
        None
    };

    Ok(RestorePlan {
        sql,
        storage,
        functions,
        secrets,
        secret_values,
        vault,
    })
}

fn load_function_backups(functions_dir: &Path) -> Result<Vec<FunctionBackup>> {
    let mut function_dirs: Vec<PathBuf> = Vec::new();
    for entry in fs::read_dir(functions_dir)? {
        let entry = entry?;
        if entry.file_type()?.is_dir() {
            function_dirs.push(entry.path());
        }
    }
    function_dirs.sort();

    let mut backups = Vec::new();
    for func_dir in function_dirs {
        let metadata_path = func_dir.join("metadata.json");
        if !metadata_path.exists() {
            continue;
        }
        let metadata_content = fs::read_to_string(&metadata_path)?;
        let metadata: serde_json::Value =
            serde_json::from_str(&metadata_content).map_err(|error| {
                SupamigrateError::InvalidBackup(format!(
                    "Invalid function metadata '{}': {error}",
                    metadata_path.display()
                ))
            })?;
        let dir_name = func_dir
            .file_name()
            .map(|name| name.to_string_lossy().to_string())
            .unwrap_or_default();
        let slug = metadata["slug"]
            .as_str()
            .filter(|value| !value.trim().is_empty())
            .map_or_else(|| dir_name.clone(), String::from);
        validate_slug(&slug).map_err(|error| {
            SupamigrateError::InvalidBackup(format!(
                "Invalid function in backup '{}': {error}",
                func_dir.display()
            ))
        })?;
        let name = metadata["name"]
            .as_str()
            .filter(|value| !value.is_empty())
            .map_or_else(|| slug.clone(), String::from);
        let verify_jwt = metadata["verify_jwt"].as_bool().unwrap_or(true);
        let entrypoint_path = metadata["entrypoint_path"].as_str().map(String::from);
        let import_map_path = metadata["import_map_path"].as_str().map(String::from);

        // Read function files (metadata.json is skipped inside the helper)
        let mut files = Vec::new();
        read_function_files(&func_dir, &func_dir, &mut files)?;
        if files.is_empty() {
            println!(
                "{} Skipping function '{}' with no source files",
                style("⚠").yellow(),
                slug
            );
            continue;
        }
        for file in &files {
            safe_relative_path(&file.name).map_err(|error| {
                SupamigrateError::InvalidBackup(format!(
                    "Invalid file '{}' in function '{}': {error}",
                    file.name, slug
                ))
            })?;
        }

        backups.push(FunctionBackup {
            slug,
            name,
            verify_jwt,
            entrypoint_path,
            import_map_path,
            files,
        });
    }
    Ok(backups)
}

async fn restore_functions(
    client: &FunctionsClient,
    backups: &[FunctionBackup],
) -> Result<FunctionsRestoreStats> {
    let mut stats = FunctionsRestoreStats::default();
    for backup in backups {
        info!("Deploying function: {}", backup.slug);
        client.deploy_function(backup).await?;
        stats.functions += 1;
    }
    Ok(stats)
}

fn read_function_files(
    base_dir: &Path,
    current_dir: &Path,
    files: &mut Vec<FunctionFile>,
) -> Result<()> {
    let metadata_path = base_dir.join("metadata.json");
    for entry in fs::read_dir(current_dir)? {
        let entry = entry?;
        let file_type = entry.file_type()?;
        let path = entry.path();

        if file_type.is_dir() {
            read_function_files(base_dir, &path, files)?;
        } else if file_type.is_file() {
            if path == metadata_path {
                continue;
            }
            let relative_path = path.strip_prefix(base_dir)?;
            let relative_path = path_to_slash_string(relative_path);
            let content = fs::read_to_string(&path).map_err(|error| {
                anyhow::anyhow!("Failed to read function file '{}': {error}", path.display())
            })?;
            files.push(FunctionFile {
                name: relative_path,
                content,
            });
        }
        // Symlinks and other special files are ignored (file_type does not follow links).
    }
    files.sort_by(|a, b| a.name.cmp(&b.name));
    Ok(())
}

#[derive(Default)]
struct FunctionsRestoreStats {
    functions: usize,
}

impl std::fmt::Display for FunctionsRestoreStats {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{} functions deployed", self.functions)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::storage::STORAGE_METADATA_FILE;

    #[test]
    fn read_function_files_skips_metadata_and_uses_forward_slashes() {
        let dir = tempfile::tempdir().unwrap();
        let func_dir = dir.path().join("functions").join("notify");
        fs::create_dir_all(func_dir.join("lib")).unwrap();
        fs::write(func_dir.join("metadata.json"), "{}").unwrap();
        fs::write(func_dir.join("index.ts"), "export default {}").unwrap();
        fs::write(func_dir.join("lib").join("helper.ts"), "export {}").unwrap();

        let mut files = Vec::new();
        read_function_files(&func_dir, &func_dir, &mut files).unwrap();
        let names: Vec<_> = files.iter().map(|file| file.name.as_str()).collect();
        assert_eq!(names, vec!["index.ts", "lib/helper.ts"]);
    }

    fn project(token: Option<&str>, key: Option<&str>) -> ProjectConfig {
        ProjectConfig {
            project_ref: "target-ref".to_string(),
            db_password: "secret".to_string(),
            service_key: key.map(String::from),
            db_host: None,
            db_port: None,
            db_user: None,
            api_url: None,
            access_token: token.map(String::from),
        }
    }

    #[allow(clippy::fn_params_excessive_bools)]
    fn restore_args(
        from: &Path,
        include_storage: bool,
        include_functions: bool,
        include_secrets: bool,
        include_vault: bool,
        dry_run: bool,
    ) -> RestoreArgs {
        RestoreArgs {
            from: from.to_path_buf(),
            to: "target".to_string(),
            include_storage,
            include_functions,
            include_secrets,
            secrets_file: None,
            include_vault,
            dry_run,
            yes: true,
        }
    }

    #[allow(clippy::fn_params_excessive_bools)]
    fn backup_metadata(
        include_storage: bool,
        include_functions: bool,
        include_secrets: bool,
        include_vault: bool,
    ) -> BackupMetadata {
        BackupMetadata {
            project_ref: "source-ref".to_string(),
            timestamp: "2026-01-01T00:00:00Z".to_string(),
            schema_only: false,
            include_storage,
            include_functions,
            include_secrets,
            secrets_count: 0,
            include_vault,
            vault_count: 0,
            compressed: false,
        }
    }

    fn write_metadata(dir: &Path, metadata: &BackupMetadata) {
        fs::write(
            dir.join("metadata.json"),
            serde_json::to_string(metadata).unwrap(),
        )
        .unwrap();
    }

    #[test]
    fn preflight_rejects_missing_or_empty_database_dump() {
        let dir = tempfile::tempdir().unwrap();
        let metadata = backup_metadata(false, false, false, false);
        write_metadata(dir.path(), &metadata);
        let target = project(None, None);
        let args = restore_args(dir.path(), false, false, false, false, true);
        let error = prepare_restore_plan(&args, &metadata, &target).unwrap_err();
        assert!(error.to_string().contains("Database dump not found"));

        fs::write(dir.path().join("database.sql"), "").unwrap();
        let error = prepare_restore_plan(&args, &metadata, &target).unwrap_err();
        assert!(error.to_string().contains("Database dump is empty"));

        fs::write(dir.path().join("database.sql"), "-- dump\n").unwrap();
        assert!(prepare_restore_plan(&args, &metadata, &target).is_ok());
    }

    #[test]
    fn preflight_requires_target_credentials_and_local_components() {
        let dir = tempfile::tempdir().unwrap();
        fs::write(dir.path().join("database.sql"), "-- dump\n").unwrap();

        let storage_metadata = backup_metadata(true, false, false, false);
        let args = restore_args(dir.path(), true, false, false, false, true);
        let error =
            prepare_restore_plan(&args, &storage_metadata, &project(None, None)).unwrap_err();
        assert!(error.to_string().contains("service_key"));
        let error = prepare_restore_plan(
            &args,
            &storage_metadata,
            &project(None, Some("service-key")),
        )
        .unwrap_err();
        assert!(error
            .to_string()
            .contains("Storage backup directory not found"));

        let functions_metadata = backup_metadata(false, true, false, false);
        let args = restore_args(dir.path(), false, true, false, false, true);
        let error =
            prepare_restore_plan(&args, &functions_metadata, &project(None, None)).unwrap_err();
        assert!(error.to_string().contains("access_token"));
        let error = prepare_restore_plan(&args, &functions_metadata, &project(Some("token"), None))
            .unwrap_err();
        assert!(error
            .to_string()
            .contains("Functions backup directory not found"));
    }

    #[test]
    fn preflight_rejects_invalid_component_metadata() {
        let dir = tempfile::tempdir().unwrap();
        fs::write(dir.path().join("database.sql"), "-- dump\n").unwrap();
        let metadata = backup_metadata(false, false, true, true);
        let target = project(Some("token"), None);

        let args = restore_args(dir.path(), false, false, true, true, true);
        let error = prepare_restore_plan(&args, &metadata, &target).unwrap_err();
        assert!(error.to_string().contains("Secrets backup not found"));

        fs::write(dir.path().join("secrets.json"), "not-json").unwrap();
        let error = prepare_restore_plan(&args, &metadata, &target).unwrap_err();
        assert!(error.to_string().contains("Invalid secrets backup"));

        fs::write(dir.path().join("secrets.json"), r#"{"secrets":[]}"#).unwrap();
        let error = prepare_restore_plan(&args, &metadata, &target).unwrap_err();
        assert!(error.to_string().contains("Vault backup not found"));

        fs::write(dir.path().join("vault_secrets.json"), "not-json").unwrap();
        let error = prepare_restore_plan(&args, &metadata, &target).unwrap_err();
        assert!(error.to_string().contains("Invalid vault backup"));

        fs::write(
            dir.path().join("vault_secrets.json"),
            r#"{"secrets":[],"exported_at":"2026-01-01T00:00:00Z"}"#,
        )
        .unwrap();
        assert!(prepare_restore_plan(&args, &metadata, &target).is_ok());
    }

    #[test]
    fn preflight_rejects_invalid_function_metadata_and_missing_source() {
        let dir = tempfile::tempdir().unwrap();
        fs::write(dir.path().join("database.sql"), "-- dump\n").unwrap();
        let metadata = backup_metadata(false, true, false, false);
        let target = project(Some("token"), None);
        let args = restore_args(dir.path(), false, true, false, false, true);

        let func_dir = dir.path().join("functions").join("notify");
        fs::create_dir_all(&func_dir).unwrap();
        fs::write(func_dir.join("metadata.json"), "not-json").unwrap();
        let error = prepare_restore_plan(&args, &metadata, &target).unwrap_err();
        assert!(error.to_string().contains("Invalid function metadata"));

        fs::write(func_dir.join("metadata.json"), r#"{"slug":"../bad"}"#).unwrap();
        let error = prepare_restore_plan(&args, &metadata, &target).unwrap_err();
        assert!(error.to_string().contains("Invalid function in backup"));

        fs::write(func_dir.join("metadata.json"), r#"{"slug":"notify"}"#).unwrap();
        assert!(prepare_restore_plan(&args, &metadata, &target).is_ok());
    }

    #[test]
    fn preflight_rejects_corrupt_compressed_database_dump() {
        let dir = tempfile::tempdir().unwrap();
        let mut metadata = backup_metadata(false, false, false, false);
        metadata.compressed = true;
        write_metadata(dir.path(), &metadata);
        fs::write(dir.path().join("database.sql.gz"), "not a gzip stream").unwrap();
        let target = project(None, None);
        let args = restore_args(dir.path(), false, false, false, false, true);
        let error = prepare_restore_plan(&args, &metadata, &target).unwrap_err();
        assert!(error
            .to_string()
            .contains("Invalid compressed database dump"));
    }

    #[test]
    fn preflight_rejects_missing_secrets_value_file() {
        let dir = tempfile::tempdir().unwrap();
        fs::write(dir.path().join("database.sql"), "-- dump\n").unwrap();
        let metadata = backup_metadata(false, false, true, false);
        write_metadata(dir.path(), &metadata);
        fs::write(
            dir.path().join("secrets.json"),
            r#"{"secrets":[{"name":"API_KEY"}]}"#,
        )
        .unwrap();
        let target = project(Some("token"), None);
        let mut args = restore_args(dir.path(), false, false, true, false, true);
        args.secrets_file = Some(dir.path().join("missing.env"));
        let error = prepare_restore_plan(&args, &metadata, &target).unwrap_err();
        assert!(error.to_string().contains("Failed to read secrets file"));

        fs::write(dir.path().join("values.env"), "API_KEY=secret\n").unwrap();
        args.secrets_file = Some(dir.path().join("values.env"));
        assert!(prepare_restore_plan(&args, &metadata, &target).is_ok());
    }

    #[test]
    fn preflight_prepares_storage_buckets_and_content_types() {
        let dir = tempfile::tempdir().unwrap();
        fs::write(dir.path().join("database.sql"), "-- dump\n").unwrap();
        let metadata = backup_metadata(true, false, false, false);
        write_metadata(dir.path(), &metadata);
        let storage_dir = dir.path().join("storage");
        let object_dir = storage_dir.join("avatars").join("folder");
        fs::create_dir_all(&object_dir).unwrap();
        fs::write(object_dir.join("photo.jpg"), "data").unwrap();
        fs::write(
            storage_dir.join(STORAGE_METADATA_FILE),
            r#"{"buckets":[{"name":"avatars","public":true,"objects":[{"name":"folder/photo.jpg","content_type":"image/png"}]}]}"#,
        )
        .unwrap();
        let target = project(Some("token"), Some("service-key"));
        let args = restore_args(dir.path(), true, false, false, false, true);
        let plan = prepare_restore_plan(&args, &metadata, &target).unwrap();
        let storage = plan.storage.as_ref().unwrap();
        assert_eq!(storage.buckets.len(), 1);
        let bucket = &storage.buckets[0];
        assert_eq!(bucket.name, "avatars");
        assert!(bucket.public);
        assert!(bucket.metadata_present);
        assert_eq!(bucket.objects.len(), 1);
        assert_eq!(bucket.objects[0].name, "folder/photo.jpg");
        assert_eq!(bucket.objects[0].content_type, "image/png");
        assert_eq!(bucket.objects[0].path, object_dir.join("photo.jpg"));

        fs::remove_file(storage_dir.join(STORAGE_METADATA_FILE)).unwrap();
        let plan = prepare_restore_plan(&args, &metadata, &target).unwrap();
        let bucket = &plan.storage.as_ref().unwrap().buckets[0];
        assert!(!bucket.public);
        assert!(!bucket.metadata_present);
        assert_eq!(bucket.objects[0].content_type, "image/jpeg");
    }

    #[tokio::test]
    async fn dry_run_validates_without_connecting_to_the_target_database() {
        let dir = tempfile::tempdir().unwrap();
        let metadata = backup_metadata(false, false, false, false);
        write_metadata(dir.path(), &metadata);
        fs::write(dir.path().join("database.sql"), "-- dump\n").unwrap();
        let mut config = Config::default();
        config.add_project("target".to_string(), project(None, None));
        let args = restore_args(dir.path(), false, false, false, false, true);
        run(args, &config).await.unwrap();

        let storage_metadata = backup_metadata(true, false, false, false);
        write_metadata(dir.path(), &storage_metadata);
        let args = restore_args(dir.path(), true, false, false, false, true);
        assert!(run(args, &config).await.is_err());
    }

    #[test]
    fn preflight_rejects_corrupt_storage_metadata() {
        let dir = tempfile::tempdir().unwrap();
        fs::write(dir.path().join("database.sql"), "-- dump\n").unwrap();
        let metadata = backup_metadata(true, false, false, false);
        write_metadata(dir.path(), &metadata);
        let storage_dir = dir.path().join("storage");
        fs::create_dir(&storage_dir).unwrap();
        fs::write(
            storage_dir.join(".supamigrate-storage-metadata.json"),
            "not-json",
        )
        .unwrap();
        let target = project(Some("token"), Some("service-key"));
        let args = restore_args(dir.path(), true, false, false, false, true);
        let error = prepare_restore_plan(&args, &metadata, &target).unwrap_err();
        assert!(error.to_string().contains("Invalid storage metadata"));
    }
}
