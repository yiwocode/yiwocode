//! Associate once, inside the project's authorization and audit transaction.
//! Imported public text never dispatches old controls.
pub(super) mod native;
use super::{history, step_up::one};
use crate::application::login::{
    Failure, PasswordSession,
    projects::{Error, Import, Output, ProjectResult},
    replay::Item,
};
use crate::domain::{
    authorization::SessionId,
    history::State,
    profiles::{Catalog, Fixture},
};
use serde::Deserialize;
use sha2::{Digest, Sha256};
use sqlx::{Row, SqliteConnection};

const QUESTION: &str = r#"{"id":"one","kind":"user","text":"Imported question"}"#;
const REPLY: &str = r#"{"id":"two","kind":"assistant","text":"Imported reply"}"#;
const RECORDS: &[&str] = &[
    QUESTION,
    QUESTION,
    r#"{"kind":"approval","request":"private-approval"}"#,
    r#"{"kind":"tool","command":"private-tool"}"#,
    REPLY,
    REPLY,
];

#[derive(Deserialize, PartialEq, Eq)]
struct Record<'a> {
    kind: &'a str,
    id: Option<&'a str>,
    text: Option<&'a str>,
}

struct Message<'a> {
    id: &'a str,
    role: &'a str,
    text: &'a str,
}

struct Transcript<'a> {
    digest: [u8; 32],
    messages: Vec<Message<'a>>,
}

