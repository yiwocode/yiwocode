//! Resolve only a proven fenced in-process Mock attempt. The caller has
//! authorized the owner and checked for a previous command in this write
//! transaction. The original outbox and uncertain evidence never change.

use super::{Error, PasswordSession, ProjectResult, Receipt, Submission, client};
use crate::{application::login::dispatch::Attempt, infrastructure::login::step_up::one};
use sha2::{Digest, Sha256};
use sqlx::{Row, Sqlite, Transaction};

pub(super) async fn close(
    tx: &mut Transaction<'_, Sqlite>,
    actor: &PasswordSession,
    server: &str,
    input: &Submission,
    attempt: &str,
    now: i64,
) -> ProjectResult<Receipt> {
    let id = input.session.encode();
    let row=sqlx::query("SELECT c.command_id,c.binding_id,c.turn_id,c.operation,s.last_seq
        FROM dispatch_attempts a JOIN commands c USING(command_id)
        JOIN sessions s ON s.session_id=c.session_id
        JOIN outbox o USING(command_id) JOIN turns t ON t.session_id=c.session_id AND t.turn_id=c.turn_id
        AND (t.command_id=c.command_id OR c.operation IN ('turn.follow_up','turn.steer'))
        JOIN bindings b ON b.binding_id=c.binding_id AND b.session_id=s.session_id
        JOIN native_leases n ON n.namespace=b.namespace AND n.native_id=b.native_id
        WHERE s.session_id=? AND s.owner_id=? AND c.user_id=s.owner_id AND c.server_id=?
          AND a.attempt_id=? AND c.operation IN ('turn.start','queue.add','queue.update','turn.follow_up','turn.steer') AND b.namespace='mock-local' AND (b.profile_id='mock' OR b.profile_id GLOB 'mock-*')
          AND s.revision=? AND o.state='unknown' AND t.state='unknown' AND t.turn_id=c.turn_id
          AND t.session_id=s.session_id AND n.holder IS NULL AND n.binding_id IS NULL AND n.generation=a.generation
          AND EXISTS(SELECT 1 FROM dispatch_audit d JOIN events e ON e.command_id=d.command_id AND e.seq=d.seq
             WHERE d.command_id=c.command_id AND d.state='unknown' AND e.kind='dispatch.unknown' AND e.session_id=s.session_id)
          AND (c.operation IN ('turn.follow_up','turn.steer') OR NOT EXISTS(
              SELECT 1 FROM commands child JOIN dispatch_attempts ca ON ca.command_id=child.command_id
              JOIN outbox co ON co.command_id=child.command_id LEFT JOIN dispatch_resolutions cr ON cr.attempt_id=ca.attempt_id
              WHERE child.session_id=c.session_id AND child.turn_id=c.turn_id AND child.operation IN ('turn.follow_up','turn.steer')
              AND co.state='unknown' AND cr.command_id IS NULL))
          AND NOT EXISTS(SELECT 1 FROM dispatch_resolutions r WHERE r.attempt_id=a.attempt_id)")
        .bind(&id).bind(&actor.user).bind(server).bind(attempt).bind(input.expected_revision)
        .fetch_optional(&mut **tx).await?.ok_or(Error::Conflict)?;
    let original: &str = row.try_get("command_id")?;
    let turn: String = row.try_get("turn_id")?;
    let binding: String = row.try_get("binding_id")?;
    let previous: i64 = row.try_get("last_seq")?;
    let (revision,seq):(i64,i64)=sqlx::query_as("UPDATE sessions SET revision=revision+1,last_seq=last_seq+1
        WHERE session_id=? AND revision=? AND revision<9007199254740991 AND last_seq<9007199254740991
        RETURNING revision,last_seq").bind(&id).bind(input.expected_revision).fetch_optional(&mut **tx).await?.ok_or(Error::Conflict)?;
    let digest = Sha256::digest(input.canonical.as_slice());
    let command:String=sqlx::query_scalar("INSERT INTO commands(command_id,server_id,user_id,session_id,request_id,
        device_id,device_bound,client,login_id,binding_id,operation,digest,canonical,revision,turn_id,recorded_at)
        VALUES(lower(hex(randomblob(16))),?,?,?,?,?,0,?,?,?,'dispatch.resolve',?,?,?,?,?) RETURNING command_id")
        .bind(server).bind(&actor.user).bind(&id).bind(&input.request).bind(actor.binding.device.as_slice())
        .bind(client(actor.binding)).bind(&actor.login_id).bind(&binding).bind(digest.as_slice())
        .bind(input.canonical.as_slice()).bind(revision).bind(&turn).bind(now).fetch_one(&mut **tx).await?;
    sqlx::query("INSERT INTO dispatch_resolutions(command_id,attempt_id,decision,risk_confirmed,previous_seq)
        VALUES(?,?,'closeWithoutRetry',1,?)").bind(&command).bind(attempt).bind(previous).execute(&mut **tx).await?;
    if !matches!(
        row.try_get::<&str, _>("operation")?,
        "turn.follow_up" | "turn.steer"
    ) {
        sqlx::query("UPDATE items SET complete=1 WHERE command_id=? AND complete=0")
            .bind(original)
            .execute(&mut **tx)
            .await?;
        one(
            sqlx::query("UPDATE turns SET state='closed' WHERE command_id=? AND state='unknown'")
                .bind(original)
                .execute(&mut **tx)
                .await?
                .rows_affected(),
        )?;
    }
    sqlx::query(
        "INSERT INTO dispatch_audit(command_id,seq,state,recorded_at) VALUES(?,?,'closed',?)",
    )
    .bind(original)
    .bind(seq)
    .bind(now)
    .execute(&mut **tx)
    .await?;
    sqlx::query(
        "INSERT INTO events(session_id,seq,command_id,turn_id,recorded_at,kind,revision,payload)
        VALUES(?,?,?,?,?,'dispatch.resolved',?,json_object('revision',?))",
    )
    .bind(&id)
    .bind(seq)
    .bind(&command)
    .bind(&turn)
    .bind(now)
    .bind(revision)
    .bind(revision)
    .execute(&mut **tx)
    .await?;
    Ok(Receipt {
        request_id: input.request.clone(),
        operation: "dispatch.resolve".into(),
        revision,
        turn_id: turn.clone(),
        state: "closed".into(),
        attempt: Some(Attempt {
            id: attempt.into(),
            binding,
            operation: row.try_get("operation")?,
            turn,
            state: "closed".into(),
        }),
    })
}
