mod dump;
mod restore;
mod transform;
pub mod vault;

use crate::config::DatabaseTarget;
use crate::error::{Result, SupamigrateError};
use std::io::Write;
use std::process::{Command, Stdio};

pub use dump::PgDump;
pub use restore::PgRestore;
pub use transform::SqlTransformer;
pub use vault::{VaultBackup, VaultClient};

/// Build a psql command configured for the target without exposing credentials in argv.
pub(crate) fn psql_command(target: &DatabaseTarget) -> Command {
    let mut cmd = Command::new("psql");
    target.configure(&mut cmd);
    cmd.arg("-X")
        .arg("-q")
        .arg("-t")
        .arg("-A")
        .arg("-v")
        .arg("ON_ERROR_STOP=1");
    cmd
}

/// Execute SQL through psql's stdin so secrets never appear in argv or logs.
pub(crate) fn psql_query(target: &DatabaseTarget, sql: &str) -> Result<String> {
    let mut cmd = psql_command(target);
    cmd.stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());

    let mut child = cmd.spawn().map_err(|e| {
        if e.kind() == std::io::ErrorKind::NotFound {
            SupamigrateError::PsqlNotFound
        } else {
            SupamigrateError::PsqlFailed(format!("Failed to start psql: {e}"))
        }
    })?;
    let mut stdin = child
        .stdin
        .take()
        .ok_or_else(|| SupamigrateError::PsqlFailed("psql stdin was not piped".to_string()))?;

    let (output, write_outcome) = std::thread::scope(|scope| {
        let writer = scope.spawn(move || stdin.write_all(sql.as_bytes()));
        let output = child.wait_with_output();
        let write_outcome = writer
            .join()
            .unwrap_or_else(|_| Err(std::io::Error::other("psql stdin writer panicked")));
        (output, write_outcome)
    });

    let output = output
        .map_err(|e| SupamigrateError::PsqlFailed(format!("Failed to wait for psql: {e}")))?;
    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr).trim().to_string();
        let detail = if stderr.is_empty() {
            format!("psql exited with {}", output.status)
        } else {
            stderr
        };
        return Err(SupamigrateError::PsqlFailed(detail));
    }
    write_outcome
        .map_err(|e| SupamigrateError::PsqlFailed(format!("Failed to send SQL to psql: {e}")))?;

    Ok(String::from_utf8_lossy(&output.stdout).to_string())
}
