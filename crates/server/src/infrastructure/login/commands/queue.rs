//! The immutable command holds the authored text, device and pinned target.
//! An edit replaces only the current command, never its FIFO position.
use super::{Error, PasswordSession, ProjectResult, Receipt, Submission, client, parameters};
use crate::{application::login::commands::Queue, infrastructure::login::step_up::one};
use sha2::{Digest, Sha256};
use sqlx::{Sqlite, Transaction};

pub(in crate::infrastructure::login) async fn event(
    tx: &mut Transaction<'_, Sqlite>,
    command: &str,
    kind: &str,
    now: i64,
    advance: bool,
) -> ProjectResult<i64> {
    let seq: i64 = sqlx::query_scalar(
        "UPDATE sessions SET last_seq=last_seq+1,revision=revision+?
        WHERE session_id=(SELECT session_id FROM commands WHERE command_id=?)
        AND revision<9007199254740991 AND last_seq<9007199254740991 RETURNING last_seq",
    )
    .bind(i64::from(advance))
    .bind(command)
    .fetch_optional(&mut **tx)
    .await?
    .ok_or(Error::Conflict)?;
    one(sqlx::query("INSERT INTO queue_events(session_id,seq,command_id,recorded_at,kind,revision)
        SELECT s.session_id,?,c.command_id,?,?,s.revision FROM commands c JOIN sessions s USING(session_id)
        WHERE c.command_id=?").bind(seq).bind(now).bind(kind).bind(command).execute(&mut **tx).await?.rows_affected())?;
    Ok(seq)
}

async fn withdraw(
    tx: &mut Transaction<'_, Sqlite>,
    command: &str,
    state: &str,
) -> ProjectResult<()> {
    if state == "claimed" {
        one(sqlx::query("UPDATE native_leases SET binding_id=NULL,holder=NULL
            WHERE (binding_id,generation,holder) IN (
            SELECT c.binding_id,d.generation,d.holder FROM commands c JOIN dispatch_claims d USING(command_id)
            WHERE c.command_id=? ORDER BY d.generation DESC LIMIT 1)")
            .bind(command).execute(&mut **tx).await?.rows_affected())?;
    }
    one(sqlx::query(
        "UPDATE outbox SET state='cancelled' WHERE command_id=?1 AND state=?2
             AND NOT EXISTS(SELECT 1 FROM dispatch_attempts WHERE command_id=?1)",
    )
    .bind(command)
    .bind(state)
    .execute(&mut **tx)
    .await?
    .rows_affected())?;
    Ok(())
}

pub(super) async fn change(
    tx: &mut Transaction<'_, Sqlite>,
    actor: &PasswordSession,
    server: &str,
    input: &Submission,
    now: i64,
    exposure: crate::domain::login::Exposure,
    parent: Option<&std::sync::Arc<crate::infrastructure::roots::Parent>>,
) -> ProjectResult<Receipt> {
    let super::Intent::Queue(action) = &input.intent else {
        return Err(Error::Invalid);
    };
    let id = input.session.encode();
    let revision: i64 = sqlx::query_scalar(
        "UPDATE sessions SET revision=revision+1
        WHERE session_id=? AND revision=? AND revision<9007199254740991 RETURNING revision",
    )
    .bind(&id)
    .bind(input.expected_revision)
    .fetch_optional(&mut **tx)
    .await?
    .ok_or(Error::Conflict)?;
    let (mut binding, native, profile): (String, bool, String) = sqlx::query_as(
        "SELECT binding_id,namespace<>'mock-local',profile_id FROM active_bindings WHERE session_id=?
        AND (namespace IN ('codex-native','rpi-native','claude-native','pi-native','grok-native','agy-native','acp-native') OR (namespace='mock-local'
        AND (profile_id='mock' OR profile_id GLOB 'mock-*')))",
    )
    .bind(&id)
    .fetch_optional(&mut **tx)
    .await?
    .ok_or(Error::Unsupported)?;
    if native && !matches!(action, Queue::Cancel { .. }) {
        validate_text(input, &profile)?;
        super::require_checked(input, &binding)?;
    }
    let (entry, operation, kind) = match action {
        Queue::Add { binding: target } => {
            if *target != binding || (native && !sqlx::query_scalar::<_,bool>(
                "SELECT EXISTS(SELECT 1 FROM turns t JOIN commands c USING(command_id,session_id)
                  WHERE t.session_id=? AND c.binding_id=? AND t.state IN ('accepted','running','waiting_input','waiting_approval'))")
                .bind(&id).bind(&binding).fetch_one(&mut **tx).await?) {
                return Err(Error::Conflict);
            }
            let full:bool=sqlx::query_scalar("SELECT count(*)>=64 OR EXISTS(SELECT 1 FROM turns WHERE session_id=?1 AND state='unknown')
                FROM queue_entries q JOIN outbox o USING(command_id) WHERE q.session_id=?1 AND o.state IN ('queued','claimed','blocked','attempting')")
                .bind(&id).fetch_one(&mut **tx).await?;
            if full {
                return Err(Error::Busy);
            }
            let entry: String = sqlx::query_scalar("SELECT lower(hex(randomblob(16)))")
                .fetch_one(&mut **tx)
                .await?;
            (entry, "queue.add", "queue.added")
        }
        Queue::Update { entry } | Queue::Cancel { entry } => {
            let (prior,state,original):(String,String,String)=sqlx::query_as("SELECT c.command_id,o.state,c.binding_id FROM queue_entries q JOIN commands c USING(command_id,session_id)
                JOIN outbox o USING(command_id) WHERE q.session_id=? AND q.entry_id=? AND c.turn_id=q.entry_id AND c.user_id=?
                AND c.server_id=? AND c.operation IN ('queue.add','queue.update')")
                .bind(&id).bind(entry).bind(&actor.user).bind(server)
                .fetch_optional(&mut **tx).await?.ok_or(Error::Conflict)?;
            let update = matches!(action, Queue::Update { .. });
            if original != binding {
                if update || state != "blocked" {
                    return Err(Error::Conflict);
                }
                binding = original;
            }
            if state != "queued" && (update || !matches!(state.as_str(), "blocked" | "claimed")) {
                return Err(Error::Conflict);
            }
            if update {
                // A new device may author a replacement, but cannot revive a
                // pending command after its original grant has been revoked.
                super::super::dispatch::revalidate_edit(
                    tx,
                    input.session,
                    &prior,
                    now,
                    exposure,
                    parent,
                    native,
                )
                .await?;
            }
            withdraw(tx, &prior, &state).await?;
            if update {
                (entry.clone(), "queue.update", "queue.updated")
            } else {
                (entry.clone(), "queue.cancel", "queue.cancelled")
            }
        }
    };
    let digest = Sha256::digest(input.canonical.as_slice());
    let command:String=sqlx::query_scalar("INSERT INTO commands(command_id,server_id,user_id,session_id,request_id,
        device_id,device_bound,client,login_id,binding_id,operation,digest,canonical,revision,turn_id,recorded_at)
        VALUES(lower(hex(randomblob(16))),?,?,?,?,?,0,?,?,?,?,?,?,?,?,?) RETURNING command_id")
        .bind(server).bind(&actor.user).bind(&id).bind(&input.request).bind(actor.binding.device.as_slice())
        .bind(client(actor.binding)).bind(&actor.login_id).bind(&binding).bind(operation).bind(digest.as_slice())
        .bind(input.canonical.as_slice()).bind(revision).bind(&entry).bind(now).fetch_one(&mut **tx).await?;
    let state = if matches!(action, Queue::Cancel { .. }) {
        "cancelled"
    } else {
        if profile == "grok" {
            parameters::grok_scope(tx, &command).await?;
        } else if !native {
            let (settings, _) = parameters::resolve(tx, &id, Default::default()).await?;
            parameters::snapshot(tx, &command, settings).await?;
        }
        sqlx::query("INSERT INTO outbox(command_id,state) VALUES(?,'queued')")
            .bind(&command)
            .execute(&mut **tx)
            .await?;
        let sql = if matches!(action, Queue::Add { .. }) {
            "INSERT INTO queue_entries(command_id,session_id,entry_id) VALUES(?,?,?)"
        } else {
            "UPDATE queue_entries SET command_id=? WHERE session_id=? AND entry_id=?"
        };
        one(sqlx::query(sql)
            .bind(&command)
            .bind(&id)
            .bind(&entry)
            .execute(&mut **tx)
            .await?
            .rows_affected())?;
        "queued"
    };
    event(tx, &command, kind, now, false).await?;
    Ok(Receipt {
        request_id: input.request.clone(),
        operation: operation.into(),
        revision,
        turn_id: entry,
        state: state.into(),
        attempt: None,
    })
}

pub(super) fn validate_text(input: &Submission, profile: &str) -> ProjectResult<()> {
    let command: serde_json::Value =
        serde_json::from_slice(&input.canonical).map_err(|_| Error::Invalid)?;
    let parts = command["payload"]["content"]
        .as_array()
        .ok_or(Error::Invalid)?;
    let [part] = parts.as_slice() else {
        return Err(Error::Invalid);
    };
    let text = part["text"].as_str().ok_or(Error::Invalid)?;
    if part["type"] != "text" || text.len() > 4096 || !super::admissible(profile, text) {
        return Err(Error::Invalid);
    }
    Ok(())
}
