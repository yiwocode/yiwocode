//! Keep the logical event stream unchanged. Only a verified duplicate can
//! become a reference. Never replay a previously confirmed deletion plan.
use super::{
    DatabaseError as Error, DatabasePath, DatabaseResult as Result, backup, check_integrity, close,
    finish,
};
use futures_util::TryStreamExt;
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use sqlx::{Connection, Row, SqliteConnection};
use std::time::{Duration, Instant};

pub(crate) async fn run(path: DatabasePath, days: u16, confirm: Option<&str>) -> Result<Value> {
    // Check the exact installed schema. Preview must not initialize or upgrade.
    let mut db = backup::connect(
        &path.file,
        confirm.is_none(),
        Instant::now() + Duration::from_secs(900),
    )
    .await?;
    let result = async {
        backup::validate_schema(&mut db, false).await?;
        check_integrity(&mut db).await?;
        verify(&mut db).await?;
        batch(&mut db, days, confirm).await
    }
    .await;
    finish(result, close(db).await)
}

pub(super) async fn verify(db: &mut SqliteConnection) -> Result<()> {
    let inconsistent:bool=sqlx::query_scalar("SELECT EXISTS(
        SELECT 1 FROM attachments a JOIN attachment_tombstones d ON a.attachment_id=d.attachment_id
        OR (a.session_id=d.session_id AND a.server_id=d.server_id AND a.user_id=d.user_id AND a.upload_key=d.upload_key))
        OR EXISTS(SELECT 1 FROM events e WHERE e.kind='message.delta' AND e.payload='{}'
            AND NOT EXISTS(SELECT 1 FROM compact_items c WHERE c.session_id=e.session_id AND c.seq=e.seq))")
        .fetch_one(&mut *db).await?;
    if inconsistent {
        return Err(Error::Integrity);
    }
    let mut rows = sqlx::query(
        "SELECT c.digest,i.body,i.complete,e.payload,e.kind,
            e.item_id IS i.item_id AND e.turn_id=i.turn_id AND e.command_id=i.command_id
            AND e.seq=i.position+1 AS matched FROM compact_items c
        JOIN items i USING(session_id,item_id)
        JOIN events e ON e.session_id=c.session_id AND e.seq=c.seq",
    )
    .fetch(&mut *db);
    while let Some(row) = rows.try_next().await? {
        let body: &str = row.try_get("body")?;
        if !row.try_get::<bool, _>("matched")?
            || !row.try_get::<bool, _>("complete")?
            || row.try_get::<&str, _>("kind")? != "message.delta"
            || row.try_get::<&str, _>("payload")? != "{}"
            || row.try_get::<&[u8], _>("digest")? != Sha256::digest(body.as_bytes()).as_slice()
        {
            return Err(Error::Integrity);
        }
    }
    Ok(())
}

const BATCH: i64 = 32;
struct Delta {
    session: String,
    seq: i64,
    item: String,
    digest: [u8; 32],
}
struct Object {
    id: String,
}

