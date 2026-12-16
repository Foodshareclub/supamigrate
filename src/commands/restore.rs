use crate::cli::RestoreArgs;
use crate::commands::secrets::restore_secrets;
use crate::commands::vault::restore_vault;
use crate::config::Config;
use crate::db::{PgRestore, SqlTransformer, VaultBackup};
use crate::error::SupamigrateError;
use crate::functions::secrets::SecretsBackup;
use crate::functions::{FunctionBackup, FunctionFile, FunctionsClient};
use crate::storage::client::mime_from_path;
use crate::storage::{BucketMetadata, StorageBackupMetadata, StorageClient, STORAGE_METADATA_FILE};
use crate::util::path_to_slash_string;
use anyhow::Result;
use console::style;
use std::collections::HashMap;
use std::fs;
use std::io::{self, Read, Write};
use std::path::{Path, PathBuf};
use tracing::info;

#[derive(serde::Deserialize)]
struct BackupMetadata {
    #[allow(dead_code)]
    project_ref: String,
    #[allow(dead_code)]
    timestamp: String,
    #[allow(dead_code)]
    schema_only: bool,
    include_storage: bool,
    #[serde(default)]
    include_functions: bool,
    #[serde(default)]
    include_secrets: bool,
    #[serde(default)]
    secrets_count: usize,
    #[serde(default)]
    include_vault: bool,
    #[serde(default)]
    vault_count: usize,
    #[serde(default = "default_compressed")]
    compressed: bool,
}

