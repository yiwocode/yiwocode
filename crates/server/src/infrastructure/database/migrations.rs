//! Versioned startup changes under the exclusive data-directory lock.

use super::{DatabaseError, DatabaseResult};
use sha2::{Digest, Sha256};
use sqlx::{AssertSqlSafe, Connection, Executor, SqliteConnection};

#[derive(Clone, Copy)]
pub(super) struct Migration {
    pub(super) version: i32,
    pub(super) sql: &'static str,
}

impl Migration {
    pub(super) fn checksum(&self) -> [u8; 32] {
        Sha256::digest(self.sql.as_bytes()).into()
    }
}

const CREATE_HISTORY: &str = "CREATE TABLE schema_migrations (
    version INTEGER PRIMARY KEY CHECK (version > 0),
    checksum BLOB NOT NULL CHECK (length(checksum) = 32)
) STRICT";

pub(super) fn ordered(plan: &[Migration]) -> DatabaseResult<Vec<Migration>> {
    let mut steps = plan.to_vec();
    steps.sort_unstable_by_key(|step| step.version);
    let mut previous = 0;
    for step in &steps {
        if step.version <= previous || step.sql.trim().is_empty() {
            return Err(DatabaseError::Plan);
        }
        previous = step.version;
    }
    Ok(steps)
}

// Only an exact prefix of the compiled plan may be extended. Never create or
// repair the history table during this check, even for a version-zero database.
pub(super) async fn applied(
    db: &mut SqliteConnection,
    steps: &[Migration],
) -> DatabaseResult<usize> {
    let header: i64 = sqlx::query_scalar("PRAGMA user_version")
        .fetch_one(&mut *db)
        .await?;
    // Check storage before decoding. A corrupt NULL can otherwise decode as zero.
    let version: i64 = sqlx::query_scalar(
        "SELECT schema_version FROM server_meta WHERE typeof(schema_version) = 'integer'",
    )
    .fetch_optional(&mut *db)
    .await?
    .ok_or(DatabaseError::InvalidIdentity)?;
    let latest = steps.last().map_or(0, |step| i64::from(step.version));
    if version.max(header) > latest {
        return Err(DatabaseError::UnsupportedVersion.at_version(version.max(header)));
    }
    if version < 0 || version != header {
        return Err(DatabaseError::InvalidIdentity);
    }
    // A trigger on metadata could silently rewrite other data during bookkeeping.
    let trigger: bool = sqlx::query_scalar(
        "SELECT EXISTS (SELECT 1 FROM sqlite_schema WHERE type = 'trigger'
                        AND tbl_name COLLATE NOCASE IN ('server_meta', 'schema_migrations'))",
    )
    .fetch_one(&mut *db)
    .await?;
    if trigger {
        return Err(DatabaseError::InvalidIdentity);
    }
    let table: Option<String> = sqlx::query_scalar(
        "SELECT sql FROM sqlite_schema WHERE name = 'schema_migrations' COLLATE NOCASE",
    )
    .fetch_optional(&mut *db)
    .await?;
    if version == 0 && table.is_none() {
        return Ok(0);
    }
    if version == 0 || table.as_deref() != Some(CREATE_HISTORY) {
        return Err(DatabaseError::InvalidIdentity);
    }
    let last = steps
        .binary_search_by_key(&version, |step| i64::from(step.version))
        .map_err(|_| DatabaseError::InvalidIdentity.at_version(version))?;
    let history: Vec<(i64, Vec<u8>)> =
        sqlx::query_as("SELECT version, checksum FROM schema_migrations ORDER BY version LIMIT ?")
            .bind(last as i64 + 2)
            .fetch_all(db)
            .await?;
    if history.len() != last + 1 {
        return Err(DatabaseError::InvalidIdentity);
    }
    for ((number, checksum), step) in history.iter().zip(steps) {
        if *number != i64::from(step.version) || *checksum != step.checksum() {
            return Err(DatabaseError::History.at_version(*number));
        }
    }
    Ok(last + 1)
}

// Only reviewed, embedded SQL runs here. Scripts must leave transaction control
// and both version markers to this runner.
pub(super) async fn apply(
    db: &mut SqliteConnection,
    steps: &[Migration],
    index: usize,
) -> DatabaseResult<()> {
    let step = steps[index];
    let mut tx = db.begin_with("BEGIN IMMEDIATE").await?;
    if index == 0 {
        tx.execute(CREATE_HISTORY).await?;
    }
    tx.execute(step.sql).await?;
    // A migration must not leave constraint checking disabled for verification
    // or for subsequent writes on the same connection.
    tx.execute("PRAGMA ignore_check_constraints = OFF").await?;
    sqlx::query("INSERT INTO schema_migrations (version, checksum) VALUES (?, ?)")
        .bind(step.version)
        .bind(step.checksum().as_slice())
        .execute(&mut *tx)
        .await?;
    sqlx::query("UPDATE server_meta SET schema_version = ? WHERE singleton = 1")
        .bind(step.version)
        .execute(&mut *tx)
        .await?;
    // SQLite PRAGMAs do not accept bind parameters. Only format a compiled i32.
    tx.execute(AssertSqlSafe(format!(
        "PRAGMA user_version = {}",
        step.version
    )))
    .await?;
    if super::verify_metadata(&mut tx, steps).await? != index + 1 {
        return Err(DatabaseError::InvalidIdentity);
    }
    super::check_integrity(&mut tx).await?;
    tx.commit().await.map_err(DatabaseError::from)
}
