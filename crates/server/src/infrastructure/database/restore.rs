//! Offline reconstruction under a new private parent. The promoted database
//! remains closed to the daemon until separate authority reconciliation.
use super::{
    DatabaseError as Error, DatabaseResult as Result, NAME, backup, check_integrity, close, data,
    finish,
};
use crate::infrastructure::login::{Protection, mfa};
use serde_json::{Value, json};
use sqlx::{Connection, Executor, SqliteConnection};
use std::{
    fs::{self, File, OpenOptions},
    io,
    path::Path,
    time::{Duration, Instant},
};

#[derive(Clone, Copy)]
pub(crate) enum Mode {
    Recover,
    Clone,
}

async fn verify_factors(db: &mut SqliteConnection, key: Option<&Protection>) -> Result<()> {
    let mut after: Option<String> = None;
    loop {
        let next:Option<String> = sqlx::query_scalar(
            "SELECT user_id FROM mfa_factors WHERE ?1 IS NULL OR user_id>?1 ORDER BY user_id LIMIT 1")
            .bind(after.as_deref()).fetch_optional(&mut *db).await?;
        let Some(user) = next else {
            return Ok(());
        };
        if !mfa::factor_available(db, key, &user)
            .await
            .map_err(Error::Factor)?
        {
            return Err(Error::Snapshot);
        }
        after = Some(user);
    }
}

async fn isolate(
    db: &mut SqliteConnection,
    filename: &str,
    epoch: &str,
    mode: Mode,
    key: Option<&Protection>,
) -> Result<Value> {
    let mut tx = db.begin().await?;
    backup::validate_schema(&mut tx, true).await?;
    check_integrity(&mut tx).await?;
    let (source, objects, events) = backup::boundary(&mut tx).await?;
    let valid: bool = sqlx::query_scalar(
        "SELECT (SELECT count(*) FROM backup_manifest)=1 AND EXISTS(
         SELECT 1 FROM backup_manifest WHERE id||'.sqlite3'=? AND length(id)=32
          AND id NOT GLOB '*[^0-9a-f]*' AND product=? AND events=? AND objects=?)
         AND NOT EXISTS (SELECT 1 FROM device_tokens)
         AND NOT EXISTS (SELECT 1 FROM recent_auth)
         AND NOT EXISTS (SELECT 1 FROM mfa_challenges)
         AND NOT EXISTS (SELECT 1 FROM mfa_recovery)
         AND NOT EXISTS (SELECT 1 FROM password_attempts)
         AND NOT EXISTS (SELECT 1 FROM git_previews)
         AND NOT EXISTS (SELECT 1 FROM users WHERE password_hash<>'$argon2id$disabled')
         AND NOT EXISTS (SELECT 1 FROM native_leases WHERE holder IS NOT NULL)",
    )
    .bind(filename)
    .bind(crate::VERSION)
    .bind(events)
    .bind(objects)
    .fetch_one(&mut *tx)
    .await?;
    if !valid {
        return Err(Error::Snapshot);
    }
    verify_factors(&mut tx, key).await?;
    let (mode, server) = match mode {
        Mode::Recover => ("recover", source.clone()),
        Mode::Clone => ("clone", backup::identifier()?),
    };
    // Never rewrite historical attribution to a clone. Restore no authentication
    // or access from the source, even if a previous decision was affirmative.
    tx.execute(
        "PRAGMA application_id=0x59495253;
        UPDATE password_policy SET disabled=1;
        CREATE TABLE restore_state (
            epoch TEXT PRIMARY KEY, mode TEXT NOT NULL, source_id TEXT NOT NULL,
            recorded_at INTEGER NOT NULL
        ) STRICT",
    )
    .await?;
    sqlx::query("INSERT INTO restore_state VALUES (?,?,?,unixepoch())")
        .bind(epoch)
        .bind(mode)
        .bind(&source)
        .execute(&mut *tx)
        .await?;
    sqlx::query("UPDATE server_meta SET server_id=?")
        .bind(&server)
        .execute(&mut *tx)
        .await?;
    check_integrity(&mut tx).await?;
    tx.commit().await?;
    Ok(
        json!({"state":"isolated","serverId":server,"mode":mode,"epoch":epoch,
              "events":events,"objects":objects}),
    )
}

fn copy(source: &Path, target: &Path, expected: &str) -> Result<()> {
    let mut options = OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    let mut file = options.open(target).map_err(Error::Create)?;
    let parent = target.parent().ok_or(Error::Snapshot)?;
    let mut input = data::private_file(source, parent, None).map_err(Error::Copy)?;
    io::copy(&mut input, &mut file).map_err(Error::Copy)?;
    drop(file);
    // No SQLite parsing until an independent receipt authenticates these bytes.
    if backup::digest(target).map_err(Error::Copy)? != expected {
        return Err(Error::Snapshot);
    }
    Ok(())
}

pub(crate) async fn create(
    source: &Path,
    digest: &str,
    parent: &Path,
    mode: Mode,
    key: Option<&Protection>,
) -> Result<Value> {
    let filename = source
        .file_name()
        .and_then(|s| s.to_str())
        .ok_or(Error::PathEncoding)?;
    if !filename.ends_with(".sqlite3") {
        return Err(Error::Snapshot);
    }
    let parent = parent.canonicalize().map_err(Error::Root)?;
    let epoch = backup::identifier()?;
    let stage = parent.join(format!(".restore-{epoch}.partial"));
    let target = parent.join(format!("restore-{epoch}"));
    if target.try_exists().map_err(Error::Inspect)? {
        return Err(Error::Snapshot);
    }
    let mut dir = fs::DirBuilder::new();
    #[cfg(unix)]
    {
        use std::os::unix::fs::DirBuilderExt;
        dir.mode(0o700);
    }
    dir.create(&stage).map_err(Error::Create)?;
    let result = async {
        let path = stage.join(NAME);
        copy(source, &path, digest)?;
        let mut db =
            backup::connect(&path, false, Instant::now() + Duration::from_secs(900)).await?;
        let result = isolate(&mut db, filename, &epoch, mode, key).await;
        let receipt = finish(result, close(db).await)?;
        OpenOptions::new()
            .write(true)
            .open(&path)
            .and_then(|f| f.sync_all())
            .map_err(Error::Copy)?;
        #[cfg(unix)]
        File::open(&stage)
            .and_then(|f| f.sync_all())
            .map_err(Error::Copy)?;
        Ok(receipt)
    }
    .await;
    let receipt = match result {
        Ok(value) => value,
        Err(e) => return finish(Err(e), fs::remove_dir_all(&stage).map_err(Error::Copy)),
    };
    fs::rename(stage, target).map_err(Error::Copy)?;
    #[cfg(unix)]
    File::open(parent)
        .and_then(|f| f.sync_all())
        .map_err(Error::Copy)?;
    Ok(receipt)
}
