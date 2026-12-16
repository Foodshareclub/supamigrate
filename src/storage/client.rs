use crate::error::{Result, SupamigrateError};
use crate::util::{build_http_client, encode_object_path, encode_path_segment};
use bytes::Bytes;
use reqwest::Client;
use serde::{Deserialize, Serialize};
use std::collections::HashSet;
use tracing::debug;

#[derive(Clone)]
pub struct StorageClient {
    client: Client,
    api_url: String,
    service_key: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Bucket {
    pub id: String,
    pub name: String,
    pub public: bool,
    pub created_at: String,
    pub updated_at: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct StorageObject {
    pub name: String,
    pub id: Option<String>,
    #[serde(default)]
    pub metadata: Option<serde_json::Value>,
    pub created_at: Option<String>,
    pub updated_at: Option<String>,
}

#[derive(Debug, Serialize)]
struct CreateBucketRequest {
    name: String,
    public: bool,
}

impl StorageClient {
    pub fn new(api_url: String, service_key: String) -> Self {
        Self {
            client: build_http_client(),
            api_url,
            service_key,
        }
    }

    fn storage_url(&self) -> String {
        format!("{}/storage/v1", self.api_url.trim_end_matches('/'))
    }

    fn auth_header(&self) -> String {
        format!("Bearer {}", self.service_key)
    }

    fn object_url(&self, bucket: &str, path: &str) -> String {
        format!(
            "{}/object/{}/{}",
            self.storage_url(),
            encode_path_segment(bucket),
            encode_object_path(path)
        )
    }

    fn validate_object_path(path: &str) -> Result<()> {
        if path.is_empty() || path.starts_with('/') {
            return Err(SupamigrateError::Storage(format!(
                "Object path must be a non-empty relative path: {path:?}"
            )));
        }
        Ok(())
    }

    /// List all buckets
    pub async fn list_buckets(&self) -> Result<Vec<Bucket>> {
        let url = format!("{}/bucket", self.storage_url());
        debug!("Listing buckets: {}", url);

        let response = self
            .client
            .get(&url)
            .header("Authorization", self.auth_header())
            .header("apikey", &self.service_key)
            .send()
            .await?;

        if !response.status().is_success() {
            let status = response.status();
            let body = response.text().await.unwrap_or_default();
            return Err(SupamigrateError::Storage(format!(
                "Failed to list buckets: {} - {}",
                status, body
            )));
        }

        let buckets: Vec<Bucket> = response.json().await?;
        Ok(buckets)
    }

    async fn post_bucket(&self, name: &str, public: bool) -> Result<reqwest::Response> {
        let url = format!("{}/bucket", self.storage_url());
        debug!("Creating bucket: {}", name);

        let response = self
            .client
            .post(&url)
            .header("Authorization", self.auth_header())
            .header("apikey", &self.service_key)
            .json(&CreateBucketRequest {
                name: name.to_string(),
                public,
            })
            .send()
            .await?;
        Ok(response)
    }

    fn bucket_already_exists(status: reqwest::StatusCode, body: &str) -> bool {
        status == reqwest::StatusCode::CONFLICT
            || body.to_ascii_lowercase().contains("already exists")
    }

    async fn update_bucket(&self, name: &str, public: bool) -> Result<()> {
        let url = format!(
            "{}/bucket/{}",
            self.storage_url(),
            encode_path_segment(name)
        );
        debug!("Updating bucket visibility: {}", name);

        let response = self
            .client
            .put(&url)
            .header("Authorization", self.auth_header())
            .header("apikey", &self.service_key)
            .json(&serde_json::json!({ "public": public }))
            .send()
            .await?;

        if !response.status().is_success() {
            let status = response.status();
            let body = response.text().await.unwrap_or_default();
            return Err(SupamigrateError::Storage(format!(
                "Failed to update bucket '{}': {} - {}",
                name, status, body
            )));
        }

        Ok(())
    }

    /// Create a bucket if it does not exist. Existing buckets are left unchanged.
    pub async fn create_bucket(&self, name: &str, public: bool) -> Result<()> {
        let response = self.post_bucket(name, public).await?;
        if response.status().is_success() {
            return Ok(());
        }
        let status = response.status();
        let body = response.text().await.unwrap_or_default();
        if Self::bucket_already_exists(status, &body) {
            return Ok(());
        }
        Err(SupamigrateError::Storage(format!(
            "Failed to create bucket '{}': {} - {}",
            name, status, body
        )))
    }

    /// Create a bucket or update its visibility when it already exists.
    pub async fn ensure_bucket(&self, name: &str, public: bool) -> Result<()> {
        let response = self.post_bucket(name, public).await?;
        if response.status().is_success() {
            return Ok(());
        }
        let status = response.status();
        let body = response.text().await.unwrap_or_default();
        if Self::bucket_already_exists(status, &body) {
            return self.update_bucket(name, public).await;
        }
        Err(SupamigrateError::Storage(format!(
            "Failed to create bucket '{}': {} - {}",
            name, status, body
        )))
    }

    /// List objects in a bucket (single page)
    async fn list_objects_page(
        &self,
        bucket: &str,
        prefix: &str,
        offset: u64,
    ) -> Result<Vec<StorageObject>> {
        let url = format!(
            "{}/object/list/{}",
            self.storage_url(),
            encode_path_segment(bucket)
        );

        let body = serde_json::json!({
            "prefix": prefix,
            "limit": 1000,
            "offset": offset,
        });

        let response = self
            .client
            .post(&url)
            .header("Authorization", self.auth_header())
            .header("apikey", &self.service_key)
            .json(&body)
            .send()
            .await?;

        if !response.status().is_success() {
            let status = response.status();
            let body = response.text().await.unwrap_or_default();
            return Err(SupamigrateError::Storage(format!(
                "Failed to list objects in '{}': {} - {}",
                bucket, status, body
            )));
        }

        let objects: Vec<StorageObject> = response.json().await?;
        Ok(objects)
    }

    /// List all objects in a bucket recursively with pagination
    pub async fn list_objects(
        &self,
        bucket: &str,
        prefix: Option<&str>,
    ) -> Result<Vec<StorageObject>> {
        let prefix_str = prefix.unwrap_or("");
        debug!(
            "Listing objects in bucket: {} prefix: {:?}",
            bucket, prefix_str
        );

        let mut all_files: Vec<StorageObject> = Vec::new();
        let mut folders_to_scan: Vec<String> = vec![prefix_str.to_string()];
        let mut visited: HashSet<String> = HashSet::new();

        while let Some(folder) = folders_to_scan.pop() {
            if !visited.insert(folder.clone()) {
                continue;
            }
            let mut offset = 0u64;
            loop {
                let objects = self.list_objects_page(bucket, &folder, offset).await?;
                let count = objects.len();

                for obj in objects {
                    if let Some(id) = obj.id {
                        // It's a file — build full path
                        all_files.push(StorageObject {
                            name: format!("{}{}", folder, obj.name),
                            id: Some(id),
                            metadata: obj.metadata,
                            created_at: obj.created_at,
                            updated_at: obj.updated_at,
                        });
                    } else {
                        // It's a folder — queue for recursive scan
                        let name = obj.name.trim_end_matches('/');
                        if name.is_empty()
                            || name == "."
                            || name == ".."
                            || name.contains('/')
                            || name.contains('\\')
                        {
                            return Err(SupamigrateError::Storage(format!(
                                "Bucket '{}' returned an unsafe folder name: {:?}",
                                bucket, obj.name
                            )));
                        }
                        folders_to_scan.push(format!("{}{}/", folder, name));
                    }
                }

                if count < 1000 {
                    break;
                }
                offset += 1000;
            }
        }

        all_files.sort_by(|a, b| a.name.cmp(&b.name));
        debug!("Found {} files in bucket {}", all_files.len(), bucket);
        Ok(all_files)
    }

    /// Download an object, returning bytes and content type
    pub async fn download(&self, bucket: &str, path: &str) -> Result<(Bytes, String)> {
        Self::validate_object_path(path)?;
        let url = self.object_url(bucket, path);
        debug!("Downloading: {}/{}", bucket, path);

        let response = self
            .client
            .get(&url)
            .header("Authorization", self.auth_header())
            .header("apikey", &self.service_key)
            .send()
            .await?;

        if !response.status().is_success() {
            let status = response.status();
            let body = response.text().await.unwrap_or_default();
            return Err(SupamigrateError::Storage(format!(
                "Failed to download '{}/{}': {} - {}",
                bucket, path, status, body
            )));
        }

        let content_type = response
            .headers()
            .get("content-type")
            .and_then(|v| v.to_str().ok())
            .unwrap_or_else(|| mime_from_path(path))
            .to_string();

        let bytes = response.bytes().await?;
        Ok((bytes, content_type))
    }

    /// Upload an object with a specific content type
    pub async fn upload(
        &self,
        bucket: &str,
        path: &str,
        data: Bytes,
        content_type: &str,
    ) -> Result<()> {
        Self::validate_object_path(path)?;
        let url = self.object_url(bucket, path);
        debug!("Uploading: {}/{} ({})", bucket, path, content_type);

        let response = self
            .client
            .post(&url)
            .header("Authorization", self.auth_header())
            .header("apikey", &self.service_key)
            .header("Content-Type", content_type)
            .header("x-upsert", "true")
            .body(data)
            .send()
            .await?;

        if !response.status().is_success() {
            let status = response.status();
            let body = response.text().await.unwrap_or_default();
            return Err(SupamigrateError::Storage(format!(
                "Failed to upload '{}/{}': {} - {}",
                bucket, path, status, body
            )));
        }

        Ok(())
    }
}

/// Guess MIME type from file extension
pub(crate) fn mime_from_path(path: &str) -> &str {
    let ext = std::path::Path::new(path)
        .extension()
        .and_then(|extension| extension.to_str())
        .map(str::to_lowercase);
    match ext.as_deref() {
        Some("jpg" | "jpeg") => "image/jpeg",
        Some("png") => "image/png",
        Some("gif") => "image/gif",
        Some("webp") => "image/webp",
        Some("svg") => "image/svg+xml",
        Some("mp4") => "video/mp4",
        Some("webm") => "video/webm",
        Some("pdf") => "application/pdf",
        Some("json") => "application/json",
        Some("txt") => "text/plain",
        Some("html" | "htm") => "text/html",
        Some("css") => "text/css",
        Some("js") => "application/javascript",
        Some("heic") => "image/heic",
        Some("heif") => "image/heif",
        Some("avif") => "image/avif",
        _ => "application/octet-stream",
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn object_url_encodes_bucket_and_object_key() {
        let client = StorageClient::new("https://api.example.com/".to_string(), "key".into());
        assert_eq!(
            client.object_url("my bucket", "folder/a b#c?.jpg"),
            "https://api.example.com/storage/v1/object/my%20bucket/folder/a%20b%23c%3F.jpg"
        );
    }

    #[test]
    fn object_path_validation_rejects_empty_and_absolute_paths() {
        assert!(StorageClient::validate_object_path("ok/file.png").is_ok());
        assert!(StorageClient::validate_object_path("").is_err());
        assert!(StorageClient::validate_object_path("/absolute").is_err());
    }

    #[test]
    fn mime_from_path_uses_extension() {
        assert_eq!(mime_from_path("folder/photo.JPG"), "image/jpeg");
        assert_eq!(
            mime_from_path("folder.with.dots/file"),
            "application/octet-stream"
        );
        assert_eq!(
            mime_from_path("archive.unknown"),
            "application/octet-stream"
        );
    }

    async fn read_http_request(stream: &mut tokio::net::TcpStream) -> String {
        use tokio::io::AsyncReadExt;

        let mut buffer = Vec::new();
        let mut temp = [0u8; 1024];
        let header_end;
        loop {
            let read = stream.read(&mut temp).await.unwrap();
            assert!(read > 0);
            buffer.extend_from_slice(&temp[..read]);
            if let Some(position) = buffer.windows(4).position(|window| window == b"\r\n\r\n") {
                header_end = position + 4;
                break;
            }
        }
        let headers = String::from_utf8_lossy(&buffer[..header_end]).to_string();
        let content_length = headers
            .lines()
            .find_map(|line| {
                let (key, value) = line.split_once(':')?;
                if key.eq_ignore_ascii_case("content-length") {
                    value.trim().parse::<usize>().ok()
                } else {
                    None
                }
            })
            .unwrap_or(0);
        while buffer.len() < header_end + content_length {
            let read = stream.read(&mut temp).await.unwrap();
            assert!(read > 0);
            buffer.extend_from_slice(&temp[..read]);
        }
        String::from_utf8_lossy(&buffer).to_string()
    }

    #[tokio::test]
    async fn ensure_bucket_updates_visibility_when_bucket_already_exists() {
        use tokio::io::AsyncWriteExt;
        use tokio::net::TcpListener;

        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = listener.local_addr().unwrap();
        let server = tokio::spawn(async move {
            let mut requests = Vec::new();
            for index in 0..2 {
                let (mut stream, _) = listener.accept().await.unwrap();
                requests.push(read_http_request(&mut stream).await);
                let (status, body) = if index == 0 {
                    (
                        "409 Conflict",
                        r#"{"message":"The resource already exists"}"#,
                    )
                } else {
                    ("200 OK", r#"{"message":"Successfully updated"}"#)
                };
                let response = format!(
                    "HTTP/1.1 {status}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                    body.len()
                );
                stream.write_all(response.as_bytes()).await.unwrap();
                stream.flush().await.unwrap();
            }
            requests
        });

        let client = StorageClient::new(format!("http://{address}"), "service-key".into());
        client.ensure_bucket("avatars", true).await.unwrap();
        let requests = server.await.unwrap();
        assert_eq!(requests.len(), 2);
        assert!(requests[0].starts_with("POST /storage/v1/bucket "));
        assert!(requests[1].starts_with("PUT /storage/v1/bucket/avatars "));
        assert!(requests[1].contains(r#""public":true"#));
    }
}
