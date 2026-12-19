//! Bootstrap one SQLite identity under the service's exclusive directory lock.

#[cfg(test)]
mod migration_tests;
mod migrations;
mod recovery;

use crate::{Failure, Result, data};
use sqlx::sqlite::{SqliteConnectOptions, SqliteSynchronous};
use sqlx::{ConnectOptions, Connection, Executor, SqliteConnection};
use std::fs::{self, OpenOptions};
use std::io;
use std::path::{Path, PathBuf};
use std::time::Duration;

const NAME: &str = "yiwocode.sqlite3";
const INVALID: &str = "database: invalid identity or unsupported format";
const CREATE_META: &str = "CREATE TABLE server_meta (
    singleton INTEGER PRIMARY KEY CHECK (singleton = 1),
    server_id TEXT NOT NULL CHECK (length(server_id) = 32 AND server_id NOT GLOB '*[^0-9a-f]*'),
    schema_version INTEGER NOT NULL CHECK (schema_version >= 0)
) STRICT";

impl From<sqlx::Error> for Failure {
    fn from(error: sqlx::Error) -> Self {
        Failure::io("database: SQLite operation failed")(io::Error::other(error))
    }
}

fn inspect(path: &Path) -> Result<Option<u64>> {
    let meta = match fs::symlink_metadata(path) {
        Ok(meta) => meta,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(None),
        Err(error) => return Err(Failure::io("database: cannot inspect file")(error)),
    };
    if !meta.is_file() || data::redirected(&meta) || meta.permissions().readonly() {
        return Err("database: expected a writable regular file".into());
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        if meta.uid() != rustix::process::geteuid().as_raw()
            || meta.mode() & 0o077 != 0
            || meta.nlink() != 1
        {
            return Err("database: expected a private file owned by the service user".into());
        }
    }
    Ok(Some(meta.len()))
}

pub(crate) struct DatabasePath {
    file: PathBuf,
    fresh: bool,
}

pub(crate) fn prepare(root: &Path) -> Result<DatabasePath> {
    // Absolute paths cannot be interpreted as user-supplied SQLite file: URIs.
    let root = std::path::absolute(root).map_err(Failure::io("database: invalid root"))?;
    let file = root.join(NAME);
    if file.to_str().is_none() {
        return Err("database: expected a UTF-8 path".into());
    }
    let fresh = inspect(&file)?.is_none();
    // The bootstrap commits before switching to WAL. There are no runtime writes
    // yet. Never ignore uncheckpointed changes when probing an immutable main file.
    for suffix in ["-journal", "-wal", "-shm"] {
        if let Some(len) = inspect(&root.join(format!("{NAME}{suffix}")))?
            && (fresh || suffix == "-journal" || (suffix == "-wal" && len != 0))
        {
            return Err("database: unexpected journal or sidecar".into());
        }
    }
    if fresh {
        let mut options = OpenOptions::new();
        options.write(true).create_new(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            options.mode(0o600);
        }
        options
            .open(&file)
            .map_err(Failure::io("database: cannot create file"))?;
    }
    Ok(DatabasePath { file, fresh })
}

fn options(path: &Path) -> SqliteConnectOptions {
    SqliteConnectOptions::new()
        .filename(path)
        .foreign_keys(true)
        .pragma("trusted_schema", "OFF")
        .synchronous(SqliteSynchronous::Full)
        .busy_timeout(Duration::from_secs(1))
}

async fn initialize(db: &mut SqliteConnection) -> Result<()> {
    let mut tx = db.begin().await?;
    tx.execute("PRAGMA application_id = 0x5949574f").await?;
    tx.execute(CREATE_META).await?;
    tx.execute("INSERT INTO server_meta VALUES (1, lower(hex(randomblob(16))), 0)")
        .await?;
    verify_metadata(&mut tx, &[]).await?;
    check_integrity(&mut tx).await?;
    tx.commit().await.map_err(Failure::from)
}

async fn validate(db: &mut SqliteConnection) -> sqlx::Result<bool> {
    let id: i64 = sqlx::query_scalar("PRAGMA application_id")
        .fetch_one(&mut *db)
        .await?;
    if id != 0x5949_574f {
        return Ok(false);
    }
    // Check the bootstrap format before evaluating any columns of an unknown object.
    let table: bool = sqlx::query_scalar(
        "SELECT EXISTS (SELECT 1 FROM sqlite_schema
                        WHERE type='table' AND name='server_meta' AND sql = ?)",
    )
    .bind(CREATE_META)
    .fetch_one(&mut *db)
    .await?;
    if !table {
        return Ok(false);
    }
    let rows: Vec<bool> = sqlx::query_scalar(
        "SELECT singleton = 1 AND typeof(server_id) = 'text'
            AND length(CAST(server_id AS BLOB)) = 32 AND length(server_id) = 32
            AND server_id NOT GLOB '*[^0-9a-f]*' FROM server_meta LIMIT 2",
    )
    .fetch_all(db)
    .await?;
    Ok(rows == [true])
}

