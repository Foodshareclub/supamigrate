pub mod backup;
pub mod config;
pub mod doctor;
pub mod migrate;
pub mod restore;
pub mod secrets;
pub mod storage;
pub mod vault;

use crate::config::ProjectConfig;
use anyhow::{bail, Result};

/// Reject copy or sync operations that point at the same Supabase project.
pub fn ensure_distinct_projects(source: &ProjectConfig, target: &ProjectConfig) -> Result<()> {
    if source.same_project_ref(target) {
        bail!(
            "Source and target must be different projects (both use '{}')",
            source.project_ref
        );
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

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

    #[test]
    fn rejects_same_project_reference() {
        let error = ensure_distinct_projects(&project("same"), &project(" SAME ")).unwrap_err();
        assert!(error.to_string().contains("different projects"));
        assert!(ensure_distinct_projects(&project("source"), &project("target")).is_ok());
    }
}
