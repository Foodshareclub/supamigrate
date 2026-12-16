use crate::error::{Result, SupamigrateError};
use std::fs::{self, File, OpenOptions};
use std::io::{self, Write};
use std::path::{Component, Path, PathBuf};
use std::time::Duration;

/// Percent-encode one URL path segment (RFC 3986 unreserved bytes only).
pub fn encode_path_segment(value: &str) -> String {
    // Keep literal dot segments from being normalized to another URL path.
    if value == "." {
        return "%2E".to_string();
    }
    if value == ".." {
        return "%2E%2E".to_string();
    }
    let mut encoded = String::with_capacity(value.len());
    for byte in value.bytes() {
        if byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'.' | b'_' | b'~') {
            encoded.push(char::from(byte));
        } else {
            use std::fmt::Write as _;
            let _ = write!(encoded, "%{byte:02X}");
        }
    }
    encoded
}

/// Percent-encode an object key while keeping `/` separators intact.
pub fn encode_object_path(path: &str) -> String {
    path.split('/')
        .map(encode_path_segment)
        .collect::<Vec<_>>()
        .join("/")
}

/// Validate and normalize a relative path received from an untrusted source.
///
/// Rejects absolute paths, parent components, backslashes, drive prefixes and
/// NUL bytes so it can be safely joined to a local directory on every platform.
pub fn safe_relative_path(raw: &str) -> Result<PathBuf> {
    if raw.trim().is_empty() {
        return Err(SupamigrateError::InvalidPath("path is empty".to_string()));
    }
    if raw.contains('\0') {
        return Err(SupamigrateError::InvalidPath(
            "path contains a NUL byte".to_string(),
        ));
    }
    if raw.starts_with('/') {
        return Err(SupamigrateError::InvalidPath(format!(
            "absolute paths are not allowed: {raw}"
        )));
    }
    if raw.contains('\\') {
        return Err(SupamigrateError::InvalidPath(format!(
            "backslashes are not allowed in relative paths: {raw}"
        )));
    }

    let mut normalized = PathBuf::new();
    for part in raw.split('/') {
        match part {
            "" | "." => {}
            ".." => {
                return Err(SupamigrateError::InvalidPath(format!(
                    "parent directory traversal is not allowed: {raw}"
                )));
            }
            part if part.len() >= 2
                && part.as_bytes()[0].is_ascii_alphabetic()
                && part.as_bytes()[1] == b':' =>
            {
                return Err(SupamigrateError::InvalidPath(format!(
                    "drive prefixes are not allowed: {raw}"
                )));
            }
            part => {
                let mut components = Path::new(part).components();
                match (components.next(), components.next()) {
                    (Some(Component::Normal(name)), None) => normalized.push(name),
                    _ => {
                        return Err(SupamigrateError::InvalidPath(format!(
                            "unsupported path component: {raw}"
                        )));
                    }
                }
            }
        }
    }

    if normalized.as_os_str().is_empty() {
        return Err(SupamigrateError::InvalidPath(format!(
            "path resolves to an empty path: {raw}"
        )));
    }
    Ok(normalized)
}

/// Convert a relative path to a forward-slash string for API object keys.
pub fn path_to_slash_string(path: &Path) -> String {
    path.components()
        .filter_map(|component| match component {
            Component::Normal(part) => Some(part.to_string_lossy().into_owned()),
            Component::CurDir => None,
            other => Some(other.as_os_str().to_string_lossy().into_owned()),
        })
        .collect::<Vec<_>>()
        .join("/")
}

/// Turn an arbitrary label into a safe single file-name component.
pub fn sanitize_file_component(value: &str) -> String {
    let sanitized: String = value
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || matches!(c, '-' | '_') {
                c
            } else {
                '_'
            }
        })
        .collect();
    let trimmed = sanitized.trim_matches('_').to_string();
    if trimmed.is_empty() {
        "project".to_string()
    } else {
        trimmed
    }
}

/// Create or truncate a file with owner-only permissions where supported.
pub fn create_private_file(path: &Path) -> io::Result<File> {
    if let Some(parent) = path.parent() {
        if !parent.as_os_str().is_empty() {
            fs::create_dir_all(parent)?;
        }
    }

    let mut options = OpenOptions::new();
    options.write(true).create(true).truncate(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    let file = options.open(path)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(path, fs::Permissions::from_mode(0o600))?;
    }
    Ok(file)
}

/// Write a potentially sensitive file with owner-only permissions.
pub fn write_private_file(path: &Path, contents: impl AsRef<[u8]>) -> io::Result<()> {
    let mut file = create_private_file(path)?;
    file.write_all(contents.as_ref())?;
    file.flush()
}

/// Read a secret without echoing it on an interactive terminal.
pub fn read_secret(prompt: &str) -> io::Result<String> {
    let term = console::Term::stderr();
    if term.is_term() {
        if !prompt.is_empty() {
            eprint!("{prompt}");
            io::stderr().flush()?;
        }
        let value = term.read_secure_line()?;
        Ok(value.trim_end_matches(['\r', '\n']).to_string())
    } else {
        let mut input = String::new();
        io::stdin().read_line(&mut input)?;
        Ok(input.trim_end_matches(['\r', '\n']).to_string())
    }
}

/// Build an HTTP client with a clear user agent and a bounded connection timeout.
pub fn build_http_client() -> reqwest::Client {
    reqwest::Client::builder()
        .user_agent(concat!("supamigrate/", env!("CARGO_PKG_VERSION")))
        .connect_timeout(Duration::from_secs(30))
        .build()
        .unwrap_or_else(|_| reqwest::Client::new())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn encodes_url_path_segments() {
        assert_eq!(encode_path_segment("my bucket"), "my%20bucket");
        assert_eq!(encode_path_segment("a/b?c#d"), "a%2Fb%3Fc%23d");
        assert_eq!(encode_path_segment("."), "%2E");
        assert_eq!(encode_path_segment(".."), "%2E%2E");
        assert_eq!(
            encode_object_path("folder/hello world#1.jpg"),
            "folder/hello%20world%231.jpg"
        );
        assert_eq!(encode_object_path("../etc/passwd"), "%2E%2E/etc/passwd");
    }

    #[test]
    fn accepts_nested_relative_paths() {
        assert_eq!(
            safe_relative_path("./folder/sub/file.ts").unwrap(),
            PathBuf::from("folder").join("sub").join("file.ts")
        );
    }

    #[test]
    fn rejects_traversal_absolute_and_backslash_paths() {
        for raw in [
            "../evil",
            "folder/../../evil",
            "/etc/passwd",
            "..\\evil",
            "C:\\evil",
            "C:/evil",
            "",
            ".",
            "folder/\0file",
        ] {
            assert!(safe_relative_path(raw).is_err(), "should reject {raw:?}");
        }
    }

    #[test]
    fn converts_paths_to_forward_slashes() {
        let path = Path::new("folder").join("sub").join("file.ts");
        assert_eq!(path_to_slash_string(&path), "folder/sub/file.ts");
    }

    #[test]
    fn sanitizes_file_components() {
        assert_eq!(sanitize_file_component("../../prod"), "prod");
        assert_eq!(sanitize_file_component("my project"), "my_project");
        assert_eq!(sanitize_file_component("..."), "project");
    }

    #[test]
    fn private_file_is_owner_only_on_unix() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("secret.txt");
        write_private_file(&path, "value").unwrap();
        assert_eq!(fs::read_to_string(&path).unwrap(), "value");
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = fs::metadata(&path).unwrap().permissions().mode() & 0o777;
            assert_eq!(mode, 0o600);
        }
    }
}
