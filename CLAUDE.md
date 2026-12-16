# CLAUDE.md

This file provides guidance to Claude Code (claude.ai/code) when working with code in this repository.

## Project Overview

Supamigrate is a Rust CLI tool for migrating Supabase projects — database schema, data, storage, and edge functions between environments.

**Self-hosted Supabase:**
- Studio (dashboard): https://studio.foodshare.club
- API: https://api.foodshare.club

> **Deployment & Usage Rules**: Manual migrations or backups via SSH on the VPS are strictly forbidden. All operations against `api.foodshare.club` must go through the GitHub Actions CI/CD pipeline with full-scale secrets injected securely.

## Build & Development Commands

```bash
# Build
cargo build
cargo build --release

# Test
cargo test
cargo test --all-features

# Lint & Format
cargo fmt --all -- --check
cargo clippy --all-targets --all-features -- -D warnings -D clippy::all -D clippy::pedantic -A clippy::module_name_repetitions

# Run locally
cargo run -- <command>
```

## Architecture

The codebase follows a modular structure with clear separation of concerns:

```
src/
├── main.rs         # Entry point, tracing setup, command dispatch
├── backup_metadata.rs # Shared backup metadata schema for backup and restore
├── cli.rs          # Clap-based CLI definitions (Commands, Args structs)
├── config.rs       # TOML config loading (honors --config), defaults, DatabaseTarget
├── error.rs        # Custom error types using thiserror
├── util.rs         # URL encoding, path safety, private files, secure prompts
├── commands/       # Command implementations
│   ├── migrate.rs  # Project-to-project migration
│   ├── backup.rs   # Backup to local disk
│   ├── restore.rs  # Restore from backup
│   ├── storage.rs  # Storage-only operations (list, sync, download, upload)
│   ├── vault.rs    # Vault secrets management (list, export, import, copy)
│   ├── secrets.rs  # Edge function secrets (list names)
│   ├── doctor.rs   # System dependency checks
│   └── config.rs   # Config management (init, add, list, show)
├── db/             # Database operations using pg_dump/psql
│   ├── dump.rs     # pg_dump wrapper with auto-version detection
│   ├── restore.rs  # psql restore
│   ├── vault.rs    # Supabase Vault secrets via SQL
│   └── transform.rs# SQL transformations
├── storage/        # Supabase Storage API client
│   ├── client.rs   # HTTP client for storage operations
│   ├── restore.rs  # Preflight storage validation and restore plan
│   └── transfer.rs # Parallel file transfers with progress
└── functions/      # Edge Functions via Supabase Management API
    ├── client.rs   # Backup/restore Deno edge functions
    └── secrets.rs  # Edge function secrets API client
```

## Key Design Patterns

- **Async runtime**: tokio with full features
- **HTTP client**: reqwest with rustls (no OpenSSL dependency for cross-platform builds)
- **CLI parsing**: clap with derive macros and env var support
- **Error handling**: thiserror for library errors, anyhow for application errors
- **Progress display**: indicatif for progress bars on storage transfers
- **Database operations**: Shell out to pg_dump/psql with automatic version detection; password via `PGPASSWORD`, SQL via stdin, `ON_ERROR_STOP=1`
- **Vault secrets**: Direct SQL queries to `vault.decrypted_secrets` view
- **Auth tokens**: `service_key` for project Storage API; `access_token` (personal access token) for Edge Functions and Secrets Management API
- **Path safety**: Validate untrusted paths with `util::safe_relative_path` before joining to local directories
- **Preflight safety**: `backup`, `migrate`, and `restore` validate required credentials, distinct migration projects, local backup components, storage files, and function metadata before prompts or target writes. `backup` and `restore` support `--dry-run`. Copy/sync commands reject the same project reference.
- **Atomic local writes**: Config, metadata, and secret files are replaced atomically with owner-only permissions. Backups stage in a private directory and rename into place on success.

## Configuration

Config is loaded once per command from `--config` / `SUPAMIGRATE_CONFIG`, or in order: `./supamigrate.toml`, `~/.config/supamigrate/config.toml`, `~/.supamigrate.toml`. Defaults exclude Supabase-managed schemas including `auth` and `storage`.

Projects are referenced by alias (e.g., "production", "staging") defined in config.

## CI/CD

The pipeline (.github/workflows/pipeline.yml) builds 6 platform binaries on tag push:
- linux-x86_64, linux-x86_64-musl, linux-aarch64
- darwin-x86_64, darwin-aarch64
- windows-x86_64

Releases are automated: update version in Cargo.toml, tag with `v*`, push.

## Clippy Configuration

The codebase allows certain clippy lints (see main.rs):
- `clippy::uninlined_format_args`
- `clippy::doc_markdown`
- `clippy::cast_precision_loss`
- `clippy::struct_excessive_bools`
- `clippy::too_many_lines`
- `clippy::single_match_else`

## Commit Style

Use conventional commits: `feat:`, `fix:`, `docs:`, `test:`, `chore:`
