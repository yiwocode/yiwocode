//! Correlated native queues. Only its original writer can submit
//! or observe this command. No recovery transition returns it to queued.
use super::{Exposure, Failure, ProjectResult, device_role, one};
use crate::application::login::follow_up::{Key, LiveAction, NativeQueue, Observation, Submission};
use sqlx::{Row, SqliteConnection};
use zeroize::Zeroizing;

pub(in crate::infrastructure::login) async fn audit(
    db: &mut SqliteConnection,
    command: &str,
    state: &str,
    now: i64,
) -> ProjectResult<()> {
    let unknown = state == "unknown";
    let (seq,revision):(i64,i64)=sqlx::query_as(
        "UPDATE sessions SET last_seq=last_seq+1,revision=revision+?
        WHERE session_id=(SELECT session_id FROM commands WHERE command_id=?) RETURNING last_seq,revision")
        .bind(i64::from(unknown)).bind(command).fetch_one(&mut *db).await?;
    one(sqlx::query("INSERT INTO events(session_id,seq,command_id,turn_id,recorded_at,kind,revision,payload)
        SELECT session_id,?,command_id,turn_id,?,?,?,json_object('revision',?) FROM commands WHERE command_id=?")
        .bind(seq).bind(now).bind(if unknown{"dispatch.unknown"}else{"session.updated"}).bind(revision).bind(revision)
        .bind(command).execute(&mut *db).await?.rows_affected())?;
    sqlx::query("INSERT INTO dispatch_audit(command_id,seq,state,recorded_at) VALUES(?,?,?,?)")
        .bind(command)
        .bind(seq)
        .bind(state)
        .bind(now)
        .execute(db)
        .await?;
    Ok(())
}

pub(super) async fn transition(
    db: &mut SqliteConnection,
    id: &str,
    from: &str,
    to: &str,
    now: i64,
) -> ProjectResult<()> {
    one(
        sqlx::query("UPDATE outbox SET state=? WHERE command_id=? AND state=?")
            .bind(to)
            .bind(id)
            .bind(from)
            .execute(&mut *db)
            .await?
            .rows_affected(),
    )?;
    audit(db, id, to, now).await
}

pub(super) async fn recover(
    db: &mut SqliteConnection,
    parent: &str,
    now: i64,
) -> ProjectResult<()> {
    let children:Vec<(String,String)>=sqlx::query_as("SELECT c.command_id,o.state FROM turns t JOIN commands c USING(session_id,turn_id)
        JOIN outbox o ON o.command_id=c.command_id WHERE t.command_id=? AND c.operation IN ('turn.follow_up','turn.steer')
        AND o.state IN ('claimed','attempting','dispatched') ORDER BY c.revision").bind(parent).fetch_all(&mut *db).await?;
    for (id, state) in children {
        transition(
            db,
            &id,
            &state,
            if state == "claimed" {
                "cancelled"
            } else {
                "unknown"
            },
            now,
        )
        .await?;
    }
    Ok(())
}

pub(super) enum Action {
    Send(LiveAction, Submission),
    Received,
    Continue,
}

pub(super) async fn advance(
    db: &mut SqliteConnection,
    parent: &str,
    queue: Option<&mut dyn NativeQueue>,
    cancelled: bool,
    now: i64,
    exposure: Exposure,
) -> ProjectResult<Action> {
    let Some(row)=sqlx::query("SELECT c.command_id,c.turn_id,c.user_id,c.operation,o.state,d.generation,a.attempt_id
        FROM turns t JOIN commands p ON p.command_id=t.command_id JOIN dispatch_attempts root ON root.command_id=p.command_id
        JOIN commands c ON c.session_id=t.session_id AND c.turn_id=t.turn_id AND c.operation IN ('turn.follow_up','turn.steer')
        AND c.binding_id=p.binding_id AND c.user_id=p.user_id AND c.server_id=p.server_id
        JOIN outbox o ON o.command_id=c.command_id JOIN dispatch_claims d ON d.command_id=c.command_id AND d.generation=root.generation
        LEFT JOIN dispatch_attempts a ON a.command_id=d.command_id AND a.generation=d.generation
        WHERE t.command_id=? AND (o.state='claimed' OR (? AND o.state='attempting')) ORDER BY c.revision LIMIT 1")
        .bind(parent).bind(queue.is_some()).fetch_optional(&mut *db).await? else{return Ok(Action::Continue)};
    let id: &str = row.try_get("command_id")?;
    let generation: i64 = row.try_get("generation")?;
    let turn: String = row.try_get("turn_id")?;
    let action = match row.try_get::<&str, _>("operation")? {
        "turn.steer" if queue.as_ref().is_none_or(|q| q.supports_steer()) => LiveAction::Steer,
        "turn.follow_up" => LiveAction::FollowUp,
        _ => return Err(Failure::InvalidState.into()),
    };
    if row.try_get::<&str, _>("state")? == "attempting" {
        let Some(queue) = queue else {
            return Ok(Action::Continue);
        };
        let key = Key {
            generation,
            turn,
            attempt: row.try_get("attempt_id")?,
        };
        let state = match (action, queue.observe()) {
            (LiveAction::Steer, Some(Observation::Applied(k))) if k == key => "completed",
            (LiveAction::FollowUp, Some(Observation::Accepted(k))) if k == key => "dispatched",
            _ => return Err(Failure::InvalidState.into()),
        };
        transition(db, id, "attempting", state, now).await?;
        return Ok(Action::Received);
    }
    // Parent authorization already fenced project, owner and profile. The
    // device that requested this follow-up may be a different login.
    let text = if cancelled {
        None
    } else {
        authorized_text(db, id, now, exposure).await?
    };
    let Some(text) = text else {
        transition(db, id, "claimed", "cancelled", now).await?;
        if queue.is_none() {
            return Ok(Action::Received);
        }
        return Ok(Action::Continue);
    };
    let attempt = sqlx::query_scalar(
        "INSERT INTO dispatch_attempts(command_id,generation,attempt_id,attempted_at)
        VALUES(?,?,lower(hex(randomblob(16))),?) RETURNING attempt_id",
    )
    .bind(id)
    .bind(generation)
    .bind(now)
    .fetch_one(&mut *db)
    .await?;
    transition(db, id, "claimed", "attempting", now).await?;
    Ok(Action::Send(
        action,
        Submission {
            key: Key {
                generation,
                turn,
                attempt,
            },
            text,
        },
    ))
}

async fn authorized_text(
    db: &mut SqliteConnection,
    id: &str,
    now: i64,
    exposure: Exposure,
) -> ProjectResult<Option<Zeroizing<String>>> {
    let Some(row)=sqlx::query("SELECT c.user_id,c.canonical,(SELECT namespace FROM active_bindings WHERE binding_id=c.binding_id AND session_id=c.session_id) AS namespace,f.credential_version,f.admin,f.has_factor FROM commands c
        JOIN device_families f ON f.login_id=c.login_id AND f.user_id=c.user_id AND f.server_id=c.server_id
        AND f.device_id=c.device_id AND f.client=c.client
        WHERE c.command_id=? AND f.revoked_at IS NULL AND f.created_at<=? AND f.expires_at>? AND c.recorded_at<=?")
        .bind(id).bind(now).bind(now).bind(now).fetch_optional(&mut *db).await? else{return Ok(None)};
    if device_role(db, &row, now, exposure).await?.is_none() {
        return Ok(None);
    }
    let text = super::playback::command_text(row.try_get("canonical")?)?;
    if let Some(namespace @ ("pi-native" | "rpi-native" | "codex-native")) =
        row.try_get::<Option<&str>, _>("namespace")?
    {
        return Ok(super::super::commands::ordinary(namespace, &text)
            .map(|v| Zeroizing::new(v.into_owned())));
    }
    Ok(Some(text))
}

pub(super) async fn finish(
    db: &mut SqliteConnection,
    parent: &str,
    queue: &mut dyn NativeQueue,
    now: i64,
) -> ProjectResult<()> {
    let row=sqlx::query("SELECT c.command_id,c.turn_id,a.attempt_id,a.generation FROM turns t JOIN commands c USING(session_id,turn_id)
        JOIN outbox o ON o.command_id=c.command_id JOIN dispatch_attempts a ON a.command_id=c.command_id
        WHERE t.command_id=? AND c.operation='turn.follow_up' AND o.state='dispatched'")
        .bind(parent).fetch_optional(&mut *db).await?;
    match (row, queue.observe()) {
        (None, None) => Ok(()),
        (Some(row), Some(Observation::Finished(key, ok)))
            if key.attempt == row.try_get::<&str, _>("attempt_id")?
                && key.turn == row.try_get::<&str, _>("turn_id")?
                && key.generation == row.try_get::<i64, _>("generation")? =>
        {
            transition(
                db,
                row.try_get("command_id")?,
                "dispatched",
                if ok { "completed" } else { "failed" },
                now,
            )
            .await
        }
        _ => Err(Failure::InvalidState.into()),
    }
}
