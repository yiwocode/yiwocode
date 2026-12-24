//! Request a single turn stop in the same authorized receipt transaction.
//! Queued work has no effect to drain. Running work remains active until
//! the coordinator observes the terminal result under its writer fence.
use super::{Error, PasswordSession, ProjectResult, Receipt, Submission, client};
use crate::infrastructure::login::step_up::one;
use sha2::{Digest, Sha256};
use sqlx::{Sqlite, Transaction};

pub(super) async fn request(
    tx: &mut Transaction<'_, Sqlite>,
    actor: &PasswordSession,
    server: &str,
    input: &Submission,
    turn: &str,
    now: i64,
) -> ProjectResult<Receipt> {
    let id = input.session.encode();
    let (original, binding, queued): (String, String, bool) = sqlx::query_as(
        "SELECT c.command_id,c.binding_id,o.state='queued' FROM commands c
         JOIN outbox o USING(command_id) JOIN turns t USING(command_id)
         JOIN bindings b ON b.session_id=c.session_id AND b.binding_id=c.binding_id
         WHERE c.session_id=? AND c.turn_id=? AND t.session_id=c.session_id AND t.turn_id=c.turn_id
           AND c.user_id=? AND c.server_id=? AND c.operation IN ('turn.start','queue.add','queue.update') AND (b.namespace IN ('codex-native','rpi-native','claude-native','pi-native','grok-native','agy-native','acp-native') OR b.profile_id IN ('mock','rpi-probe') OR (b.profile_id GLOB 'mock-*' AND b.namespace='mock-local'))
           AND ((o.state='queued' AND t.state='accepted') OR
           (o.state='attempting' AND t.state IN ('accepted','running','waiting_approval','waiting_input')))",
    )
    .bind(&id)
    .bind(turn)
    .bind(&actor.user)
    .bind(server)
    .fetch_optional(&mut **tx)
    .await?
    .ok_or(Error::Conflict)?;
    let (state, kind) = if queued {
        ("interrupted", "turn.interrupted")
    } else {
        ("cancelling", "turn.cancelling")
    };
    let (revision,seq):(i64,i64)=sqlx::query_as("UPDATE sessions SET revision=revision+1,last_seq=last_seq+1
        WHERE session_id=? AND revision=? AND revision<9007199254740991 AND last_seq<9007199254740991
        RETURNING revision,last_seq").bind(&id).bind(input.expected_revision).fetch_optional(&mut **tx).await?.ok_or(Error::Conflict)?;
    let digest = Sha256::digest(input.canonical.as_slice());
    let command:String=sqlx::query_scalar("INSERT INTO commands(command_id,server_id,user_id,session_id,request_id,
        device_id,device_bound,client,login_id,binding_id,operation,digest,canonical,revision,turn_id,recorded_at)
        VALUES(lower(hex(randomblob(16))),?,?,?,?,?,0,?,?,?,'turn.interrupt',?,?,?,?,?) RETURNING command_id")
        .bind(server).bind(&actor.user).bind(&id).bind(&input.request).bind(actor.binding.device.as_slice())
        .bind(client(actor.binding)).bind(&actor.login_id).bind(&binding).bind(digest.as_slice())
        .bind(input.canonical.as_slice()).bind(revision).bind(turn).bind(now).fetch_one(&mut **tx).await?;
    one(sqlx::query("UPDATE turns SET state=? WHERE command_id=?")
        .bind(state)
        .bind(&original)
        .execute(&mut **tx)
        .await?
        .rows_affected())?;
    super::super::dispatch::interactions::invalidate(tx, &original, now).await?;
    if queued {
        one(
            sqlx::query("UPDATE outbox SET state='cancelled' WHERE command_id=?")
                .bind(&original)
                .execute(&mut **tx)
                .await?
                .rows_affected(),
        )?;
    }
    sqlx::query(
        "INSERT INTO events(session_id,seq,command_id,turn_id,recorded_at,kind,revision,payload)
        VALUES(?,?,?,?,?,?,?,json_object('revision',?))",
    )
    .bind(&id)
    .bind(seq)
    .bind(command)
    .bind(turn)
    .bind(now)
    .bind(kind)
    .bind(revision)
    .bind(revision)
    .execute(&mut **tx)
    .await?;
    Ok(Receipt {
        request_id: input.request.clone(),
        operation: "turn.interrupt".into(),
        revision,
        turn_id: turn.into(),
        state: state.into(),
        attempt: None,
    })
}