async fn verify_metadata(
    db: &mut SqliteConnection,
    steps: &[migrations::Migration],
) -> Result<usize> {
    if !validate(db).await? {
        return Err(INVALID.into());
    }
    migrations::applied(db, steps).await
}

// SQLite omits CHECK expressions when parsing a read-only database. Use the
// service connection before any migration SQL and before each commit.
async fn check_integrity(db: &mut SqliteConnection) -> Result<()> {
    // Limit the error count, not the coverage. A quick check skips index consistency.
    let status: String = sqlx::query_scalar("PRAGMA main.integrity_check(1)")
        .fetch_one(&mut *db)
        .await?;
    if status != "ok" {
        return Err("database: integrity check failed".into());
    }
    if sqlx::query("PRAGMA main.foreign_key_check")
        .fetch_optional(db)
        .await?
        .is_some()
    {
        return Err("database: foreign key check failed".into());
    }
    Ok(())
}

pub(crate) async fn open(path: DatabasePath) -> Result<SqliteConnection> {
    // Business features will supply reviewed migrations here.
    open_with(path, &[], recovery::LOCAL).await
}

async fn open_with(
    path: DatabasePath,
    plan: &[migrations::Migration],
    storage: recovery::Storage,
) -> Result<SqliteConnection> {
    let steps = migrations::ordered(plan)?;
    let options = options(&path.file);
    let applied = if path.fresh {
        0
    } else {
        // Even a normal read-only WAL connection may create or change sidecars.
        let mut probe = options
            .clone()
            .read_only(true)
            .immutable(true)
            .connect()
            .await?;
        let result = verify_metadata(&mut probe, &steps).await;
        close(probe).await?;
        result?
    };
    if !path.fresh
        && let Some(next) = steps.get(applied)
    {
        let version = applied.checked_sub(1).map_or(0, |i| steps[i].version);
        tokio::task::spawn_blocking(move || recovery::protect(&path.file, version, storage))
            .await
            .map_err(|_| "database: recovery worker failed")?
            .map_err(|error| error.at_version(i64::from(next.version)))?;
    }
    let mut db = options.connect().await?;
    let result = async {
        if path.fresh {
            initialize(&mut db).await?;
        } else {
            // Exercise write access without changing data. SQLite can fall back
            // to a read-only handle even when read-write access was requested.
            let mut tx = db.begin_with("BEGIN IMMEDIATE").await?;
            check_integrity(&mut tx).await?;
            tx.rollback().await?;
        }
        for (index, step) in steps.iter().enumerate().skip(applied) {
            migrations::apply(&mut db, &steps, index)
                .await
                .map_err(|error| error.at_version(i64::from(step.version)))?;
        }
        let mode: String = sqlx::query_scalar("PRAGMA journal_mode = WAL")
            .fetch_one(&mut db)
            .await?;
        if mode != "wal" {
            return Err("database: WAL unavailable".into());
        }
        Ok(())
    }
    .await;
    if let Err(error) = result {
        close(db).await?;
        return Err(error);
    }
    Ok(db)
}

pub(crate) async fn close(db: SqliteConnection) -> Result<()> {
    db.close().await.map_err(Failure::from)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test(flavor = "current_thread")]
    async fn aborted_bootstrap_leaves_neither_marker_nor_table() -> sqlx::Result<()> {
        let mut db = options(Path::new(":memory:")).connect().await?;
        db.lock_handle().await?.set_commit_hook(|| false);
        assert!(initialize(&mut db).await.is_err());
        let id: i64 = sqlx::query_scalar("PRAGMA application_id")
            .fetch_one(&mut db)
            .await?;
        let tables: i64 = sqlx::query_scalar("SELECT count(*) FROM sqlite_schema")
            .fetch_one(&mut db)
            .await?;
        assert_eq!((id, tables), (0, 0));
        db.close().await
    }

    #[tokio::test(flavor = "current_thread")]
    async fn every_connection_rejects_orphans() -> sqlx::Result<()> {
        for _ in 0..2 {
            let mut db = options(Path::new(":memory:")).connect().await?;
            db.execute("CREATE TABLE parent (id INTEGER PRIMARY KEY)")
                .await?;
            db.execute("CREATE TABLE child (id INTEGER REFERENCES parent(id))")
                .await?;
            let error = db
                .execute("INSERT INTO child VALUES (1)")
                .await
                .unwrap_err();
            assert!(
                error
                    .as_database_error()
                    .is_some_and(|e| e.is_foreign_key_violation())
            );
            db.execute("INSERT INTO parent VALUES (1)").await?;
            db.execute("INSERT INTO child VALUES (1)").await?;
            db.close().await?;
        }
        Ok(())
    }
}
