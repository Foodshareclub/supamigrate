# Contributing to Supamigrate

Thanks for your interest in contributing! Here's how to get started.

## Development Setup

1. **Install Rust** (1.88+)
   ```bash
   curl --proto '=https' --tlsv1.2 -sSf https://sh.rustup.rs | sh
   ```

2. **Clone the repo**
   ```bash
   git clone https://github.com/Foodshareclub/supamigrate
   cd supamigrate
   ```

3. **Build**
   ```bash
   cargo build
   ```

4. **Run tests**
   ```bash
   cargo test
   ```

## Code Style

- Run `cargo fmt --all -- --check` before committing
- Run the CI clippy command and fix warnings:
  `cargo clippy --all-targets --all-features -- -D warnings -D clippy::all -D clippy::pedantic -A clippy::module_name_repetitions`
- Add tests for new functionality
- Update documentation for user-facing changes

## Pull Request Process

1. Fork the repo and create a feature branch
2. Make your changes with clear commit messages
3. Ensure CI passes (fmt, clippy, tests)
4. Open a PR with a description of changes

## Commit Messages

Use conventional commits:

```
feat: add bucket filtering to storage sync
fix: handle empty buckets gracefully
docs: update installation instructions
test: add integration tests for backup
```

## Testing

### Unit tests
```bash
cargo test --all-features
```

Unit tests cover config defaults and path handling, CLI argument validation,
SQL transformation, command construction (password isolation and
`ON_ERROR_STOP`), tar/path safety, and local recursive restore helpers. Tests
that need live Supabase projects are not included; validate end-to-end changes
against disposable projects before releasing.

## Releasing

Releases are automated via GitHub Actions when a tag is pushed:

```bash
git tag v0.2.0
git push origin v0.2.0
```

## Questions?

Open an issue or start a discussion!
