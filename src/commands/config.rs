use crate::cli::{ConfigArgs, ConfigCommands};
use crate::config::{generate_sample_config, Config, ProjectConfig};
use crate::util::{read_secret, write_private_file};
use anyhow::{bail, Result};
use console::style;
use std::path::{Path, PathBuf};

pub fn run(args: ConfigArgs, config_path: Option<&Path>) -> Result<()> {
    match args.command {
        ConfigCommands::Init { output } => init_config(&output),
        ConfigCommands::Add {
            alias,
            project_ref,
            db_password,
            db_host,
            db_port,
            db_user,
            api_url,
            service_key,
            access_token,
        } => {
            if alias.trim().is_empty() {
                bail!("Project alias cannot be empty");
            }
            if project_ref.trim().is_empty() {
                bail!("Project reference cannot be empty");
            }
            let db_password = match db_password {
                Some(password) if !password.is_empty() => password,
                Some(_) => bail!("Database password cannot be empty"),
                None => {
                    let password = read_secret("Database password: ")?;
                    if password.is_empty() {
                        bail!("Database password cannot be empty");
                    }
                    password
                }
            };
            let clean_optional = |value: Option<String>| {
                value
                    .map(|item| item.trim().to_string())
                    .filter(|item| !item.is_empty())
            };
            add_project(
                &alias,
                ProjectConfig {
                    project_ref: project_ref.trim().to_string(),
                    db_password,
                    service_key: clean_optional(service_key),
                    db_host: clean_optional(db_host),
                    db_port,
                    db_user: clean_optional(db_user),
                    api_url: clean_optional(api_url),
                    access_token: clean_optional(access_token),
                },
                config_path,
            )
        }
        ConfigCommands::List => list_projects(config_path),
        ConfigCommands::Show => show_config(config_path),
    }
}

fn init_config(output: &Path) -> Result<()> {
    if output.exists() {
        println!(
            "{} Config file already exists: {}",
            style("⚠️").yellow(),
            output.display()
        );
        return Ok(());
    }

    let sample = generate_sample_config();
    write_private_file(output, sample)?;

    println!(
        "{} Created config file: {}",
        style("✓").green(),
        output.display()
    );
    println!("\nEdit the file to add your Supabase project credentials.");

    Ok(())
}

fn add_project(alias: &str, project: ProjectConfig, config_path: Option<&Path>) -> Result<()> {
    let config_path =
        config_path.map_or_else(|| PathBuf::from("./supamigrate.toml"), Path::to_path_buf);

    let mut config = if config_path.exists() {
        Config::load(Some(&config_path))?
    } else {
        Config::default()
    };

    let project_ref = project.project_ref.clone();
    config.add_project(alias.to_string(), project);
    config.save(&config_path)?;

    println!(
        "{} Added project '{}' ({}) to {}",
        style("✓").green(),
        alias,
        project_ref,
        config_path.display()
    );

    Ok(())
}

fn list_projects(config_path: Option<&Path>) -> Result<()> {
    let config = Config::load(config_path)?;

    println!("\n{} Configured Projects", style("📋").bold());
    println!("{:-<50}", "");

    if config.projects.is_empty() {
        println!("  No projects configured");
        println!("\n  Run 'supamigrate config init' to create a config file");
    } else {
        let mut projects: Vec<_> = config.projects.iter().collect();
        projects.sort_by(|a, b| a.0.cmp(b.0));
        for (alias, project) in projects {
            let storage = if project.has_storage_access() {
                style("✓").green()
            } else {
                style("✗").red()
            };
            let secrets = if project.has_secrets_access() {
                style("✓").green()
            } else {
                style("✗").red()
            };
            println!(
                "  {} {} → {} (storage: {}, functions/secrets: {})",
                style("•").cyan(),
                alias,
                project.project_ref,
                storage,
                secrets
            );
        }
    }

    Ok(())
}

fn show_config(config_path: Option<&Path>) -> Result<()> {
    let config = Config::load(config_path)?;

    println!("\n{} Current Configuration", style("⚙️").bold());
    println!("{:-<50}", "");

    println!("\nDefaults:");
    println!(
        "  Parallel transfers: {}",
        config.defaults.parallel_transfers
    );
    println!("  Compress backups: {}", config.defaults.compress_backups);
    println!("  Excluded schemas:");
    for schema in &config.defaults.excluded_schemas {
        println!("    - {}", schema);
    }

    println!("\nProjects:");
    let mut projects: Vec<_> = config.projects.iter().collect();
    projects.sort_by(|a, b| a.0.cmp(b.0));
    for (alias, project) in projects {
        println!("  [{}]", alias);
        println!("    project_ref: {}", project.project_ref);
        println!("    db_password: ****");
        println!(
            "    service_key: {}",
            if project.has_service_key() {
                "****"
            } else {
                "(not set)"
            }
        );
        println!(
            "    access_token: {}",
            if project.has_access_token() {
                "****"
            } else {
                "(not set)"
            }
        );
        if let Some(host) = &project.db_host {
            println!("    db_host: {}", host);
        }
        if let Some(port) = &project.db_port {
            println!("    db_port: {}", port);
        }
        if let Some(user) = &project.db_user {
            println!("    db_user: {}", user);
        }
        if let Some(api_url) = &project.api_url {
            println!("    api_url: {}", api_url);
        }
    }

    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn add_project_honors_explicit_config_path() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("custom.toml");
        let project = ProjectConfig {
            project_ref: "abc123".to_string(),
            db_password: "password".to_string(),
            service_key: None,
            db_host: None,
            db_port: None,
            db_user: None,
            api_url: None,
            access_token: None,
        };
        add_project("prod", project, Some(&path)).unwrap();
        let config = Config::load(Some(&path)).unwrap();
        assert_eq!(config.get_project("prod").unwrap().project_ref, "abc123");
    }
}
