# Supamigrate

[![Pipeline](https://github.com/Foodshareclub/supamigrate/actions/workflows/pipeline.yml/badge.svg)](https://github.com/Foodshareclub/supamigrate/actions/workflows/pipeline.yml)
[![License](https://img.shields.io/badge/license-Apache--2.0-blue.svg)](LICENSE)
[![Supabase](https://img.shields.io/badge/Built%20for-Supabase-3ECF8E?logo=supabase&logoColor=white)](https://supabase.com)

A fast, cross-platform CLI tool for migrating and backing up [Supabase](https://supabase.com) projects — database schema, data, storage, and edge functions.

## Why Supamigrate?

- **One command** — Migrate entire projects between environments
- **Complete backups** — Database, storage, edge functions, RLS policies
- **CI/CD ready** — Automate daily backups to S3/R2/MinIO
- **Cross-platform** — Builds for Linux, macOS, Windows
- **Secure** — SBOM, attestations, no credentials stored in code

## Features

| Feature | Description |
|---------|-------------|
| **Full Migration** | Schema, data, triggers, RLS policies in one command |
| **Edge Functions** | Backup and restore Deno edge functions via Management API |
| **Vault Secrets** | Backup and restore Supabase Vault secrets with decrypted values |
| **Storage Sync** | Parallel bucket transfers with progress bars |
| **Backup & Restore** | Compressed backups with metadata |
| **Flexible** | Schema-only, data-only, or selective migrations |
| **Smart pg_dump** | Auto-detects PostgreSQL version and finds compatible client tools |

## Installation

### Build from Source

Pre-built release binaries and a crates.io package are not published yet.
Install directly from the GitHub repository with Rust 1.88 or newer:

```bash
cargo install --git https://github.com/Foodshareclub/supamigrate --locked
```

Or build a release binary manually:

```bash
git clone https://github.com/Foodshareclub/supamigrate.git
cd supamigrate
cargo build --release --locked
sudo mv target/release/supamigrate /usr/local/bin/
```

### Prerequisites

PostgreSQL client tools required for database operations:

```bash
# macOS
brew install postgresql@17  # Or your Supabase server version

# Ubuntu/Debian
sudo apt install postgresql-client-17

# Windows (via Chocolatey)
choco install postgresql
```

> **Note:** Supamigrate automatically detects your Supabase PostgreSQL version and finds a compatible local `pg_dump` binary. If you have multiple PostgreSQL versions installed, it will select the right one.

### Connection Pooling and IPv4-Only Networks

The default database host `db.<project_ref>.supabase.co` resolves to IPv6. If your
network has no IPv6 route (for example, GitHub Actions runners or some office
networks), `pg_dump` fails with `No route to host`. Use the Supabase Supavisor
**session pooler** instead of the direct host:

```toml
[projects.production]
project_ref = "your-project-ref"
db_password = "your-db-password"
# From Supabase Dashboard -> Connect -> Session pooler
db_host = "aws-0-<region>.pooler.supabase.com"
db_port = 5432
db_user = "postgres.your-project-ref"
```

Or add the project with the CLI:

```bash
supamigrate config add --alias production --project-ref your-project-ref \
  --db-host aws-0-<region>.pooler.supabase.com --db-port 5432 \
  --db-user postgres.your-project-ref
```

The database password is prompted without echo. You can also set
`SUPAMIGRATE_DB_PASSWORD` or pass `--db-password` (not recommended because it
appears in shell history and process arguments).

Use port `5432` (session mode). Transaction mode on port `6543` does not support
the session features `pg_dump` and schema restores need.

## Quick Start

### 1. Initialize Configuration

```bash
supamigrate config init
```

This creates `supamigrate.toml` (add to .gitignore!):

```toml
[projects.production]
project_ref = "your-project-ref"           # From Supabase dashboard URL
db_password = "your-db-password"           # Database password
service_key = "eyJhbGciOiJIUzI1NiIs..."    # Service role key (not anon!)
access_token = "sbp_xxxxxxxxxxxxx"         # Personal access token (for edge functions)

[projects.staging]
project_ref = "your-staging-ref"
db_password = "your-staging-password"
service_key = "eyJhbGciOiJIUzI1NiIs..."
access_token = "sbp_xxxxxxxxxxxxx"

[defaults]
parallel_transfers = 4
compress_backups = true
```

> **Where to find these values:**
> - `project_ref`: Your Supabase URL is `https://<project_ref>.supabase.co`
> - `db_password`: Project Settings → Database → Database password
> - `service_key`: Project Settings → API → `service_role` key (not anon!)
> - `access_token`: [Account → Access Tokens](https://supabase.com/dashboard/account/tokens) — required for edge functions and edge function secrets

> **Managed schemas:** Database dumps exclude Supabase-managed schemas by
default (`auth`, `storage`, `extensions`, `realtime`, `graphql`, and others).
Override `[defaults] excluded_schemas` in the config to change this. Passing
`migrate --exclude-schemas` adds extra schemas to the configured defaults.

### 2. Migrate Between Projects

```bash
# Full migration (production → staging)
supamigrate migrate --from production --to staging

# Include storage buckets and edge functions
supamigrate migrate --from production --to staging --include-storage --include-functions

# Schema only (no data) or data only (no schema)
supamigrate migrate --from production --to staging --schema-only
supamigrate migrate --from production --to staging --data-only

# Exclude extra schemas/tables and preview first
supamigrate migrate --from production --to staging --exclude-schemas audit --exclude-tables logs --dry-run
```

### 3. Backup & Restore

```bash
# Backup database + edge functions (functions require access_token)
supamigrate backup --project production

# Database-only backup (skip edge functions)
supamigrate backup --project production --no-functions

# Full backup (database + storage + edge functions + vault secrets)
supamigrate backup --project production --include-storage --include-vault

# Preview backup and restore plans without writing files or changing data
supamigrate backup --project production --dry-run
supamigrate restore --from ./backup/production_20240115_120000 --to staging --dry-run

# Restore to another project (include only the components you need)
supamigrate restore --from ./backup/production_20240115_120000 --to staging \
  --include-storage --include-functions --include-secrets --include-vault
```

`backup`, `migrate`, and `restore` validate required credentials, target
prerequisites, and local backup files before they prompt or change target
data. Use `--dry-run` to run the validation and show the plan without making
changes.

Backups write into a private temporary directory and move into place only after
all requested components succeed. If the command returns an error, it removes
the temporary directory and leaves no partial backup directory. If the process
is killed, a hidden temporary directory can remain. `backup --dry-run` validates
local configuration and credentials without connecting to the database;
`restore --dry-run` validates the local backup without connecting to the target
database. `--include-vault` fails when the Vault extension is not enabled.
Restore validates storage bucket names, object paths, and file readability
before it starts the database restore.

### 4. Vault Secrets Management

```bash
# List vault secrets
supamigrate vault list --project production

# Export vault secrets (with decrypted values)
supamigrate vault export --project production --output secrets.json

# Import vault secrets
supamigrate vault import --project staging --file secrets.json

# Copy vault secrets between projects
supamigrate vault copy --from production --to staging
```

## What Gets Backed Up

| Component | Included in backup | Flag |
|-----------|--------------------|------|
| Tables, views, indexes, functions, triggers, RLS policies (non-managed schemas) | Always | - |
| Database compression (gzip) | Config default (`compress_backups = true`) | `--compress` / `--no-compress` |
| Storage buckets, visibility, files & content types | Optional | `--include-storage` |
| Edge Functions (Deno) | Default (requires `access_token`) | `--no-functions` to skip |
| Vault secrets (decrypted) | Optional | `--include-vault` |
| Edge Function secret names | Automatic when `access_token` is configured | Restore with `--include-secrets` |

> **Security Note:** Vault secrets are exported with decrypted values. Edge function secret *values* are not accessible via API — only names are backed up. Experimental or incomplete vault backups fail the command instead of reporting success. Config, metadata, and secret files written by supamigrate are owner-readable only (`0600`) on Unix. Sensitive files are replaced atomically, and backup staging/final directories use owner-only permissions (`0700`).

Optional `service_key` and `access_token` values are trimmed when used. If
they contain only whitespace, supamigrate treats them as not configured.

## Commands

| Command | Description |
|---------|-------------|
| `migrate` | Migrate between Supabase projects (database, optional storage/functions) |
| `backup` | Backup project to local disk |
| `restore` | Restore from backup |
| `storage list` | List storage buckets |
| `storage sync` | Sync storage between projects |
| `storage download` | Download storage buckets to a local directory |
| `storage upload` | Upload a local directory recursively to a bucket |
| `vault list` | List vault secrets |
| `vault export` | Export vault secrets (with values) |
| `vault import` | Import vault secrets |
| `vault copy` | Copy vault secrets between projects |
| `secrets list` | List edge function secret names |
| `secrets export` | Export secret names to an env template |
| `secrets import` | Import secret values from an env file |
| `secrets copy` | Copy secrets between projects (prompts for values) |
| `config init` | Create config file |
| `config add` | Add a project (prompts for password) |
| `config list` | List configured projects |
| `config show` | Show non-secret configuration |
| `doctor` | Check system dependencies |

Run `supamigrate <command> --help` for details.

`storage sync`, `secrets copy`, and `vault copy` reject operations where the
source and target resolve to the same project reference (case-insensitive).

## CI/CD Integration

### Automated Daily Backups (GitHub Actions)

```yaml
name: Daily Backup
on:
  schedule:
    - cron: '0 2 * * *'  # 2 AM UTC daily
  workflow_dispatch:

jobs:
  backup:
    runs-on: ubuntu-latest
    steps:
      - name: Install supamigrate
        run: |
          cargo install --git https://github.com/Foodshareclub/supamigrate --locked
          sudo apt-get install -y postgresql-client

      - name: Create config
        run: |
          cat > supamigrate.toml << EOF
          [projects.production]
          project_ref = "${{ secrets.SUPABASE_PROJECT_REF }}"
          db_password = "${{ secrets.SUPABASE_DB_PASSWORD }}"
          service_key = "${{ secrets.SUPABASE_SERVICE_KEY }}"
          access_token = "${{ secrets.SUPABASE_ACCESS_TOKEN }}"
          EOF

      - name: Backup
        run: supamigrate backup --project production --include-storage

      - name: Upload to S3/R2
        run: |
          # Upload backup to your storage
          aws s3 cp ./backup/ s3://your-bucket/backups/ --recursive
```

### Required Secrets

| Secret | Description |
|--------|-------------|
| `SUPABASE_PROJECT_REF` | Project reference (from URL) |
| `SUPABASE_DB_PASSWORD` | Database password |
| `SUPABASE_SERVICE_KEY` | Service role key |
| `SUPABASE_ACCESS_TOKEN` | Personal access token (for edge functions) |

### Self-Hosted Supabase Backup Setup

To use the included GitHub Actions backup pipeline with a self-hosted Supabase instance, go to your repository's actions secrets:
`https://github.com/<your-username>/<your-repo>/settings/secrets/actions`

For IPv4-only networks, set `db_host`, `db_port = 5432`, and `db_user = "postgres.<project_ref>"`
in `supamigrate.toml` as described in [Connection Pooling and IPv4-Only Networks](#connection-pooling-and-ipv4-only-networks).

#### Secrets to Configure

**Database Connection (GitHub Secrets ONLY)**
> [!CAUTION]
> Manual backups or migrations via SSH on the VPS are strictly forbidden. All operations against the production database must go through the GitHub Actions CI/CD pipeline. These variables MUST be injected via GitHub Secrets in full scale to avoid exposure in local configuration files.

```text
SUPABASE_POOLER_HOST = <your-db-hostname>
SUPABASE_DB_USER = postgres
SUPABASE_DB_PASS = <your-database-password-via-secret>
```

**Backup Pipeline Toggle**
To enable the backup pipeline to run on this repository, you MUST add the following **Repository Variable** (Settings → Secrets and variables → Actions → Variables):
```text
ENABLE_BACKUPS = true
```

**Optional (can be removed, no longer used)**
```text
SUPABASE_PROJECT_ID = (not needed for self-hosted)
```

#### What Changed
The workflow connects to your self-hosted Supabase instance instead of a cloud instance.
**Before:** Connected to cloud instance `<your-cloud-project-id>`
**After:** Connects to self-hosted instance at `<your-db-hostname>`

#### Backup Schedule
- **Frequency:** Daily at 2 AM UTC
- **Storage:** Cloudflare R2 bucket
- **Retention:** 30 days (automatic cleanup)
- **What's backed up:**
  - Full database dump
  - RLS policies
  - Triggers & functions
  - Edge functions
  - Auth configuration
  - Secrets (names only)
  - Cron jobs

#### Next Steps
1. Go to GitHub repository secrets
2. Update the secrets listed above
3. Optionally trigger a manual workflow run to test:
   - Go to Actions → Pipeline → Run workflow
4. Check the backup succeeded in R2

#### Notes
- The workflow uses standard PostgreSQL connection format (`-U postgres`) instead of Supabase Cloud format (`-U postgres.project_id`).
- Make sure `<your-db-hostname>` resolves to your VPS or use the direct IP/hostname.
- Port 5432 must be accessible from GitHub Actions runners.

## Configuration

### Config File Locations

Searched in order:
1. `./supamigrate.toml`
2. `~/.config/supamigrate/config.toml`
3. `~/.supamigrate.toml`

Use `--config <path>` or `SUPAMIGRATE_CONFIG` to select an explicit file. All
commands, including `config add`, `config list`, and `config show`, honor it.
Config files are written with owner-only permissions (`0600`) on Unix.

### Environment Variables

```bash
export SUPAMIGRATE_CONFIG=/path/to/config.toml
export SUPAMIGRATE_SOURCE=production
export SUPAMIGRATE_TARGET=staging
export SUPAMIGRATE_PROJECT=production
export SUPAMIGRATE_DB_PASSWORD=...   # optional, for config add
export RUST_LOG=debug               # or use --verbose
```

## Development

```bash
git clone https://github.com/Foodshareclub/supamigrate
cd supamigrate
cargo build
cargo test --all-features
```

### Creating a Release

```bash
# Update version in Cargo.toml, then:
git add -A
git commit -m "chore: release v0.1.0"
git tag v0.1.0
git push origin main --tags
```

The pipeline is configured to build binaries for 6 platforms and generate an SBOM. No tagged release or crates.io package has been published yet; publishing additionally requires the `CARGO_REGISTRY_TOKEN` secret and the `crates-io` environment.

## Security

### Reporting Vulnerabilities

See [SECURITY.md](SECURITY.md). Use GitHub's private vulnerability reporting:
**Security → Advisories → New draft**. Do not open a public issue for a
security report.

### Supply Chain Security

- SBOM included in releases
- Build provenance attestations (SLSA Level 3)
- cargo-audit vulnerability scanning
- Secret scanning (TruffleHog, Gitleaks)

### Best Practices

1. **Never commit** `supamigrate.toml` — it contains credentials
2. **Verify downloads** using SHA256SUMS.txt
3. **Use GitHub Secrets** in CI/CD pipelines in full scale. No manual VPS `.env` modifications or local `.toml` executions against production environments are allowed. The pipeline is the single source of truth.
4. **Avoid credentials in argv** — omit `config add --db-password` to be prompted, and use `SUPAMIGRATE_DB_PASSWORD` in automation
5. **Rotate credentials** regularly

## Contributing

We welcome contributions! See [CONTRIBUTING.md](docs/CONTRIBUTING.md) for development setup and guidelines. By participating, you agree to follow the [Code of Conduct](CODE_OF_CONDUCT.md).

## License

Apache-2.0 — see [LICENSE](LICENSE).

## Community

Built for the [Supabase](https://supabase.com) community.

- [Report bugs](https://github.com/Foodshareclub/supamigrate/issues)
- [Request features](https://github.com/Foodshareclub/supamigrate/issues)
- [Discussions](https://github.com/Foodshareclub/supamigrate/discussions)
- [Security policy](SECURITY.md)
- [Code of Conduct](CODE_OF_CONDUCT.md)

Inspired by [Supa-Migrate](https://github.com/mansueli/Supa-Migrate) by [@mansueli](https://github.com/mansueli).
