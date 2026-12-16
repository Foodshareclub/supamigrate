use serde::{Deserialize, Serialize};

/// Metadata written in the backup directory after all components succeed.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct BackupMetadata {
    #[serde(default)]
    pub project_ref: String,
    #[serde(default)]
    pub timestamp: String,
    #[serde(default)]
    pub schema_only: bool,
    #[serde(default)]
    pub include_storage: bool,
    #[serde(default)]
    pub include_functions: bool,
    #[serde(default)]
    pub include_secrets: bool,
    #[serde(default)]
    pub secrets_count: usize,
    #[serde(default)]
    pub include_vault: bool,
    #[serde(default)]
    pub vault_count: usize,
    #[serde(default = "default_compressed")]
    pub compressed: bool,
}

fn default_compressed() -> bool {
    true
}