// The fixture represents one native turn with stable message identifiers.
// The fingerprint includes suppressed controls and duplicate records.
fn parse(records: &[&'static str]) -> ProjectResult<Transcript<'static>> {
    let mut digest = Sha256::new();
    let mut messages: Vec<Message<'_>> = Vec::new();
    if records.len() > 64 {
        return Err(Error::Conflict);
    }
    for &line in records {
        if line.len() > 65536 {
            return Err(Error::Conflict);
        }
        digest.update((line.len() as u64).to_be_bytes());
        digest.update(line);
        let record: Record<'_> =
            serde_json::from_str(line).map_err(|e| Failure::Storage(Box::new(e)))?;
        match record.kind {
            "approval" | "tool" => continue,
            "user" | "assistant" => {}
            _ => return Err(Error::Conflict),
        }
        let id = record
            .id
            .filter(|s| !s.is_empty() && s.len() <= 128)
            .ok_or(Error::Conflict)?;
        let text = record
            .text
            .filter(|s| !s.is_empty())
            .ok_or(Error::Conflict)?;
        if let Some(previous) = messages.iter().find(|m| m.id == id) {
            if previous.role != record.kind || previous.text != text {
                return Err(Error::Conflict);
            }
            continue;
        }
        messages.push(Message {
            id,
            role: record.kind,
            text,
        });
    }
    if messages.is_empty() || messages.len() > 20 {
        return Err(Error::Conflict);
    }
    Ok(Transcript {
        digest: digest.finalize().into(),
        messages,
    })
}

fn session_id(value: &str) -> ProjectResult<SessionId> {
    SessionId::decode(value).ok_or_else(|| Failure::InvalidState.into())
}

pub(super) async fn associate(
    db: &mut SqliteConnection,
    actor: &PasswordSession,
    server: &str,
    now: i64,
    input: Import,
    catalog: &Catalog,
) -> ProjectResult<Output> {
    let selected = history::list(input.project, catalog)?
        .into_iter()
        .find(|m| m.id == input.selector)
        .ok_or(Error::Missing)?;
    // The host grants content access separately for this one synthetic ID.
    let native = "shared";
    let scope =
        history::content_source(input.project, &selected.id, native).ok_or(Error::Conflict)?;
    if selected.state != State::Available {
        return Err(Error::Conflict);
    }
    let records = match catalog.fixture {
        Some(Fixture::Histories) => RECORDS,
        Some(Fixture::TruncatedHistory) => &RECORDS[..3],
        _ => return Err(Error::Missing),
    };
    let transcript = parse(records)?;
    let count = transcript.messages.len() as i64;
    let project = input.project.encode();
    let workspace = input.workspace.encode();
    let namespace = format!("rpi-fixture-{project}-{scope}");
    if let Some(row) = sqlx::query(
        "SELECT h.session_id,h.source_digest,h.item_count,s.owner_id,s.workspace_id,b.namespace,b.native_id
         FROM history_imports h JOIN sessions s USING(session_id) JOIN bindings b USING(session_id)
         WHERE h.project_id=? AND h.selector=?",
    ).bind(&project).bind(&input.selector).fetch_optional(&mut *db).await? {
        if row.try_get::<&str,_>("owner_id")? != actor.user
            || row.try_get::<&str,_>("workspace_id")? != workspace {
            return Err(Error::Missing);
        }
        if row.try_get::<&[u8],_>("source_digest")? != transcript.digest
            || row.try_get::<i64,_>("item_count")? != count
            || row.try_get::<&str,_>("namespace")? != namespace
            || row.try_get::<&str,_>("native_id")? != native {
            return Err(Error::Conflict);
        }
        return Ok(Output::Imported(session_id(row.try_get("session_id")?)?, count));
    }

    // A NUL prefix cannot occur in the header used by POST /sessions.
    let create_key = Sha256::new()
        .chain_update(b"\0yiwo/import/1")
        .chain_update(&input.selector)
        .finalize();
    let session: String = sqlx::query_scalar(
        "INSERT INTO sessions(session_id,owner_id,workspace_id,title,profile_id,profile_revision,model,created_at,create_key)
         VALUES(lower(hex(randomblob(16))),?,?,'Imported history','rpi-history',1,'model-a',?,?) RETURNING session_id",
    ).bind(&actor.user).bind(workspace).bind(now).bind(create_key.as_slice()).fetch_one(&mut *db).await?;
    one(sqlx::query(
        "INSERT INTO bindings(binding_id,session_id,profile_id,profile_revision,model,namespace,native_id)
         VALUES(lower(hex(randomblob(16))),?,'rpi-history',1,'model-a',?,?)",
    ).bind(&session).bind(namespace).bind(native).execute(&mut *db).await?.rows_affected())?;
    record(db, actor, server, now, input, &session, transcript).await
}

async fn record(
    db: &mut SqliteConnection,
    actor: &PasswordSession,
    server: &str,
    now: i64,
    input: Import,
    session: &str,
    transcript: Transcript<'_>,
) -> ProjectResult<Output> {
    let count = transcript.messages.len() as i64;
    one(sqlx::query(
        "INSERT INTO history_imports(session_id,project_id,selector,source_digest,item_count,
         event_id,request_id,request_key,server_id,user_id,device_id,recorded_at,action,outcome)
         VALUES(?,?,?,?,?,randomblob(16),randomblob(16),?,?,?,?,?,'history.import','success')",
    )
    .bind(session)
    .bind(input.project.encode())
    .bind(input.selector)
    .bind(transcript.digest.as_slice())
    .bind(count)
    .bind(Sha256::digest(input.key).as_slice())
    .bind(server)
    .bind(&actor.user)
    .bind(actor.binding.device.as_slice())
    .bind(now)
    .execute(&mut *db)
    .await?
    .rows_affected())?;
    let mut turn = String::new();
    for (position, message) in transcript.messages.iter().enumerate() {
        if message.role == "user" {
            turn = sqlx::query_scalar("SELECT lower(hex(randomblob(16)))")
                .fetch_one(&mut *db)
                .await?;
        }
        one(sqlx::query(
            "INSERT INTO history_items(session_id,position,item_id,turn_id,native_key,role,body)
             VALUES(?,?,lower(hex(randomblob(16))),?,?,?,?)",
        )
        .bind(session)
        .bind(position as i64)
        .bind(&turn)
        .bind(Sha256::digest(message.id).as_slice())
        .bind(message.role)
        .bind(message.text)
        .execute(&mut *db)
        .await?
        .rows_affected())?;
    }
    Ok(Output::Imported(session_id(session)?, count))
}

/// This synchronous in-memory peer supports exactly one explicit history.
/// Verify its source again and restore its cursor under the native lease.
/// No process is started and no authority survives the operation.
pub(super) async fn resume(
    db: &mut SqliteConnection,
    actor: &PasswordSession,
    session: &crate::application::login::sessions::Session,
    fixture: Option<Fixture>,
) -> ProjectResult<i64> {
    use crate::domain::authorization::ProjectId;
    let row = sqlx::query(
        "SELECT h.project_id,h.selector,h.source_digest,h.item_count,b.namespace,b.native_id,
         b.profile_id,b.profile_revision,b.model FROM history_imports h JOIN bindings b USING(session_id)
         JOIN workspaces w ON w.project_id=h.project_id
         WHERE h.session_id=? AND h.user_id=? AND w.workspace_id=?",
    ).bind(session.id.encode()).bind(&actor.user).bind(session.workspace.encode())
      .fetch_one(&mut *db).await?;
    let project = ProjectId::decode(row.try_get("project_id")?).ok_or(Failure::InvalidState)?;
    let selector = row.try_get::<&str, _>("selector")?;
    let scope = history::content_source(project, selector, "shared").ok_or(Error::Conflict)?;
    if row.try_get::<&str, _>("namespace")? != format!("rpi-fixture-{}-{scope}", project.encode())
        || row.try_get::<&str, _>("native_id")? != "shared"
        || row.try_get::<&str, _>("profile_id")? != "rpi-history"
        || row.try_get::<i64, _>("profile_revision")? != 1
        || row.try_get::<&str, _>("model")? != "model-a"
    {
        return Err(Error::Conflict);
    }
    let selected = history::list(project, &Catalog { fixture })?
        .into_iter()
        .find(|m| m.id == selector)
        .ok_or(Error::Missing)?;
    if selected.state != State::Available || fixture != Some(Fixture::Histories) {
        return Err(Error::Conflict);
    }
    let lease = super::writers::reserve(db, session.id, actor.login_id.clone()).await?;
    let restored = parse(RECORDS)?;
    let position = restored.messages.len() as i64;
    if row.try_get::<&[u8], _>("source_digest")? != restored.digest
        || row.try_get::<i64, _>("item_count")? != position
    {
        return Err(Error::Conflict);
    }
    one(sqlx::query(
        "UPDATE native_leases SET position=?,holder=NULL,binding_id=NULL
         WHERE namespace=? AND native_id=? AND generation=? AND holder=? AND position<=?",
    )
    .bind(position)
    .bind(row.try_get::<&str, _>("namespace")?)
    .bind("shared")
    .bind(lease.generation)
    .bind(lease.holder.as_slice())
    .bind(position)
    .execute(db)
    .await?
    .rows_affected())?;
    Ok(lease.generation)
}

pub(super) async fn recent(db: &mut SqliteConnection, id: SessionId) -> ProjectResult<Vec<Item>> {
    let rows = sqlx::query(
        "SELECT i.turn_id,i.item_id,i.role,i.body,h.item_count FROM history_items i
         JOIN history_imports h USING(session_id) WHERE i.session_id=? ORDER BY i.position LIMIT 20",
    ).bind(id.encode()).fetch_all(db).await?;
    if rows.is_empty() {
        return Err(Failure::InvalidState.into());
    }
    rows.iter()
        .map(|row| {
            if row.try_get::<i64, _>("item_count")? != rows.len() as i64 {
                return Err(Failure::InvalidState.into());
            }
            Ok(Item {
                turn: row.try_get("turn_id")?,
                id: row.try_get("item_id")?,
                role: row.try_get("role")?,
                text: row.try_get("body")?,
                origin: None,
            })
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn import_rejects_changed_native_ids_and_missing_identity() {
        for records in [
            &[QUESTION, r#"{"id":"one","kind":"user","text":"changed"}"#][..],
            &[r#"{"kind":"user","text":"no identity"}"#],
            &[r#"{"kind":"approval"}"#],
            &[QUESTION, r#"{"kind":"unknown"}"#],
        ] {
            assert!(parse(records).is_err());
        }
        let full = parse(RECORDS).unwrap();
        assert_eq!(full.messages.len(), 2);
        assert_ne!(full.digest, parse(&RECORDS[..5]).unwrap().digest);
    }
}
