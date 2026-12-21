//! Local, single-process maintenance. The WAL snapshot contains every inline
//! object. No file enumeration, writer shutdown or live authority transfer.
use super::{
    DatabaseError as Error, DatabaseResult as Result, NAME, PLAN, check_identity_schema,
    check_integrity, close, data, finish, inspect, options, verify_metadata,
};
use crate::domain::attachments::Object;
use futures_util::TryStreamExt;
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use sqlx::{ConnectOptions, Connection, Executor, Row, SqliteConnection};
use std::{
    fs::{self, File, OpenOptions},
    io::{self, Read},
    path::Path,
    time::{Duration, Instant},
};

async fn connect(path: &Path, readonly: bool, until: Instant) -> Result<SqliteConnection> {
    let mut db = options(path).read_only(readonly).connect().await?;
    db.lock_handle()
        .await?
        .set_progress_handler(10000, move || Instant::now() < until);
    Ok(db)
}

async fn validate_schema(db: &mut SqliteConnection) -> Result<()> {
    if PLAN.len() != 36 || verify_metadata(db, PLAN).await? != PLAN.len() {
        return Err(Error::UnsupportedVersion);
    }
    let known = check_identity_schema(db).await?;
    // Include the two separately validated bootstrap tables. Never carry
    // unexpected tables, indexes, views or triggers into an archive.
    let count: i64 = sqlx::query_scalar("SELECT count(*) FROM sqlite_schema WHERE sql IS NOT NULL")
        .fetch_one(db)
        .await?;
    if count != known as i64 + 2 {
        return Err(Error::Snapshot);
    }
    Ok(())
}

async fn copy(db: &mut SqliteConnection, path: &Path) -> Result<()> {
    validate_schema(db).await?;
    sqlx::query("VACUUM main INTO ?")
        .bind(path.to_str().ok_or(Error::PathEncoding)?)
        .execute(db)
        .await?;
    Ok(())
}

async fn objects(db: &mut SqliteConnection, server: &str) -> Result<i64> {
    let mut rows =
        sqlx::query("SELECT server_id,name,media_type,sha256,content FROM attachments").fetch(db);
    let mut count = 0;
    while let Some(row) = rows.try_next().await? {
        let digest: Vec<u8> = row.try_get("sha256")?;
        let bytes: Vec<u8> = row.try_get("content")?;
        if row.try_get::<&str, _>("server_id")? != server
            || Object::checked(
                row.try_get("name")?,
                row.try_get("media_type")?,
                bytes.into(),
                digest.try_into().map_err(|_| Error::Snapshot)?,
            )
            .is_none()
        {
            return Err(Error::Snapshot);
        }
        count += 1;
    }
    Ok(count)
}

async fn seal(db: &mut SqliteConnection, id: &str) -> Result<Value> {
    validate_schema(db).await?;
    check_integrity(db).await?;
    let mode: String = sqlx::query_scalar("PRAGMA journal_mode=DELETE")
        .fetch_one(&mut *db)
        .await?;
    if mode != "delete" {
        return Err(Error::Sidecar);
    }
    let mut tx = db.begin().await?;
    let server: String = sqlx::query_scalar("SELECT server_id FROM server_meta")
        .fetch_one(&mut *tx)
        .await?;
    let objects = objects(&mut tx, &server).await?;
    let gap: bool = sqlx::query_scalar(
        "WITH stream AS (
        SELECT session_id,seq FROM events UNION ALL SELECT session_id,seq FROM queue_events)
        SELECT EXISTS(SELECT 1 FROM sessions s LEFT JOIN stream e USING(session_id)
            GROUP BY s.session_id HAVING count(e.seq)<>s.last_seq
             OR count(DISTINCT e.seq)<>s.last_seq OR max(e.seq)>s.last_seq)",
    )
    .fetch_one(&mut *tx)
    .await?;
    if gap {
        return Err(Error::Snapshot);
    }
    let events: i64 = sqlx::query_scalar("SELECT coalesce(sum(last_seq),0) FROM sessions")
        .fetch_one(&mut *tx)
        .await?;
    // Retain historical attribution and encrypted factors. Drop live proofs,
    // verifiers, recovery codes and leases. A backup is not a bootable root.
    tx.execute(
        "PRAGMA application_id=0x5949424B;
        DELETE FROM device_tokens;
        DELETE FROM recent_auth;
        DELETE FROM password_attempts;
        DELETE FROM mfa_challenges;
        DELETE FROM mfa_recovery;
        DELETE FROM git_previews;
        UPDATE users SET password_hash='$argon2id$disabled';
        UPDATE native_leases SET binding_id=NULL,holder=NULL;
        CREATE TABLE backup_manifest(
            id TEXT PRIMARY KEY, product TEXT NOT NULL, recorded_at INTEGER NOT NULL,
            events INTEGER NOT NULL, objects INTEGER NOT NULL
        ) STRICT",
    )
    .await?;
    sqlx::query("INSERT INTO backup_manifest VALUES (?,?,unixepoch(),?,?)")
        .bind(id)
        .bind(crate::VERSION)
        .bind(events)
        .bind(objects)
        .execute(&mut *tx)
        .await?;
    tx.commit().await?;
    db.execute("VACUUM").await?;
    check_integrity(db).await?;
    Ok(
        json!({"id":id,"schema":36,"version":crate::VERSION,"serverId":server,
              "events":events,"objects":objects}),
    )
}

