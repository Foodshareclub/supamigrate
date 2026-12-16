use crate::error::{Result, SupamigrateError};
use crate::util::{
    build_http_client, encode_path_segment, path_to_slash_string, safe_relative_path,
};
use reqwest::Client;
use serde::{Deserialize, Serialize};
use tracing::debug;

const SUPABASE_API_URL: &str = "https://api.supabase.com";
const MAX_FUNCTION_FILES: usize = 1000;
const MAX_FUNCTION_SOURCE_BYTES: u64 = 50 * 1024 * 1024;

#[derive(Clone)]
pub struct FunctionsClient {
    client: Client,
    project_ref: String,
    access_token: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct EdgeFunction {
    pub id: String,
    pub slug: String,
    pub name: String,
    pub status: String,
    pub version: i32,
    pub created_at: String,
    pub updated_at: String,
    #[serde(default)]
    pub verify_jwt: bool,
    #[serde(default)]
    pub import_map: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub entrypoint_path: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub import_map_path: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct EdgeFunctionBody {
    pub slug: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub body: Option<String>,
    #[serde(default)]
    pub verify_jwt: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub entrypoint_path: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub import_map_path: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct FunctionBackup {
    pub slug: String,
    pub name: String,
    pub verify_jwt: bool,
    pub entrypoint_path: Option<String>,
    pub import_map_path: Option<String>,
    pub files: Vec<FunctionFile>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct FunctionFile {
    pub name: String,
    pub content: String,
}

pub(crate) fn validate_slug(slug: &str) -> Result<()> {
    if slug.is_empty()
        || slug.len() > 128
        || !slug
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_'))
    {
        return Err(SupamigrateError::Functions(format!(
            "Invalid function slug: '{slug}'"
        )));
    }
    Ok(())
}

impl FunctionsClient {
    /// `access_token` is the Supabase personal access token required by the Management API.
    pub fn new(project_ref: String, access_token: String) -> Self {
        Self {
            client: build_http_client(),
            project_ref,
            access_token,
        }
    }

    fn auth_header(&self) -> String {
        format!("Bearer {}", self.access_token)
    }

    fn project_url(&self, suffix: &str) -> String {
        format!(
            "{}/v1/projects/{}{}",
            SUPABASE_API_URL,
            encode_path_segment(&self.project_ref),
            suffix
        )
    }

    /// List all edge functions
    pub async fn list_functions(&self) -> Result<Vec<EdgeFunction>> {
        let url = self.project_url("/functions");
        debug!("Listing edge functions: {}", url);

        let response = self
            .client
            .get(&url)
            .header("Authorization", self.auth_header())
            .send()
            .await?;

        if !response.status().is_success() {
            let status = response.status();
            let body = response.text().await.unwrap_or_default();
            return Err(SupamigrateError::Functions(format!(
                "Failed to list functions: {} - {}",
                status, body
            )));
        }

        let functions: Vec<EdgeFunction> = response.json().await?;
        Ok(functions)
    }

    /// Get function details including source code
    #[allow(dead_code)]
    pub async fn get_function(&self, slug: &str) -> Result<EdgeFunctionBody> {
        validate_slug(slug)?;
        let url = self.project_url(&format!("/functions/{}/body", encode_path_segment(slug)));
        debug!("Getting function body: {}", url);

        let response = self
            .client
            .get(&url)
            .header("Authorization", self.auth_header())
            .send()
            .await?;

        if !response.status().is_success() {
            let status = response.status();
            let body = response.text().await.unwrap_or_default();
            return Err(SupamigrateError::Functions(format!(
                "Failed to get function '{}': {} - {}",
                slug, status, body
            )));
        }

        let function: EdgeFunctionBody = response.json().await?;
        Ok(function)
    }

    /// Download function source as a tarball and extract files
    pub async fn download_function_source(&self, slug: &str) -> Result<Vec<FunctionFile>> {
        validate_slug(slug)?;
        let url = self.project_url(&format!("/functions/{}/body", encode_path_segment(slug)));
        debug!("Downloading function source: {}", url);

        let response = self
            .client
            .get(&url)
            .header("Authorization", self.auth_header())
            .header("Accept", "application/octet-stream")
            .send()
            .await?;

        if !response.status().is_success() {
            let status = response.status();
            let body = response.text().await.unwrap_or_default();
            return Err(SupamigrateError::Functions(format!(
                "Failed to download function '{}': {} - {}",
                slug, status, body
            )));
        }

        // Check content type - might be JSON or tarball
        let content_type = response
            .headers()
            .get("content-type")
            .and_then(|v| v.to_str().ok())
            .unwrap_or("")
            .to_string();

        if content_type.contains("application/json") {
            // Single file function returned as JSON
            let body: EdgeFunctionBody = response.json().await?;
            if let Some(source) = body.body {
                let name = body
                    .entrypoint_path
                    .as_deref()
                    .and_then(|path| safe_relative_path(path).ok())
                    .map_or_else(
                        || "index.ts".to_string(),
                        |path| path_to_slash_string(&path),
                    );
                return Ok(vec![FunctionFile {
                    name,
                    content: source,
                }]);
            }
            return Ok(vec![]);
        }

        // Tarball or plain text - extract files
        let bytes = response.bytes().await?;
        extract_tarball(&bytes)
    }

    /// Create or update an edge function
    pub async fn deploy_function(&self, backup: &FunctionBackup) -> Result<()> {
        validate_slug(&backup.slug)?;
        if backup.files.is_empty() {
            return Err(SupamigrateError::Functions(format!(
                "Function '{}' has no source files to deploy",
                backup.slug
            )));
        }

        // First check if function exists
        let exists = self
            .list_functions()
            .await?
            .iter()
            .any(|f| f.slug == backup.slug);

        let url = if exists {
            self.project_url(&format!("/functions/{}", encode_path_segment(&backup.slug)))
        } else {
            self.project_url("/functions")
        };

        debug!("Deploying function '{}' (exists: {})", backup.slug, exists);

        // Build multipart form with files
        let mut form = reqwest::multipart::Form::new();

        // Add metadata
        let metadata = serde_json::json!({
            "name": backup.name,
            "slug": backup.slug,
            "verify_jwt": backup.verify_jwt,
            "entrypoint_path": backup.entrypoint_path,
            "import_map_path": backup.import_map_path,
        });
        form = form.text("metadata", metadata.to_string());

        // Add files with validated relative names
        for file in &backup.files {
            let safe_name = safe_relative_path(&file.name).map_err(|e| {
                SupamigrateError::Functions(format!(
                    "Invalid file name '{}' in function '{}': {e}",
                    file.name, backup.slug
                ))
            })?;
            form = form.text(path_to_slash_string(&safe_name), file.content.clone());
        }

        let request = if exists {
            self.client.patch(&url)
        } else {
            self.client.post(&url)
        };

        let response = request
            .header("Authorization", self.auth_header())
            .multipart(form)
            .send()
            .await?;

        if !response.status().is_success() {
            let status = response.status();
            let body = response.text().await.unwrap_or_default();
            return Err(SupamigrateError::Functions(format!(
                "Failed to deploy function '{}': {} - {}",
                backup.slug, status, body
            )));
        }

        Ok(())
    }

    /// Backup all edge functions
    pub async fn backup_all(&self) -> Result<Vec<FunctionBackup>> {
        let functions = self.list_functions().await?;
        let mut backups = Vec::new();

        for func in functions {
            debug!("Backing up function: {}", func.slug);
            let files = self.download_function_source(&func.slug).await?;

            backups.push(FunctionBackup {
                slug: func.slug,
                name: func.name,
                verify_jwt: func.verify_jwt,
                entrypoint_path: func.entrypoint_path,
                import_map_path: func.import_map_path,
                files,
            });
        }

        Ok(backups)
    }
}

/// Extract files from a gzipped tarball, rejecting unsafe paths and oversized sources.
fn extract_tarball(data: &[u8]) -> Result<Vec<FunctionFile>> {
    use flate2::read::GzDecoder;
    use std::io::Read;

    if data.starts_with(&[0x1f, 0x8b]) {
        let decoder = GzDecoder::new(data);
        let mut archive = tar::Archive::new(decoder);
        let entries = archive.entries().map_err(|e| {
            SupamigrateError::Functions(format!("Failed to read function tarball: {e}"))
        })?;

        let mut files = Vec::new();
        let mut total_size = 0u64;

        for entry in entries {
            let mut entry = entry.map_err(|e| {
                SupamigrateError::Functions(format!("Invalid function tarball entry: {e}"))
            })?;
            let entry_type = entry.header().entry_type();
            if entry_type.is_dir() {
                continue;
            }
            if !entry_type.is_file() {
                // Skip symlinks, hardlinks, devices and metadata headers.
                continue;
            }

            total_size = total_size.saturating_add(entry.size());
            if total_size > MAX_FUNCTION_SOURCE_BYTES {
                return Err(SupamigrateError::Functions(
                    "Function source exceeds the maximum supported size of 50 MiB".to_string(),
                ));
            }
            if files.len() >= MAX_FUNCTION_FILES {
                return Err(SupamigrateError::Functions(format!(
                    "Function source exceeds the maximum of {MAX_FUNCTION_FILES} files"
                )));
            }

            let raw_path = entry.path().map_err(|e| {
                SupamigrateError::Functions(format!("Invalid function file path: {e}"))
            })?;
            let raw_path = raw_path.to_str().ok_or_else(|| {
                SupamigrateError::Functions("Function source contains a non-UTF-8 path".to_string())
            })?;
            let safe_path = safe_relative_path(raw_path).map_err(|e| {
                SupamigrateError::Functions(format!("Unsafe path in function tarball: {e}"))
            })?;

            let mut content = String::new();
            entry.read_to_string(&mut content).map_err(|e| {
                SupamigrateError::Functions(format!(
                    "Failed to read function file '{}': {e}",
                    safe_path.display()
                ))
            })?;

            files.push(FunctionFile {
                name: path_to_slash_string(&safe_path),
                content,
            });
        }

        return Ok(files);
    }

    let content = std::str::from_utf8(data).map_err(|_| {
        SupamigrateError::Functions(
            "Function source is neither a gzip tarball nor valid UTF-8 text".to_string(),
        )
    })?;
    Ok(vec![FunctionFile {
        name: "index.ts".to_string(),
        content: content.to_string(),
    }])
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tar_gz(files: &[(&str, &str)]) -> Vec<u8> {
        use flate2::write::GzEncoder;
        use flate2::Compression;

        let mut encoder = GzEncoder::new(Vec::new(), Compression::default());
        {
            let mut builder = tar::Builder::new(&mut encoder);
            for (name, content) in files {
                let mut header = tar::Header::new_gnu();
                header.set_size(content.len() as u64);
                header.set_mode(0o644);
                header.set_cksum();
                builder
                    .append_data(&mut header, name, content.as_bytes())
                    .unwrap();
            }
            builder.finish().unwrap();
        }
        encoder.finish().unwrap()
    }

    #[test]
    fn extracts_valid_tarball_files() {
        let archive = tar_gz(&[
            ("index.ts", "export default {}"),
            ("lib/helper.ts", "export {}"),
        ]);
        let files = extract_tarball(&archive).unwrap();
        assert_eq!(files.len(), 2);
        assert!(files.iter().any(|f| f.name == "index.ts"));
        assert!(files.iter().any(|f| f.name == "lib/helper.ts"));
    }

    fn unsafe_tar_gz(bad_path: &str) -> Vec<u8> {
        use flate2::write::GzEncoder;
        use flate2::Compression;
        use std::io::Write;

        let mut tar = Vec::new();
        {
            let mut builder = tar::Builder::new(&mut tar);
            let mut header = tar::Header::new_gnu();
            header.set_size(3);
            header.set_mode(0o644);
            header.set_cksum();
            builder
                .append_data(&mut header, "safe.ts", &b"bad"[..])
                .unwrap();
            builder.finish().unwrap();
        }

        // Patch the header path and recompute its checksum to build a malicious archive.
        let name = bad_path.as_bytes();
        tar[..100].fill(0);
        tar[..name.len()].copy_from_slice(name);
        tar[148..156].fill(b' ');
        let checksum: u32 = tar[..512].iter().map(|byte| u32::from(*byte)).sum();
        let checksum_field = format!("{checksum:06o}\0 ");
        tar[148..156].copy_from_slice(checksum_field.as_bytes());

        let mut encoder = GzEncoder::new(Vec::new(), Compression::default());
        encoder.write_all(&tar).unwrap();
        encoder.finish().unwrap()
    }

    #[test]
    fn rejects_path_traversal_in_tarball() {
        let archive = unsafe_tar_gz("../evil.ts");
        assert!(extract_tarball(&archive).is_err());
    }

    #[test]
    fn rejects_absolute_paths_in_tarball() {
        let archive = unsafe_tar_gz("/etc/passwd");
        assert!(extract_tarball(&archive).is_err());
    }

    #[test]
    fn falls_back_to_plain_text_for_non_gzip_source() {
        let files = extract_tarball(b"export default () => new Response('ok')").unwrap();
        assert_eq!(files.len(), 1);
        assert_eq!(files[0].name, "index.ts");
    }

    #[test]
    fn rejects_non_utf8_non_gzip_source() {
        assert!(extract_tarball(&[0xff, 0xfe, 0xfd]).is_err());
    }

    #[test]
    fn validates_function_slugs() {
        assert!(validate_slug("notify-signup").is_ok());
        assert!(validate_slug("../evil").is_err());
        assert!(validate_slug("").is_err());
    }
}
