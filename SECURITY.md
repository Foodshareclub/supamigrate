# Security Policy

## Supported Versions

Security fixes are made on the latest released version.

| Version | Supported |
| ------- | --------- |
| 0.1.x   | Yes       |

## Reporting a Vulnerability

Please report vulnerabilities privately through GitHub Security Advisories:

https://github.com/Foodshareclub/supamigrate/security/advisories/new

Do not open a public issue for a security report.

Include:

- The output of `supamigrate --version` and your operating system.
- The command and flags you used. Redact credentials and project references.
- A short description of the impact and, when safe, a minimal reproduction.

Never send database dumps, vault exports, `.env` files, access tokens, service
keys, or database passwords in a report. A maintainer can ask for a sanitized
reproduction if needed.

We review reports on a best-effort basis. We will coordinate disclosure with
you after a fix or mitigation is available.

## Scope

This policy covers the supamigrate CLI code, release artifacts, and CI
workflows in this repository. Vulnerabilities in Supabase itself should be
reported to Supabase through its own security process.
