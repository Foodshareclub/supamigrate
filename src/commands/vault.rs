use crate::cli::{VaultArgs, VaultCommands};
use crate::commands::ensure_distinct_projects;
use crate::config::{Config, ProjectConfig};
use crate::db::{VaultBackup, VaultClient};
use crate::util::write_private_file;
use anyhow::{bail, Result};
use console::style;
use std::fs;
use std::io::{self, Write};
use std::path::Path;

pub fn run(args: VaultArgs, config: &Config) -> Result<()> {
    match args.command {
        VaultCommands::List { project } => list_secrets(&project, config),
        VaultCommands::Export { project, output } => export_secrets(&project, &output, config),
        VaultCommands::Import { project, file } => import_secrets(&project, &file, config),
        VaultCommands::Copy { from, to } => copy_secrets(&from, &to, config),
    }
}

fn list_secrets(project_name: &str, config: &Config) -> Result<()> {
    let project = config.get_project(project_name)?;
    let client = VaultClient::new(project.database_target());

    if !client.is_vault_enabled()? {
        println!(
            "{} Vault extension is not enabled in project '{}'",
            style("ℹ").blue(),
            project_name
        );
        println!("  Enable it with: CREATE EXTENSION IF NOT EXISTS supabase_vault");
        return Ok(());
    }

    let secrets = client.list_secrets()?;

    println!(
        "\n{} Vault Secrets in {} ({} found)",
        style("🔐").bold(),
        project_name,
        secrets.len()
    );
    println!("{:-<60}", "");

    if secrets.is_empty() {
        println!("  No vault secrets found");
    } else {
        for secret in secrets {
            let desc = secret.description.as_deref().unwrap_or("(no description)");
            println!(
                "  {} {} - {}",
                style("•").cyan(),
                style(&secret.name).bold(),
                style(desc).dim()
            );
        }
    }

    println!(
        "\n{} Vault secrets contain actual values (unlike edge function secrets)",
        style("ℹ").blue()
    );

    Ok(())
}

fn export_secrets(project_name: &str, output: &Path, config: &Config) -> Result<()> {
    let project = config.get_project(project_name)?;
    let client = VaultClient::new(project.database_target());

    if !client.is_vault_enabled()? {
        println!(
            "{} Vault extension is not enabled in project '{}'",
            style("⚠").yellow(),
            project_name
        );
        return Ok(());
    }

    let backup = client.backup()?;

    if backup.secrets.is_empty() {
        println!("{} No vault secrets to export", style("ℹ").blue());
        return Ok(());
    }

    // Security warning
    println!(
        "\n{} {} This file will contain DECRYPTED secret values!",
        style("⚠").yellow().bold(),
        style("WARNING:").yellow().bold()
    );
    println!("  Store it securely and delete after use.\n");

    print!("Proceed with export? [y/N] ");
    io::stdout().flush()?;

    let mut input = String::new();
    io::stdin().read_line(&mut input)?;

    if !input.trim().eq_ignore_ascii_case("y") {
        println!("{} Export cancelled", style("✗").red());
        return Ok(());
    }

    let json = serde_json::to_string_pretty(&backup)?;
    write_private_file(output, json)?;

    println!(
        "\n{} Exported {} vault secrets to {}",
        style("✓").green(),
        backup.secrets.len(),
        output.display()
    );

    Ok(())
}

