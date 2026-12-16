---
name: supamigrate-patterns
description: Architecture and patterns for the supamigrate Rust CLI. Use when understanding the codebase, command pattern, error handling, config loading, or pg_dump/psql wrappers.
---

<objective>
Understand and extend the supamigrate CLI following its established patterns for command dispatch, error handling, config management, and database operations.
</objective>

<essential_principles>
## Architecture

```
src/
├── main.rs         # Entry point, tracing setup, config loading, command dispatch
├── backup_metadata.rs # Shared backup metadata schema for backup and restore
├── cli.rs          # Clap-based CLI definitions (Commands, Args structs)
├── config.rs       # TOML config loading, defaults, DatabaseTarget
├── error.rs        # Custom error types (thiserror)
├── util.rs         # URL encoding, path safety, private files, secure prompts
├── commands/       # Command implementations (receive &Config from main)
│   ├── migrate.rs  # Project-to-project migration
│   ├── backup.rs   # Backup to local disk
│   ├── restore.rs  # Restore from backup
│   ├── storage.rs  # Storage operations (list, sync, download, upload)
│   ├── vault.rs    # Vault secrets management
│   ├── secrets.rs  # Edge function secrets
│   ├── doctor.rs   # System dependency checks
│   └── config.rs   # Config management (init, add, list, show)
├── db/             # Database operations
│   ├── dump.rs     # pg_dump wrapper with auto-version detection
│   ├── restore.rs  # psql restore with ON_ERROR_STOP
│   ├── vault.rs    # Supabase Vault secrets via SQL
│   └── transform.rs# SQL transformations
├── storage/        # Supabase Storage API client
│   ├── client.rs   # URL-encoded HTTP client for storage operations
│   ├── restore.rs  # Preflight storage validation and restore plan
│   └── transfer.rs # Parallel transfers, recursive download, metadata sidecar
└── functions/      # Edge Functions via Supabase Management API
    ├── client.rs   # Backup/restore Deno edge functions (access_token)
    └── secrets.rs  # Edge function secrets API client (access_token)
```

## Key Design Patterns

### Command Pattern
- `main.rs` parses `Cli`, initializes tracing (`--verbose` adds `supamigrate=debug`), and loads `Config` once per command from `--config` / `SUPAMIGRATE_CONFIG` or default locations. `config` and `doctor` handle config loading themselves.
- Command handlers take `(args, &Config)` (or `(args, config_path)` for config commands). Nested helpers take `&ProjectConfig`; they must not reload the config.
- `Config::default()` uses safe `DefaultsConfig::default()` values: 4 parallel transfers, default excluded schemas, compression enabled.

### Error Handling
- `thiserror` for domain errors in `src/error.rs`.
- `anyhow` for application-level errors and context in commands.
- Fail closed: nonzero psql exit with `ON_ERROR_STOP=1`, storage errors counted and reported as command failures, requested vault/function/storage backup and restore failures propagate. Backups stage in a private temporary directory and rename into place only after all requested components succeed.
- Preflight: commands validate required credentials, distinct project references, local backup files, storage object paths, and function metadata before prompts or target writes. `backup`, `migrate`, and `restore` support `--dry-run` for plan validation. `storage sync`, `secrets copy`, and `vault copy` use `commands::ensure_distinct_projects`.
- Backup metadata uses the shared `backup_metadata::BackupMetadata` schema for both writing and restore parsing; do not duplicate it. Backup directories are staged through a `BackupStaging` guard that removes the private temporary directory on error.

### Credentials and Path Safety
- Database connections use `ProjectConfig::database_target()` and `DatabaseTarget::configure(&mut Command)`: password only via `PGPASSWORD`, host/user/port as separate args with `--no-password`. Never put passwords, connection URLs, or SQL containing secrets in argv or debug logs.
- psql queries (vault, server version) send SQL through stdin with `-X`, `-q`, `-t`, `-A`, `-v ON_ERROR_STOP=1`.
- `util::safe_relative_path` validates untrusted paths from storage objects, function tarballs, and backups before joining them to local directories.
- `util::encode_path_segment` / `encode_object_path` encode Storage API paths, including literal `.`/`..` segments; Management API project/slug URL segments are encoded too.
- Config and sensitive files use `util::write_private_file` / `create_private_file` (`0600` on Unix). `write_private_file` writes a temporary sibling and renames it into place atomically. Backup directories use `util::create_private_dir` (`0700` on Unix).
- API clients use `access_token` for Supabase Management API (functions + secrets) and `service_key` for project Storage API. Read both through `ProjectConfig::access_token_value()` / `service_key_value()`, which trim whitespace and treat blank values as unset.

### Database Operations
- `PgDump` streams dump output to a writer (`dump_to_writer`) or string; `--exclude-schema` is passed once per schema; `--clean --if-exists` is omitted for data-only dumps.
- `PgRestore` pipes SQL through psql stdin with `ON_ERROR_STOP=1` and fails on any non-zero exit status.
- Default excluded schemas include Supabase-managed schemas such as `auth`, `storage`, `extensions`, `realtime`, `graphql`, and `pg_*`. `migrate --exclude-schemas` adds to the defaults.

## Key Libraries

| Library | Purpose |
|---------|---------|
| tokio | Async runtime |
| clap | CLI parsing with derive macros and env vars |
| reqwest + rustls | HTTP client with connect timeout and user agent |
| thiserror / anyhow | Error handling |
| indicatif | Progress bars for transfers |
| serde + toml | Config and metadata serialization |
| flate2 + tar | Backup gzip compression and function tarball extraction |

## Build & Test

```bash
cargo build                    # Debug
cargo build --release --locked # Release
cargo test --all-features      # All tests
cargo fmt --all -- --check     # Format check
cargo clippy --all-targets --all-features -- -D warnings -D clippy::all -D clippy::pedantic -A clippy::module_name_repetitions
RUSTDOCFLAGS='-D warnings' cargo doc --no-deps --all-features --document-private-items
```

## CI/CD

Tag push triggers pipeline building 6 platform binaries:
- linux-x86_64, linux-x86_64-musl, linux-aarch64
- darwin-x86_64, darwin-aarch64, windows-x86_64

Releases: update Cargo.toml version, tag `v*`, push.
</essential_principles>

<success_criteria>
Code follows patterns when:
- [ ] New commands added to Commands enum and dispatched in main with loaded `Config`
- [ ] Errors use thiserror with descriptive messages and fail closed
- [ ] Config loaded once through `Config::load(config_path)`
- [ ] Database ops use `DatabaseTarget`/wrappers (not direct psql args with credentials)
- [ ] Untrusted paths pass through `safe_relative_path`; API paths are URL-encoded
- [ ] HTTP uses reqwest via `build_http_client` with rustls
- [ ] Long operations show progress with indicatif
</success_criteria>
