use crate::cli::{StorageArgs, StorageCommands};
use crate::commands::ensure_distinct_projects;
use crate::config::Config;
use crate::storage::client::mime_from_path;
use crate::storage::{StorageClient, StorageTransfer, STORAGE_METADATA_FILE};
use crate::util::path_to_slash_string;
use anyhow::{bail, Result};
use console::style;
use std::path::{Path, PathBuf};

pub async fn run(args: StorageArgs, config: &Config) -> Result<()> {
    match args.command {
        StorageCommands::List { project } => list_buckets(&project, config).await,
        StorageCommands::Sync {
            from,
            to,
            bucket,
            parallel,
        } => sync_storage(&from, &to, bucket.as_deref(), parallel, config).await,
        StorageCommands::Download {
            project,
            output,
            bucket,
        } => download_storage(&project, &output, bucket.as_deref(), config).await,
        StorageCommands::Upload { from, to, bucket } => {
            upload_storage(&from, &to, &bucket, config).await
        }
    }
}

async fn list_buckets(project_name: &str, config: &Config) -> Result<()> {
    let project = config.get_project(project_name)?;

    let service_key = project
        .service_key_value()
        .ok_or_else(|| anyhow::anyhow!("Project requires service_key for storage operations"))?;

    let client = StorageClient::new(project.api_url(), service_key.to_string());
    let buckets = client.list_buckets().await?;

    println!("\n{} Buckets in {}", style("📦").bold(), project_name);
    println!("{:-<50}", "");

    if buckets.is_empty() {
        println!("  No buckets found");
    } else {
        for bucket in buckets {
            let visibility = if bucket.public { "public" } else { "private" };
            println!("  {} {} ({})", style("•").cyan(), bucket.name, visibility);
        }
    }

    Ok(())
}

async fn sync_storage(
    from: &str,
    to: &str,
    bucket: Option<&str>,
    parallel: Option<usize>,
    config: &Config,
) -> Result<()> {
    let source = config.get_project(from)?;
    let target = config.get_project(to)?;
    ensure_distinct_projects(source, target)?;

    let source_key = source
        .service_key_value()
        .ok_or_else(|| anyhow::anyhow!("Source project requires service_key"))?;
    let target_key = target
        .service_key_value()
        .ok_or_else(|| anyhow::anyhow!("Target project requires service_key"))?;

    let source_client = StorageClient::new(source.api_url(), source_key.to_string());
    let target_client = StorageClient::new(target.api_url(), target_key.to_string());

    println!(
        "\n{} Syncing storage: {} → {}",
        style("📦").bold(),
        from,
        to
    );

    let parallel = parallel.unwrap_or(config.defaults.parallel_transfers);
    let transfer = StorageTransfer::new(source_client)
        .with_target(target_client.clone())
        .parallel(parallel);

    let stats = if let Some(bucket_name) = bucket {
        transfer.sync_bucket(bucket_name, &target_client).await?
    } else {
        transfer.sync_all().await?
    };

    if stats.errors > 0 {
        println!(
            "\n{} Sync finished with errors: {}",
            style("⚠").yellow(),
            stats
        );
        bail!("Storage sync failed for {} object(s)", stats.errors);
    }

    println!("\n{} Sync complete: {}", style("✓").green(), stats);
    Ok(())
}

async fn download_storage(
    project_name: &str,
    output: &Path,
    bucket: Option<&str>,
    config: &Config,
) -> Result<()> {
    let project = config.get_project(project_name)?;

    let service_key = project
        .service_key_value()
        .ok_or_else(|| anyhow::anyhow!("Project requires service_key"))?;

    let client = StorageClient::new(project.api_url(), service_key.to_string());

    println!(
        "\n{} Downloading storage from {} to {}",
        style("📦").bold(),
        project_name,
        output.display()
    );

    std::fs::create_dir_all(output)?;

    let transfer = StorageTransfer::new(client).parallel(config.defaults.parallel_transfers);

    let stats = if let Some(bucket_name) = bucket {
        let buckets = transfer.source.list_buckets().await?;
        let bucket = buckets
            .iter()
            .find(|bucket| bucket.name == bucket_name)
            .ok_or_else(|| anyhow::anyhow!("Bucket not found: {}", bucket_name))?;
        transfer.download_bucket(bucket, output).await?
    } else {
        transfer.download_all(output).await?
    };

    if stats.errors > 0 {
        println!(
            "\n{} Download finished with errors: {}",
            style("⚠").yellow(),
            stats
        );
        bail!("Storage download failed for {} object(s)", stats.errors);
    }

    println!("\n{} Download complete: {}", style("✓").green(), stats);
    Ok(())
}

fn collect_files(current: &Path, files: &mut Vec<PathBuf>) -> Result<()> {
    for entry in std::fs::read_dir(current)? {
        let entry = entry?;
        let file_type = entry.file_type()?;
        let path = entry.path();
        if file_type.is_dir() {
            collect_files(&path, files)?;
        } else if file_type.is_file() {
            files.push(path);
        }
    }
    Ok(())
}

async fn upload_storage(from: &Path, to: &str, bucket: &str, config: &Config) -> Result<()> {
    let project = config.get_project(to)?;

    let service_key = project
        .service_key_value()
        .ok_or_else(|| anyhow::anyhow!("Project requires service_key"))?;

    if !from.is_dir() {
        bail!("Source path is not a directory: {}", from.display());
    }

    let client = StorageClient::new(project.api_url(), service_key.to_string());

    println!(
        "\n{} Uploading {} to {}/{}",
        style("📦").bold(),
        from.display(),
        to,
        bucket
    );

    // Create bucket if needed
    client.create_bucket(bucket, false).await?;

    // Collect files recursively and upload with relative object keys
    let mut files = Vec::new();
    collect_files(from, &mut files)?;
    files.sort();

    let mut count = 0;

    for file in files {
        let relative = file.strip_prefix(from)?;
        if relative == Path::new(STORAGE_METADATA_FILE) {
            continue;
        }
        let object_name = path_to_slash_string(relative);
        if object_name.is_empty() {
            continue;
        }

        let data = tokio::fs::read(&file).await?;
        let content_type = mime_from_path(&object_name);
        client
            .upload(bucket, &object_name, data.into(), content_type)
            .await?;
        count += 1;
        println!("  {} {}", style("✓").green(), object_name);
    }

    println!("\n{} Uploaded {} files", style("✓").green(), count);
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::ProjectConfig;

    fn project(project_ref: &str) -> ProjectConfig {
        ProjectConfig {
            project_ref: project_ref.to_string(),
            db_password: "secret".to_string(),
            service_key: None,
            db_host: None,
            db_port: None,
            db_user: None,
            api_url: None,
            access_token: None,
        }
    }

    #[tokio::test]
    async fn sync_rejects_same_project_before_network_calls() {
        let mut config = Config::default();
        config.add_project("source".to_string(), project("same-ref"));
        config.add_project("target".to_string(), project("SAME-REF"));
        let error = sync_storage("source", "target", None, None, &config)
            .await
            .unwrap_err();
        assert!(error.to_string().contains("different projects"));
    }
}
