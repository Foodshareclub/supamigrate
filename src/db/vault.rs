use crate::config::DatabaseTarget;
use crate::db::psql_query;
use crate::error::{Result, SupamigrateError};
use serde::{Deserialize, Serialize};
use tracing::debug;

/// A secret stored in Supabase Vault
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct VaultSecret {
    pub id: String,
    pub name: String,
    pub secret: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
    pub created_at: String,
    pub updated_at: String,
}

/// Backup structure for vault secrets
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct VaultBackup {
    pub secrets: Vec<VaultSecret>,
    pub exported_at: String,
}

/// Quote a string as a PostgreSQL SQL literal (standard_conforming_strings=on).
fn sql_literal(value: &str) -> String {
    format!("'{}'", value.replace('\'', "''"))
}

fn list_secrets_sql() -> &'static str {
    r"
            SELECT COALESCE(
                json_agg(
                    json_build_object(
                        'id', id::text,
                        'name', name,
                        'secret', decrypted_secret,
                        'description', description,
                        'created_at', created_at::text,
                        'updated_at', updated_at::text
                    )
                ),
                '[]'::json
            )::text
            FROM vault.decrypted_secrets
        "
}

/// Supabase signature: vault.create_secret(new_secret, new_name, new_description).
fn create_secret_sql(name: &str, value: &str, description: Option<&str>) -> String {
    if let Some(desc) = description {
        format!(
            "SELECT vault.create_secret({}, {}, {})::text",
            sql_literal(value),
            sql_literal(name),
            sql_literal(desc)
        )
    } else {
        format!(
            "SELECT vault.create_secret({}, {})::text",
            sql_literal(value),
            sql_literal(name)
        )
    }
}

/// Supabase signature: vault.update_secret(secret_id, new_secret, new_name, new_description).
fn update_secret_sql(
    id: &str,
    new_value: &str,
    new_name: Option<&str>,
    new_description: Option<&str>,
) -> String {
    let name_part = new_name.map_or_else(|| "NULL".to_string(), sql_literal);
    let desc_part = new_description.map_or_else(|| "NULL".to_string(), sql_literal);
    format!(
        "SELECT vault.update_secret({}, {}, {}, {})",
        sql_literal(id),
        sql_literal(new_value),
        name_part,
        desc_part
    )
}

fn secret_exists_sql(name: &str) -> String {
    format!(
        "SELECT COUNT(*) FROM vault.secrets WHERE name = {}",
        sql_literal(name)
    )
}

/// Client for interacting with Supabase Vault via SQL
pub struct VaultClient {
    target: DatabaseTarget,
}

impl VaultClient {
    pub fn new(target: DatabaseTarget) -> Self {
        Self { target }
    }

    /// Execute a SQL query through stdin and return stdout. Secret values are
    /// never placed in argv or logged.
    fn query(&self, sql: &str) -> Result<String> {
        debug!("Executing vault SQL query");
        let output = psql_query(&self.target, sql).map_err(|error| match error {
            SupamigrateError::PsqlNotFound => SupamigrateError::Vault(
                "psql not found. Please install PostgreSQL client tools.".to_string(),
            ),
            other => SupamigrateError::Vault(format!("Query failed: {other}")),
        })?;
        Ok(output.trim().to_string())
    }

    /// Execute a SQL query that returns JSON
    fn query_json<T: for<'de> Deserialize<'de>>(&self, sql: &str) -> Result<T> {
        let output = self.query(sql)?;
        if output.is_empty() {
            return Err(SupamigrateError::Vault("Empty response".to_string()));
        }
        serde_json::from_str(&output).map_err(|error| {
            SupamigrateError::Vault(format!("Failed to parse vault JSON response: {error}"))
        })
    }

    /// Check if the vault extension is enabled in the database
    pub fn is_vault_enabled(&self) -> Result<bool> {
        let sql = "SELECT EXISTS (SELECT 1 FROM pg_extension WHERE extname = 'supabase_vault')";
        let result = self.query(sql)?;
        Ok(result == "t" || result == "true")
    }