fn digest(path: &Path) -> io::Result<String> {
    let mut file = File::open(path)?;
    let mut hash = Sha256::new();
    let mut buf = [0; 65536];
    loop {
        let n = file.read(&mut buf)?;
        if n == 0 {
            break;
        }
        hash.update(&buf[..n]);
    }
    Ok(data_encoding::HEXLOWER.encode(&hash.finalize()))
}

async fn snapshot(source: &Path, path: &Path, id: &str, until: Instant) -> Result<Value> {
    let mut src = connect(source, true, until).await?;
    let copied = copy(&mut src, path).await;
    finish(copied, close(src).await)?;
    let mut db = connect(path, false, until).await?;
    let result = seal(&mut db, id).await;
    let mut receipt = finish(result, close(db).await)?;
    OpenOptions::new()
        .write(true)
        .open(path)
        .and_then(|f| f.sync_all())
        .map_err(Error::Copy)?;
    receipt["sha256"] = Value::String(digest(path).map_err(Error::Copy)?);
    Ok(receipt)
}

pub(crate) async fn create(root: &Path) -> Result<Value> {
    let root = root.canonicalize().map_err(Error::Root)?;
    let source = root.join(NAME);
    inspect(&source)?.ok_or(Error::MissingSource)?;
    for suffix in ["-journal", "-wal", "-shm"] {
        let size = inspect(&root.join(format!("{NAME}{suffix}")))?;
        if suffix == "-journal" && size.is_some() {
            return Err(Error::Sidecar);
        }
    }
    let folder = root.join("backups");
    let mut dir = fs::DirBuilder::new();
    let mut file = OpenOptions::new();
    file.create_new(true).write(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::{DirBuilderExt, OpenOptionsExt};
        dir.mode(0o700);
        file.mode(0o600);
    }
    if let Err(e) = dir.create(&folder)
        && e.kind() != io::ErrorKind::AlreadyExists
    {
        return Err(Error::Create(e));
    }
    data::verify_owner(&folder).map_err(Error::BackupDirectory)?;
    let mut random = [0; 16];
    getrandom::fill(&mut random).map_err(|e| Error::Copy(io::Error::other(e)))?;
    let id = data_encoding::HEXLOWER.encode(&random);
    let stage = folder.join(format!("{id}.partial"));
    let target = folder.join(format!("{id}.sqlite3"));
    if target.try_exists().map_err(Error::Inspect)? {
        return Err(Error::Snapshot);
    }
    file.open(&stage).map_err(Error::Create)?;
    let until = Instant::now() + Duration::from_secs(900);
    let result = snapshot(&source, &stage, &id, until).await;
    let receipt = match result {
        Ok(value) => value,
        Err(e) => return finish(Err(e), fs::remove_file(&stage).map_err(Error::Copy)),
    };
    fs::rename(stage, target).map_err(Error::Copy)?;
    #[cfg(unix)]
    for path in [&folder, &root] {
        File::open(path)
            .and_then(|f| f.sync_all())
            .map_err(Error::Copy)?;
    }
    Ok(receipt)
}