fn import_secrets(project_name: &str, file: &Path, config: &Config) -> Result<()> {
    let project = config.get_project(project_name)?;
    let client = VaultClient::new(project.database_target());

    if !client.is_vault_enabled()? {
        bail!(
            "Vault extension is not enabled in project '{}'. Enable it with: CREATE EXTENSION IF NOT EXISTS supabase_vault",
            project_name
        );
    }

    let content = fs::read_to_string(file)?;
    let backup: VaultBackup = serde_json::from_str(&content)?;

    if backup.secrets.is_empty() {
        println!("{} No secrets found in file", style("ℹ").blue());
        return Ok(());
    }

    println!(
        "\n{} Importing {} vault secrets to {}",
        style("🔐").bold(),
        backup.secrets.len(),
        project_name
    );

    for secret in &backup.secrets {
        let desc = secret.description.as_deref().unwrap_or("(no description)");
        println!("  {} {} - {}", style("•").cyan(), secret.name, desc);
    }

    print!("\nProceed? [y/N] ");
    io::stdout().flush()?;

    let mut input = String::new();
    io::stdin().read_line(&mut input)?;

    if !input.trim().eq_ignore_ascii_case("y") {
        println!("{} Import cancelled", style("✗").red());
        return Ok(());
    }

    let count = client.restore(&backup)?;

    println!(
        "\n{} Imported {} vault secrets (skipped {} existing)",
        style("✓").green(),
        count,
        backup.secrets.len() - count
    );

    Ok(())
}

fn copy_secrets(from_name: &str, to_name: &str, config: &Config) -> Result<()> {
    let source = config.get_project(from_name)?;
    let target = config.get_project(to_name)?;
    ensure_distinct_projects(source, target)?;

    let source_client = VaultClient::new(source.database_target());
    let target_client = VaultClient::new(target.database_target());

    if !source_client.is_vault_enabled()? {
        bail!(
            "Vault extension is not enabled in source project '{}'. Enable it with: CREATE EXTENSION IF NOT EXISTS supabase_vault",
            from_name
        );
    }

    if !target_client.is_vault_enabled()? {
        bail!(
            "Vault extension is not enabled in target project '{}'. Enable it with: CREATE EXTENSION IF NOT EXISTS supabase_vault",
            to_name
        );
    }

    let backup = source_client.backup()?;

    if backup.secrets.is_empty() {
        println!(
            "{} No vault secrets found in {}",
            style("ℹ").blue(),
            from_name
        );
        return Ok(());
    }

    println!(
        "\n{} Copying {} vault secrets from {} to {}",
        style("🔐").bold(),
        backup.secrets.len(),
        from_name,
        to_name
    );

    for secret in &backup.secrets {
        let desc = secret.description.as_deref().unwrap_or("(no description)");
        println!("  {} {} - {}", style("•").cyan(), secret.name, desc);
    }

    print!("\nProceed? [y/N] ");
    io::stdout().flush()?;

    let mut input = String::new();
    io::stdin().read_line(&mut input)?;

    if !input.trim().eq_ignore_ascii_case("y") {
        println!("{} Copy cancelled", style("✗").red());
        return Ok(());
    }

    let count = target_client.restore(&backup)?;

    println!(
        "\n{} Copied {} vault secrets (skipped {} existing)",
        style("✓").green(),
        count,
        backup.secrets.len() - count
    );

    Ok(())
}

/// Backup vault secrets from a project (called by backup command)
pub fn backup_vault(project: &ProjectConfig) -> Result<Option<VaultBackup>> {
    let client = VaultClient::new(project.database_target());

    if !client.is_vault_enabled()? {
        return Ok(None);
    }

    let backup = client.backup()?;
    if backup.secrets.is_empty() {
        return Ok(None);
    }

    Ok(Some(backup))
}

/// Restore vault secrets from backup
pub fn restore_vault(backup: &VaultBackup, target: &ProjectConfig) -> Result<usize> {
    let client = VaultClient::new(target.database_target());

    if !client.is_vault_enabled()? {
        bail!(
            "Vault extension is not enabled in target project. Enable it with: CREATE EXTENSION IF NOT EXISTS supabase_vault"
        );
    }

    Ok(client.restore(backup)?)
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
    fn copy_rejects_same_project_before_database_queries() {
        let mut config = Config::default();
        config.add_project("source".to_string(), project("same-ref"));
        config.add_project("target".to_string(), project("Same-Ref"));
        let error = copy_secrets("source", "target", &config).unwrap_err();
        assert!(error.to_string().contains("different projects"));
    }
}