fn default_compressed() -> bool {
    true
}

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

    let dump_file = if metadata.compressed {
        args.from.join("database.sql.gz")
    } else {
        args.from.join("database.sql")
    };

    if !dump_file.exists() {
        return Err(SupamigrateError::InvalidBackup(format!(
            "Database dump not found: {}",
            dump_file.display()
        ))
        .into());
    }

    let sql = if metadata.compressed {
        let file = fs::File::open(&dump_file)?;
        let mut decoder = flate2::read::GzDecoder::new(file);
        let mut content = String::new();
        decoder.read_to_string(&mut content)?;
        content
    } else {
        fs::read_to_string(&dump_file)?
    };

    // Transform SQL for Supabase compatibility
    info!("Transforming SQL...");
    let transformed = SqlTransformer::transform(&sql);

    // Restore to target
    info!("Restoring to target database...");
    let restore = PgRestore::new(target.database_target());
    restore.restore_from_string(&transformed)?;

    println!("{} Database restore complete!", style("✓").green());

    // Storage restore
    if args.include_storage && metadata.include_storage {
        println!("\n{} Restoring storage...", style("📦").bold());

        let service_key = target.service_key.as_ref().ok_or_else(|| {
            anyhow::anyhow!("Target project requires service_key for storage restore")
        })?;

        let storage = StorageClient::new(target.api_url(), service_key.clone());
        let storage_dir = args.from.join("storage");

        if !storage_dir.is_dir() {
            return Err(SupamigrateError::InvalidBackup(format!(
                "Storage backup directory not found: {}",
                storage_dir.display()
            ))
            .into());
        }

        let stats = restore_storage(&storage, &storage_dir).await?;
        println!("{} Storage restore complete: {}", style("✓").green(), stats);
    }

    // Edge Functions restore
    if args.include_functions && metadata.include_functions {
        println!("\n{} Restoring edge functions...", style("⚡").bold());

        let access_token = target.access_token.as_ref().ok_or_else(|| {
            anyhow::anyhow!("Target project requires access_token for edge functions restore")
        })?;

        let functions_client =
            FunctionsClient::new(target.project_ref.clone(), access_token.clone());

        let functions_dir = args.from.join("functions");

        if !functions_dir.is_dir() {
            return Err(SupamigrateError::InvalidBackup(format!(
                "Functions backup directory not found: {}",
                functions_dir.display()
            ))
            .into());
        }

        let stats = restore_functions(&functions_client, &functions_dir).await?;
        println!(
            "{} Edge functions restore complete: {}",
            style("✓").green(),
            stats
        );
    }

    // Secrets restore
    if args.include_secrets && metadata.include_secrets {
        println!("\n{} Restoring secrets...", style("🔐").bold());

        let secrets_file = args.from.join("secrets.json");

        if !secrets_file.exists() {
            return Err(SupamigrateError::InvalidBackup(format!(
                "Secrets backup not found: {}",
                secrets_file.display()
            ))
            .into());
        }

        let secrets_content = fs::read_to_string(&secrets_file)?;
        let secrets_backup: SecretsBackup = serde_json::from_str(&secrets_content)?;

        if secrets_backup.secrets.is_empty() {
            println!("{} No secrets in backup, skipping", style("ℹ").blue());
        } else {
            let count =
                restore_secrets(&secrets_backup, target, args.secrets_file.as_deref()).await?;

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
    if args.include_vault && metadata.include_vault {
        println!("\n{} Restoring vault secrets...", style("🔐").bold());

        let vault_file = args.from.join("vault_secrets.json");

        if !vault_file.exists() {
            return Err(SupamigrateError::InvalidBackup(format!(
                "Vault backup not found: {}",
                vault_file.display()
            ))
            .into());
        }

        let vault_content = fs::read_to_string(&vault_file)?;
        let vault_backup: VaultBackup = serde_json::from_str(&vault_content)?;

        if vault_backup.secrets.is_empty() {
            println!("{} No vault secrets in backup, skipping", style("ℹ").blue());
        } else {
            let count = restore_vault(&vault_backup, target)?;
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

async fn restore_functions(
    client: &FunctionsClient,
    functions_dir: &Path,
) -> Result<FunctionsRestoreStats> {
    let mut stats = FunctionsRestoreStats::default();

    let mut function_dirs: Vec<PathBuf> = Vec::new();
    for entry in fs::read_dir(functions_dir)? {
        let entry = entry?;
        if entry.file_type()?.is_dir() {
            function_dirs.push(entry.path());
        }
    }
    function_dirs.sort();

    for func_dir in function_dirs {
        let metadata_path = func_dir.join("metadata.json");

        if !metadata_path.exists() {
            continue;
        }

        // Read function metadata
        let metadata_content = fs::read_to_string(&metadata_path)?;
        let metadata: serde_json::Value = serde_json::from_str(&metadata_content)?;

        let dir_name = func_dir
            .file_name()
            .map(|name| name.to_string_lossy().to_string())
            .unwrap_or_default();
        let slug = metadata["slug"]
            .as_str()
            .filter(|value| !value.trim().is_empty())
            .map_or_else(|| dir_name.clone(), String::from);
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

        let backup = FunctionBackup {
            slug: slug.clone(),
            name,
            verify_jwt,
            entrypoint_path,
            import_map_path,
            files,
        };

        info!("Deploying function: {}", slug);
        client.deploy_function(&backup).await?;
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

fn collect_files_recursive(dir: &Path, files: &mut Vec<PathBuf>) -> Result<()> {
    for entry in fs::read_dir(dir)? {
        let entry = entry?;
        let file_type = entry.file_type()?;
        let path = entry.path();
        if file_type.is_dir() {
            collect_files_recursive(&path, files)?;
        } else if file_type.is_file() {
            files.push(path);
        }
    }
    Ok(())
}

async fn restore_storage(client: &StorageClient, storage_dir: &Path) -> Result<RestoreStats> {
    let metadata_path = storage_dir.join(STORAGE_METADATA_FILE);
    let bucket_metadata: HashMap<String, BucketMetadata> = if metadata_path.is_file() {
        let content = fs::read_to_string(&metadata_path)?;
        let parsed: StorageBackupMetadata = serde_json::from_str(&content)?;
        parsed
            .buckets
            .into_iter()
            .map(|bucket| (bucket.name.clone(), bucket))
            .collect()
    } else {
        HashMap::new()
    };

    let mut bucket_dirs: Vec<PathBuf> = Vec::new();
    for entry in fs::read_dir(storage_dir)? {
        let entry = entry?;
        if entry.file_type()?.is_dir() {
            bucket_dirs.push(entry.path());
        }
    }
    bucket_dirs.sort();

    let mut stats = RestoreStats::default();

    for bucket_dir in bucket_dirs {
        let bucket_name = bucket_dir
            .file_name()
            .map(|name| name.to_string_lossy().to_string())
            .unwrap_or_default();
        if bucket_name.is_empty() {
            continue;
        }

        let bucket_meta = bucket_metadata.get(&bucket_name);
        let public = bucket_meta.is_some_and(|bucket| bucket.public);
        let content_types: HashMap<&str, &str> = bucket_meta
            .map(|bucket| {
                bucket
                    .objects
                    .iter()
                    .map(|object| (object.name.as_str(), object.content_type.as_str()))
                    .collect()
            })
            .unwrap_or_default();

        if let Some(bucket) = bucket_meta {
            client.ensure_bucket(&bucket_name, bucket.public).await?;
        } else {
            // Legacy backups have no visibility metadata: create if missing, otherwise keep as-is.
            client.create_bucket(&bucket_name, public).await?;
        }
        stats.buckets += 1;

        let mut files = Vec::new();
        collect_files_recursive(&bucket_dir, &mut files)?;
        files.sort();

        for file in files {
            let relative = file.strip_prefix(&bucket_dir)?;
            let object_name = path_to_slash_string(relative);
            if object_name.is_empty() {
                continue;
            }

            let content_type = content_types
                .get(object_name.as_str())
                .copied()
                .unwrap_or_else(|| mime_from_path(&object_name));
            let data = tokio::fs::read(&file).await?;
            let data_len = data.len();

            client
                .upload(&bucket_name, &object_name, data.into(), content_type)
                .await?;
            stats.objects += 1;
            stats.bytes += data_len;
        }
    }

    Ok(stats)
}

#[derive(Default)]
struct RestoreStats {
    buckets: usize,
    objects: usize,
    bytes: usize,
}

impl std::fmt::Display for RestoreStats {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(
            f,
            "{} buckets, {} objects restored",
            self.buckets, self.objects
        )
    }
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

    #[test]
    fn collect_files_recursive_finds_nested_files() {
        let dir = tempfile::tempdir().unwrap();
        let bucket = dir.path().join("bucket");
        fs::create_dir_all(bucket.join("nested").join("deeper")).unwrap();
        fs::write(bucket.join("a.txt"), "a").unwrap();
        fs::write(bucket.join("nested").join("deeper").join("b.txt"), "b").unwrap();

        let mut files = Vec::new();
        collect_files_recursive(&bucket, &mut files).unwrap();
        files.sort();
        assert_eq!(files.len(), 2);
        assert!(files
            .iter()
            .any(|path| path.ends_with(Path::new("nested").join("deeper").join("b.txt"))));
    }
}
