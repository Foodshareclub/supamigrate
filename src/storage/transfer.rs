use crate::error::{Result, SupamigrateError};
use crate::storage::client::{Bucket, StorageClient, StorageObject};
use crate::util::safe_relative_path;
use futures::stream::{self, StreamExt};
use indicatif::{MultiProgress, ProgressBar, ProgressStyle};
use serde::{Deserialize, Serialize};
use std::path::Path;
use std::sync::Arc;
use tokio::fs;
use tracing::info;

pub const STORAGE_METADATA_FILE: &str = ".supamigrate-storage-metadata.json";

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct StorageBackupMetadata {
    pub buckets: Vec<BucketMetadata>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct BucketMetadata {
    pub name: String,
    pub public: bool,
    #[serde(default)]
    pub objects: Vec<ObjectMetadata>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ObjectMetadata {
    pub name: String,
    pub content_type: String,
}

pub struct StorageTransfer {
    pub source: StorageClient,
    target: Option<StorageClient>,
    parallel: usize,
}

impl StorageTransfer {
    pub fn new(source: StorageClient) -> Self {
        Self {
            source,
            target: None,
            parallel: 4,
        }
    }

    pub fn with_target(mut self, target: StorageClient) -> Self {
        self.target = Some(target);
        self
    }

    pub fn parallel(mut self, count: usize) -> Self {
        self.parallel = count.max(1);
        self
    }

    /// Sync all buckets from source to target
    pub async fn sync_all(&self) -> Result<SyncStats> {
        let target = self.target.as_ref().ok_or_else(|| {
            SupamigrateError::Storage("Target client required for sync".to_string())
        })?;

        let buckets = self.source.list_buckets().await?;
        info!("Found {} buckets to sync", buckets.len());

        let mut stats = SyncStats::default();

        for bucket in &buckets {
            let bucket_stats = self.sync_bucket_info(bucket, target).await?;
            stats.buckets += 1;
            stats.objects += bucket_stats.objects;
            stats.bytes += bucket_stats.bytes;
            stats.errors += bucket_stats.errors;
        }

        Ok(stats)
    }

    /// Sync a specific bucket
    pub async fn sync_bucket(
        &self,
        bucket_name: &str,
        target: &StorageClient,
    ) -> Result<SyncStats> {
        // Get bucket info and create on target
        let buckets = self.source.list_buckets().await?;
        let bucket = buckets
            .iter()
            .find(|bucket| bucket.name == bucket_name)
            .ok_or_else(|| SupamigrateError::BucketNotFound(bucket_name.to_string()))?;

        self.sync_bucket_info(bucket, target).await
    }

    async fn sync_bucket_info(&self, bucket: &Bucket, target: &StorageClient) -> Result<SyncStats> {
        info!("Syncing bucket: {}", bucket.name);
        target.ensure_bucket(&bucket.name, bucket.public).await?;

        // List and transfer objects
        let objects = self.source.list_objects(&bucket.name, None).await?;
        self.transfer_objects(&bucket.name, &objects, target).await
    }

    /// Transfer objects with progress
    async fn transfer_objects(
        &self,
        bucket: &str,
        objects: &[StorageObject],
        target: &StorageClient,
    ) -> Result<SyncStats> {
        let multi = MultiProgress::new();
        let pb = multi.add(ProgressBar::new(objects.len() as u64));
        pb.set_style(
            ProgressStyle::default_bar()
                .template("{spinner:.green} [{bar:40.cyan/blue}] {pos}/{len} {msg}")
                .unwrap()
                .progress_chars("#>-"),
        );
        pb.set_message(format!("Syncing {}", bucket));

        let source = Arc::new(self.source.clone());
        let target = Arc::new(target.clone());
        let bucket = bucket.to_string();
        let parallel = self.parallel;

        let mut stats = SyncStats::default();

        let results: Vec<Result<usize>> = stream::iter(objects.iter())
            .map(|obj| {
                let source = Arc::clone(&source);
                let target = Arc::clone(&target);
                let bucket = bucket.clone();
                let name = obj.name.clone();
                let pb = pb.clone();

                async move {
                    let (data, content_type) = source.download(&bucket, &name).await?;
                    let size = data.len();
                    target.upload(&bucket, &name, data, &content_type).await?;
                    pb.inc(1);
                    Ok(size)
                }
            })
            .buffer_unordered(parallel)
            .collect()
            .await;

        pb.finish_with_message("Done");

        for result in results {
            match result {
                Ok(size) => {
                    stats.objects += 1;
                    stats.bytes += size;
                }
                Err(e) => {
                    stats.errors += 1;
                    tracing::warn!("Transfer error: {}", e);
                }
            }
        }

        Ok(stats)
    }

    /// Download all buckets to local directory
    pub async fn download_all(&self, output_dir: &Path) -> Result<SyncStats> {
        let buckets = self.source.list_buckets().await?;
        info!("Downloading {} buckets", buckets.len());

        let mut stats = SyncStats::default();
        let mut metadata = StorageBackupMetadata::default();

        for bucket in buckets {
            let (mut bucket_stats, bucket_metadata) = self
                .download_bucket_with_metadata(&bucket, output_dir)
                .await?;
            bucket_stats.buckets = 1;
            stats.buckets += 1;
            stats.objects += bucket_stats.objects;
            stats.bytes += bucket_stats.bytes;
            stats.errors += bucket_stats.errors;
            metadata.buckets.push(bucket_metadata);
        }

        self.write_download_metadata(output_dir, &metadata).await?;
        Ok(stats)
    }

    /// Download a bucket to local directory
    pub async fn download_bucket(&self, bucket: &Bucket, output_dir: &Path) -> Result<SyncStats> {
        let (mut stats, bucket_metadata) = self
            .download_bucket_with_metadata(bucket, output_dir)
            .await?;
        stats.buckets = 1;
        let metadata = StorageBackupMetadata {
            buckets: vec![bucket_metadata],
        };
        self.write_download_metadata(output_dir, &metadata).await?;
        Ok(stats)
    }

    async fn write_download_metadata(
        &self,
        output_dir: &Path,
        metadata: &StorageBackupMetadata,
    ) -> Result<()> {
        fs::create_dir_all(output_dir).await?;
        let path = output_dir.join(STORAGE_METADATA_FILE);
        let json = serde_json::to_string_pretty(metadata)?;
        crate::util::write_private_file(&path, json)?;
        Ok(())
    }

    async fn download_bucket_with_metadata(
        &self,
        bucket: &Bucket,
        output_dir: &Path,
    ) -> Result<(SyncStats, BucketMetadata)> {
        // Reject unsafe bucket names before creating local directories
        let safe_bucket = safe_relative_path(&bucket.name).map_err(|error| {
            SupamigrateError::Storage(format!("Unsafe bucket name '{}': {error}", bucket.name))
        })?;
        if safe_bucket.components().count() != 1 {
            return Err(SupamigrateError::Storage(format!(
                "Unsafe bucket name '{}': bucket names must not contain path separators",
                bucket.name
            )));
        }
        let bucket_dir = output_dir.join(&safe_bucket);
        fs::create_dir_all(&bucket_dir).await?;

        let objects = self.source.list_objects(&bucket.name, None).await?;
        info!("Downloading {} objects from {}", objects.len(), bucket.name);

        let multi = MultiProgress::new();
        let pb = multi.add(ProgressBar::new(objects.len() as u64));
        pb.set_style(
            ProgressStyle::default_bar()
                .template("{spinner:.green} [{bar:40.cyan/blue}] {pos}/{len} {msg}")
                .unwrap()
                .progress_chars("#>-"),
        );
        pb.set_message(format!("Downloading {}", bucket.name));

        let source = Arc::new(self.source.clone());
        let bucket_name = bucket.name.clone();
        let parallel = self.parallel;

        let results: Vec<Result<(String, usize, String)>> = stream::iter(objects.iter())
            .map(|obj| {
                let source = Arc::clone(&source);
                let bucket_name = bucket_name.clone();
                let bucket_dir = bucket_dir.clone();
                let name = obj.name.clone();
                let pb = pb.clone();

                async move {
                    let safe_path = safe_relative_path(&name).map_err(|error| {
                        SupamigrateError::Storage(format!("Unsafe object path '{name}': {error}"))
                    })?;
                    let (data, content_type) = source.download(&bucket_name, &name).await?;
                    let size = data.len();

                    let file_path = bucket_dir.join(&safe_path);
                    if let Some(parent) = file_path.parent() {
                        fs::create_dir_all(parent).await?;
                    }
                    fs::write(&file_path, &data).await?;

                    pb.inc(1);
                    Ok((name, size, content_type))
                }
            })
            .buffer_unordered(parallel)
            .collect()
            .await;

        pb.finish_with_message("Done");

        let mut stats = SyncStats::default();
        let mut object_metadata = Vec::new();

        for result in results {
            match result {
                Ok((name, size, content_type)) => {
                    stats.objects += 1;
                    stats.bytes += size;
                    object_metadata.push(ObjectMetadata { name, content_type });
                }
                Err(e) => {
                    stats.errors += 1;
                    tracing::warn!("Download error: {}", e);
                }
            }
        }

        object_metadata.sort_by(|a, b| a.name.cmp(&b.name));
        let metadata = BucketMetadata {
            name: bucket.name.clone(),
            public: bucket.public,
            objects: object_metadata,
        };

        Ok((stats, metadata))
    }
}

#[derive(Debug, Default)]
pub struct SyncStats {
    pub buckets: usize,
    pub objects: usize,
    pub bytes: usize,
    pub errors: usize,
}

impl std::fmt::Display for SyncStats {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(
            f,
            "{} buckets, {} objects, {} bytes transferred",
            self.buckets,
            self.objects,
            human_bytes(self.bytes)
        )?;
        if self.errors > 0 {
            write!(f, " ({} errors)", self.errors)?;
        }
        Ok(())
    }
}

fn human_bytes(bytes: usize) -> String {
    const KB: usize = 1024;
    const MB: usize = KB * 1024;
    const GB: usize = MB * 1024;

    if bytes >= GB {
        format!("{:.2} GB", bytes as f64 / GB as f64)
    } else if bytes >= MB {
        format!("{:.2} MB", bytes as f64 / MB as f64)
    } else if bytes >= KB {
        format!("{:.2} KB", bytes as f64 / KB as f64)
    } else {
        format!("{} B", bytes)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parallel_is_clamped_to_at_least_one() {
        let client = StorageClient::new("https://example.com".to_string(), "key".to_string());
        let transfer = StorageTransfer::new(client).parallel(0);
        assert_eq!(transfer.parallel, 1);
    }

    #[test]
    fn human_bytes_formats_units() {
        assert_eq!(human_bytes(512), "512 B");
        assert_eq!(human_bytes(2048), "2.00 KB");
    }

    #[tokio::test]
    async fn writes_private_storage_metadata_sidecar() {
        let dir = tempfile::tempdir().unwrap();
        let client = StorageClient::new("https://example.com".to_string(), "key".to_string());
        let transfer = StorageTransfer::new(client);
        let metadata = StorageBackupMetadata {
            buckets: vec![BucketMetadata {
                name: "avatars".to_string(),
                public: true,
                objects: vec![],
            }],
        };
        transfer
            .write_download_metadata(dir.path(), &metadata)
            .await
            .unwrap();
        let path = dir.path().join(STORAGE_METADATA_FILE);
        let content = std::fs::read_to_string(&path).unwrap();
        assert!(content.contains("avatars"));
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = std::fs::metadata(&path).unwrap().permissions().mode() & 0o777;
            assert_eq!(mode, 0o600);
        }
    }
}