    /// List all secrets from the vault (with decrypted values)
    pub fn list_secrets(&self) -> Result<Vec<VaultSecret>> {
        // First check if vault is enabled
        if !self.is_vault_enabled()? {
            return Ok(vec![]);
        }

        self.query_json(list_secrets_sql())
    }

    /// Create a new secret in the vault
    pub fn create_secret(
        &self,
        name: &str,
        value: &str,
        description: Option<&str>,
    ) -> Result<String> {
        self.query(&create_secret_sql(name, value, description))
    }

    /// Update an existing secret
    #[allow(dead_code)]
    pub fn update_secret(
        &self,
        id: &str,
        new_value: &str,
        new_name: Option<&str>,
        new_description: Option<&str>,
    ) -> Result<()> {
        self.query(&update_secret_sql(id, new_value, new_name, new_description))?;
        Ok(())
    }

    /// Backup all vault secrets
    pub fn backup(&self) -> Result<VaultBackup> {
        let secrets = self.list_secrets()?;
        Ok(VaultBackup {
            secrets,
            exported_at: chrono::Utc::now().to_rfc3339(),
        })
    }

    /// Restore secrets from a backup
    pub fn restore(&self, backup: &VaultBackup) -> Result<usize> {
        let mut count = 0;

        for secret in &backup.secrets {
            // Check if secret with same name exists
            let check_sql = secret_exists_sql(&secret.name);
            let exists = self.query(&check_sql)?.parse::<i32>().unwrap_or(0) > 0;

            if exists {
                debug!("Secret '{}' already exists, skipping", secret.name);
                continue;
            }

            self.create_secret(&secret.name, &secret.secret, secret.description.as_deref())?;
            count += 1;
        }

        Ok(count)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_vault_backup_serialization() {
        let backup = VaultBackup {
            secrets: vec![VaultSecret {
                id: "123".to_string(),
                name: "API_KEY".to_string(),
                secret: "secret_value".to_string(),
                description: Some("Test key".to_string()),
                created_at: "2024-01-01T00:00:00Z".to_string(),
                updated_at: "2024-01-01T00:00:00Z".to_string(),
            }],
            exported_at: "2024-01-01T00:00:00Z".to_string(),
        };

        let json = serde_json::to_string_pretty(&backup).unwrap();
        assert!(json.contains("API_KEY"));
        assert!(json.contains("secret_value"));
    }

    #[test]
    fn test_sql_literal_escapes_quotes_and_preserves_text() {
        assert_eq!(sql_literal("plain"), "'plain'");
        assert_eq!(sql_literal("it's"), "'it''s'");
        assert_eq!(sql_literal("line1\nline2\\path"), "'line1\nline2\\path'");
    }

    #[test]
    fn list_secrets_sql_reads_plaintext_decrypted_secret() {
        let sql = list_secrets_sql();
        assert!(sql.contains("'secret', decrypted_secret"));
        assert!(!sql.contains("'secret', secret"));
        assert!(sql.contains("FROM vault.decrypted_secrets"));
    }

    #[test]
    fn create_secret_sql_matches_supabase_argument_order() {
        assert_eq!(
            create_secret_sql("API_KEY", "s3cr3t", Some("prod key")),
            "SELECT vault.create_secret('s3cr3t', 'API_KEY', 'prod key')::text"
        );
        assert_eq!(
            create_secret_sql("API_KEY", "s3cr3t", None),
            "SELECT vault.create_secret('s3cr3t', 'API_KEY')::text"
        );
    }

    #[test]
    fn update_secret_sql_matches_supabase_argument_order() {
        assert_eq!(
            update_secret_sql("uuid-1", "new-value", Some("NEW_NAME"), Some("desc")),
            "SELECT vault.update_secret('uuid-1', 'new-value', 'NEW_NAME', 'desc')"
        );
        assert_eq!(
            update_secret_sql("uuid-1", "new-value", None, None),
            "SELECT vault.update_secret('uuid-1', 'new-value', NULL, NULL)"
        );
    }

    #[test]
    fn secret_exists_sql_uses_secrets_table_and_escapes_name() {
        assert_eq!(
            secret_exists_sql("it's"),
            "SELECT COUNT(*) FROM vault.secrets WHERE name = 'it''s'"
        );
    }
}
