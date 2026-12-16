---
name: migration-workflow
description: Common migration workflows using supamigrate. Use for project-to-project migration, backup/restore, and storage sync operations. Step-by-step guides for each workflow.
disable-model-invocation: true
---

<objective>
Execute common Supabase migration workflows safely using supamigrate CLI commands.
</objective>

<essential_principles>
## Prerequisites

```bash
# Verify dependencies
supamigrate doctor

# Initialize config (or use --config <path> / SUPAMIGRATE_CONFIG)
supamigrate config init

# Add projects (password is prompted securely without echo;
# alternatively set SUPAMIGRATE_DB_PASSWORD)
supamigrate config add --alias production --project-ref <production-ref> \
  --service-key "<service-role-key>" --access-token "<personal-access-token>"
supamigrate config add --alias staging --project-ref <staging-ref> \
  --service-key "<service-role-key>" --access-token "<personal-access-token>"

# Optional custom API URL for self-hosted Supabase
# --api-url "https://api.foodshare.club"
```

`service_key` is required for storage operations. `access_token` is required
for edge functions and edge function secrets. Database passwords never appear
in command arguments when prompted.

## Workflow 1: Project-to-Project Migration

Migrate database schema/data (and optionally storage/edge functions):

```bash
# Database migration (schema + data)
supamigrate migrate --from production --to staging

# Include storage buckets and edge functions
supamigrate migrate --from production --to staging --include-storage --include-functions

# Schema only or data only
supamigrate migrate --from production --to staging --schema-only
supamigrate migrate --from production --to staging --data-only

# Exclude extra tables/schemas (extra schemas are added to configured defaults)
supamigrate migrate --from production --to staging \
  --exclude-tables "food_listings,profiles" --exclude-schemas "audit"

# Dry run (preview plan without changes)
supamigrate migrate --from production --to staging --dry-run

# Skip confirmation prompt
supamigrate migrate --from production --to staging --yes
```

Supabase-managed schemas (`auth`, `storage`, `extensions`, `realtime`,
`graphql`, etc.) are excluded by default. Do not copy the `auth` schema into an
existing Supabase project; manage auth users with Supabase auth tooling.

## Workflow 2: Backup

Create local backups of a Supabase project:

```bash
# Default backup: database + edge functions (requires access_token)
supamigrate backup --project production --output ./backups/

# Validate the plan without writing files
supamigrate backup --project production --output ./backups/ --dry-run

# Full backup (database + storage + edge functions + vault secrets)
supamigrate backup --project production --output ./backups/ \
  --include-storage --include-vault

# Database-only backup (skip edge functions)
supamigrate backup --project production --output ./backups/ --no-functions

# Schema-only backup, or disable compression explicitly
supamigrate backup --project production --output ./backups/ --schema-only
supamigrate backup --project production --output ./backups/ --no-compress
```

Compression defaults to `[defaults] compress_backups`; use `--compress` or
`--no-compress` to override. Vault secrets require `--include-vault`, the Vault
extension must be enabled, and they are written with owner-only permissions
(`0600`) on Unix. Failure to read a requested vault or storage component fails
the backup. Components are written into a private temporary directory; the
directory is renamed to its final name only after all requested components and
metadata succeed. When the command returns an error, the temporary directory is
removed; a killed process can leave a hidden temporary directory behind.
`backup --dry-run` validates local configuration and credentials without
connecting to the database.

## Workflow 3: Restore

Restore from a local backup directory:

```bash
# Validate the backup and plan without changing the target
supamigrate restore --from ./backups/production_20260210_120000/ --to staging --dry-run

# Restore database only
supamigrate restore --from ./backups/production_20260210_120000/ --to staging

# Restore selected components
supamigrate restore --from ./backups/production_20260210_120000/ --to staging \
  --include-storage --include-functions --include-secrets \
  --secrets-file ./secrets.env --include-vault

# Skip confirmation prompt
supamigrate restore --from ./backups/production_20260210_120000/ --to staging --yes
```

Restore prompts for secret values if `--include-secrets` is used without
`--secrets-file`. Storage buckets keep their recorded visibility and object
content types; nested object paths are restored recursively. Backup, migrate,
and restore validate required credentials and local backup files before they
prompt or change target data. Restore validates storage bucket names, object
paths, and file readability before the database restore starts. Use `--dry-run`
on restore to validate the backup without connecting to the target database.

## Workflow 4: Storage Sync

```bash
# List buckets
supamigrate storage list --project production

# Sync all buckets or one bucket between projects
supamigrate storage sync --from production --to staging
supamigrate storage sync --from production --to staging --bucket food-images
supamigrate storage sync --from production --to staging --bucket food-images --parallel 8

# Download storage locally
supamigrate storage download --project production --output ./storage-backup/
supamigrate storage download --project production --bucket food-images --output ./storage-backup/

# Upload a local directory recursively to a bucket
supamigrate storage upload --from ./storage-backup/food-images --to staging --bucket food-images
```

Downloads write `.supamigrate-storage-metadata.json` next to the bucket
directories so backup/restore can preserve visibility and content types.
Upload skips that metadata file. Storage sync rejects source and target that
resolve to the same project reference.

## Workflow 5: Vault Secrets

```bash
# List vault secrets (names and descriptions only)
supamigrate vault list --project production

# Export vault secrets (with decrypted values)
supamigrate vault export --project production --output ./secrets.json

# Import vault secrets
supamigrate vault import --project staging --file ./secrets.json

# Copy between projects interactively
supamigrate vault copy --from production --to staging
```

## Workflow 6: Edge Function Secrets

```bash
# List secret names
supamigrate secrets list --project production

# Export names as an env template
supamigrate secrets export --project production --output ./secrets.env.template

# Import values from a filled env file (prompts for confirmation)
supamigrate secrets import --project staging --file ./secrets.env.template

# Copy names and enter values securely (no echo)
supamigrate secrets copy --from production --to staging
```

## Safety Rules

1. **Always dry-run first** (`migrate`, `backup`, and `restore` support `--dry-run`)
2. **Backup before restore** - Always create a backup before restoring to a project
3. **Check target project** - Verify you're targeting the correct project (staging, not production!)
4. **Vault secrets are sensitive** - Exported vault files contain decrypted secrets
5. **Storage sync is additive** - Does not delete files on target that don't exist on source
6. **Copy and sync targets are distinct** - `storage sync`, `secrets copy`, and `vault copy` reject the same project reference
</essential_principles>

<success_criteria>
Migration workflow is correct when:
- [ ] Config verified with `supamigrate doctor`
- [ ] Source and target projects correctly identified
- [ ] Dry run executed first for migrations
- [ ] Backup created before destructive operations
- [ ] Progress bars shown for long operations
- [ ] Success/failure clearly reported (failed storage objects and failed vault/restore steps fail the command)
</success_criteria>