pub(super) async fn batch(
    db: &mut SqliteConnection,
    days: u16,
    confirm: Option<&str>,
) -> Result<Value> {
    let mut tx = db
        .begin_with(if confirm.is_some() {
            "BEGIN IMMEDIATE"
        } else {
            "BEGIN"
        })
        .await?;
    let (server, cutoff): (String, i64) =
        sqlx::query_as("SELECT server_id,(unixepoch()/86400-?)*86400 FROM server_meta")
            .bind(days)
            .fetch_one(&mut *tx)
            .await?;
    let mut hash = Sha256::new()
        .chain_update(b"retention-v1")
        .chain_update(server.as_bytes())
        .chain_update(days.to_be_bytes())
        .chain_update(cutoff.to_be_bytes());
    let mut bytes = 0i64;
    let mut deltas = Vec::new();
    let mut objects = Vec::new();
    let mut more = false;
    let mut rows = sqlx::query(
        "SELECT * FROM compact_candidates WHERE recorded_at<? ORDER BY session_id,seq LIMIT ?",
    )
    .bind(cutoff)
    .bind(BATCH + 1)
    .fetch(&mut *tx);
    while let Some(row) = rows.try_next().await? {
        if deltas.len() == BATCH as usize {
            more = true;
            break;
        }
        let body: &str = row.try_get("body")?;
        let delta = Delta {
            session: row.try_get("session_id")?,
            seq: row.try_get("seq")?,
            item: row.try_get("item_id")?,
            digest: Sha256::digest(body.as_bytes()).into(),
        };
        bytes += row.try_get::<i64, _>("bytes")?;
        hash.update(b"event");
        hash.update(delta.session.as_bytes());
        hash.update(delta.seq.to_be_bytes());
        hash.update(row.try_get::<&str, _>("command_id")?.as_bytes());
        hash.update(Sha256::digest(delta.item.as_bytes()));
        hash.update(delta.digest);
        deltas.push(delta);
    }
    drop(rows);
    let remaining = BATCH - deltas.len() as i64;
    // Typed links protect all consumers. In addition, keep legacy literal
    // object IDs in durable commands and messages, and held transfer sources.
    let mut rows=sqlx::query("SELECT a.* FROM attachments a WHERE a.recorded_at<?
        AND NOT EXISTS(SELECT 1 FROM attachment_links l WHERE l.attachment_id=a.attachment_id)
        AND NOT EXISTS(SELECT 1 FROM handoff_holds h WHERE h.session_id=a.session_id)
        AND NOT EXISTS(SELECT 1 FROM commands c WHERE c.session_id=a.session_id
            AND instr(CAST(c.canonical AS TEXT),a.attachment_id)>0)
        AND NOT EXISTS(SELECT 1 FROM items i WHERE i.session_id=a.session_id AND instr(i.body,a.attachment_id)>0)
        AND NOT EXISTS(SELECT 1 FROM history_items i WHERE i.session_id=a.session_id AND instr(i.body,a.attachment_id)>0)
        AND NOT EXISTS(SELECT 1 FROM events e WHERE e.session_id=a.session_id AND instr(e.payload,a.attachment_id)>0)
        ORDER BY a.attachment_id LIMIT ?").bind(cutoff).bind(remaining+1).fetch(&mut *tx);
    while let Some(row) = rows.try_next().await? {
        if objects.len() == remaining as usize {
            more = true;
            break;
        }
        let content: &[u8] = row.try_get("content")?;
        let digest = Sha256::digest(content);
        if row.try_get::<&str, _>("server_id")? != server
            || row.try_get::<&[u8], _>("sha256")? != digest.as_slice()
        {
            return Err(Error::Integrity);
        }
        hash.update(b"attachment");
        for name in [
            "attachment_id",
            "session_id",
            "user_id",
            "name",
            "media_type",
        ] {
            hash.update(Sha256::digest(row.try_get::<&str, _>(name)?.as_bytes()));
        }
        hash.update(row.try_get::<&[u8], _>("device_id")?);
        hash.update(row.try_get::<&[u8], _>("upload_key")?);
        hash.update(row.try_get::<i64, _>("recorded_at")?.to_be_bytes());
        hash.update(digest);
        bytes += row.try_get::<i64, _>("size")?;
        objects.push(Object {
            id: row.try_get("attachment_id")?,
        });
    }
    drop(rows);
    hash.update([u8::from(more)]);
    let digest = data_encoding::HEXLOWER.encode(&hash.finalize());
    if let Some(expected) = confirm {
        if digest != expected || (deltas.is_empty() && objects.is_empty()) {
            return Err(Error::Retention);
        }
        for d in &deltas {
            sqlx::query("INSERT INTO compact_items VALUES(?,?,?,?)")
                .bind(&d.session)
                .bind(d.seq)
                .bind(&d.item)
                .bind(d.digest.as_slice())
                .execute(&mut *tx)
                .await?;
            if sqlx::query("UPDATE events SET payload='{}' WHERE session_id=? AND seq=?")
                .bind(&d.session)
                .bind(d.seq)
                .execute(&mut *tx)
                .await?
                .rows_affected()
                != 1
            {
                return Err(Error::Retention);
            }
        }
        for object in &objects {
            if sqlx::query("DELETE FROM attachments WHERE attachment_id=?")
                .bind(&object.id)
                .execute(&mut *tx)
                .await?
                .rows_affected()
                != 1
            {
                return Err(Error::Retention);
            }
        }
        sqlx::query("INSERT INTO retention_batches VALUES(?,?,?,?,?,?,unixepoch())")
            .bind(&digest)
            .bind(cutoff)
            .bind(days)
            .bind(deltas.len() as i64)
            .bind(objects.len() as i64)
            .bind(bytes)
            .execute(&mut *tx)
            .await?;
        tx.commit().await?;
    } else {
        tx.rollback().await?;
    }
    Ok(
        json!({"confirmed":confirm.is_some(),"days":days,"cutoff":cutoff,"deltas":deltas.len(),
        "objects":objects.len(),"bytes":bytes,"more":more,"sha256":digest}),
    )
}
