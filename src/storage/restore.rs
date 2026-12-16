use crate::error::{Result, SupamigrateError};
use crate::storage::client::{mime_from_path, StorageClient};
use crate::storage::transfer::{BucketMetadata, StorageBackupMetadata, STORAGE_METADATA_FILE};
use crate::util::{path_to_slash_string, safe_relative_path};
use std::collections::HashMap;
use std::fs;
use std::path::{Path, PathBuf};

#[derive(Debug)]
pub(crate) struct StorageRestorePlan {
    pub(crate) buckets: Vec<PreparedStorageBucket>,
}

#[derive(Debug)]
pub(crate) struct PreparedStorageBucket {
    pub(crate) name: String,
    pub(crate) public: bool,
    pub(crate) metadata_present: bool,
    pub(crate) objects: Vec<PreparedStorageObject>,
}

#[derive(Debug)]
pub(crate) struct PreparedStorageObject {
    pub(crate) path: PathBuf,
    pub(crate) name: String,
    pub(crate) content_type: String,
}

#[derive(Default)]
pub(crate) struct RestoreStats {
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

fn validate_bucket_name(name: &str) -> Result<()> {
    let safe_bucket = safe_relative_path(name).map_err(|error| {
        SupamigrateError::InvalidBackup(format!(
            "Unsafe bucket directory '{}' in storage backup: {error}",
            name
        ))
    })?;
    if safe_bucket.components().count() != 1 {
        return Err(SupamigrateError::InvalidBackup(format!(
            "Bucket directory name must not contain path separators: '{}'",
            name
        )));
    }
    Ok(())
}

fn validate_object_name(relative: &Path) -> Result<Option<String>> {
    let object_name = path_to_slash_string(relative);
    if object_name.is_empty() {
        return Ok(None);
    }
    safe_relative_path(&object_name).map_err(|error| {
        SupamigrateError::InvalidBackup(format!(
            "Invalid storage object path '{}': {error}",
            relative.display()
        ))
    })?;
    Ok(Some(object_name))
}

fn validate_object_readable(path: &Path) -> Result<()> {
    match fs::File::open(path) {
        Ok(_) => Ok(()),
        Err(error) => Err(SupamigrateError::InvalidBackup(format!(
            "Unreadable storage object '{}': {error}",
            path.display()
        ))),
    }
}

/// Load the storage metadata sidecar and validate every bucket and object file
/// before the target database is changed.
pub(crate) fn prepare_storage_restore(storage_dir: &Path) -> Result<StorageRestorePlan> {
    let metadata_path = storage_dir.join(STORAGE_METADATA_FILE);
    let bucket_metadata: HashMap<String, BucketMetadata> = if metadata_path.is_file() {
        let content = fs::read_to_string(&metadata_path).map_err(|error| {
            SupamigrateError::InvalidBackup(format!(
                "Failed to read storage metadata '{}': {error}",
                metadata_path.display()
            ))
        })?;
        let parsed: StorageBackupMetadata = serde_json::from_str(&content).map_err(|error| {
            SupamigrateError::InvalidBackup(format!(
                "Invalid storage metadata '{}': {error}",
                metadata_path.display()
            ))
        })?;
        parsed
            .buckets
            .into_iter()
            .map(|bucket| (bucket.name.clone(), bucket))
            .collect()
    } else {
        HashMap::new()
    };

    let mut bucket_dirs: Vec<PathBuf> = Vec::new();
    for entry in fs::read_dir(storage_dir).map_err(|error| {
        SupamigrateError::InvalidBackup(format!(
            "Failed to read storage backup directory '{}': {error}",
            storage_dir.display()
        ))
    })? {
        let entry = entry.map_err(|error| {
            SupamigrateError::InvalidBackup(format!(
                "Failed to read storage backup entry in '{}': {error}",
                storage_dir.display()
            ))
        })?;
        if entry.file_type()?.is_dir() {
            bucket_dirs.push(entry.path());
        }
    }
    bucket_dirs.sort();

    let mut buckets = Vec::with_capacity(bucket_dirs.len());
    for bucket_dir in bucket_dirs {
        let bucket_name = bucket_dir
            .file_name()
            .map(|name| name.to_string_lossy().to_string())
            .unwrap_or_default();
        if bucket_name.is_empty() {
            continue;
        }
        validate_bucket_name(&bucket_name)?;

        let bucket_meta = bucket_metadata.get(&bucket_name);
        let content_types: HashMap<&str, &str> = bucket_meta
            .map(|bucket| {
                bucket
                    .objects
                    .iter()
                    .map(|object| (object.name.as_str(), object.content_type.as_str()))
                    .collect()
            })
            .unwrap_or_default();

        let mut files = Vec::new();
        collect_files_recursive(&bucket_dir, &mut files).map_err(|error| {
            SupamigrateError::InvalidBackup(format!(
                "Failed to read storage bucket '{}': {error}",
                bucket_dir.display()
            ))
        })?;
        files.sort();

        let mut objects = Vec::with_capacity(files.len());
        for file in files {
            let relative = file.strip_prefix(&bucket_dir).map_err(|error| {
                SupamigrateError::InvalidBackup(format!(
                    "Invalid storage object path '{}': {error}",
                    file.display()
                ))
            })?;
            let Some(object_name) = validate_object_name(relative)? else {
                continue;
            };
            validate_object_readable(&file)?;
            let content_type = content_types
                .get(object_name.as_str())
                .copied()
                .unwrap_or_else(|| mime_from_path(&object_name))
                .to_string();
            objects.push(PreparedStorageObject {
                path: file,
                name: object_name,
                content_type,
            });
        }

        buckets.push(PreparedStorageBucket {
            name: bucket_name,
            public: bucket_meta.is_some_and(|bucket| bucket.public),
            metadata_present: bucket_meta.is_some(),
            objects,
        });
    }

    Ok(StorageRestorePlan { buckets })
}

pub(crate) async fn restore_storage(
    client: &StorageClient,
    plan: &StorageRestorePlan,
) -> Result<RestoreStats> {
    let mut stats = RestoreStats::default();

    for bucket in &plan.buckets {
        if bucket.metadata_present {
            client.ensure_bucket(&bucket.name, bucket.public).await?;
        } else {
            // Legacy backups have no visibility metadata: create if missing, otherwise keep as-is.
            client.create_bucket(&bucket.name, false).await?;
        }
        stats.buckets += 1;

        for object in &bucket.objects {
            let data = tokio::fs::read(&object.path).await?;
            let data_len = data.len();
            client
                .upload(
                    &bucket.name,
                    &object.name,
                    data.into(),
                    &object.content_type,
                )
                .await?;
            stats.objects += 1;
            stats.bytes += data_len;
        }
    }

    Ok(stats)
}

#[cfg(test)]
mod tests {
    use super::*;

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

    #[test]
    fn validates_bucket_names() {
        assert!(validate_bucket_name("avatars").is_ok());
        assert!(validate_bucket_name("../bad").is_err());
        assert!(validate_bucket_name("bad/name").is_err());
        assert!(validate_bucket_name("bad\\name").is_err());
    }

    #[test]
    fn validates_object_names() {
        let nested = Path::new("folder").join("photo.jpg");
        assert_eq!(
            validate_object_name(&nested).unwrap().as_deref(),
            Some("folder/photo.jpg")
        );
        assert!(validate_object_name(&Path::new("..").join("evil")).is_err());
        assert!(validate_object_name(Path::new("C:/evil")).is_err());
    }

    #[test]
    fn rejects_unreadable_or_missing_object_files() {
        let dir = tempfile::tempdir().unwrap();
        let present = dir.path().join("photo.jpg");
        fs::write(&present, "data").unwrap();
        assert!(validate_object_readable(&present).is_ok());

        let missing = dir.path().join("missing.jpg");
        let error = validate_object_readable(&missing).unwrap_err();
        assert!(error.to_string().contains("Unreadable storage object"));
    }
}
