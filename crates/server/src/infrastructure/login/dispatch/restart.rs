//! Only the local, in-process Mock worker dies with the service. Never infer
//! that a separately managed process has exited from a missing connection.

use super::{Clock, Failure, Job, ProjectResult, SessionId, Step, commit, one, transition};
use crate::domain::settings::Value;
use sqlx::{Connection, Row, SqliteConnection};

pub(super) async fn recover(
    db: &mut SqliteConnection,
    clock: &Clock,
) -> ProjectResult<Option<Value>> {
    super::super::holds::restart(db, clock).await?;
    // Reconcile one claim per transaction. A second interruption leaves a
    // committed prefix. No listener exists until the entire scan succeeds.
    loop {
        let mut tx = db.begin_with("BEGIN IMMEDIATE").await?;
        let Some(row)=sqlx::query(
            "SELECT o.command_id,o.state,c.session_id,c.login_id,c.binding_id,b.namespace,b.profile_id,b.native_id,
                d.generation,d.holder,a.generation AS attempted,coalesce(t.state,CASE WHEN q.entry_id IS NOT NULL THEN 'queued' END) AS turn_state
             FROM outbox o JOIN commands c USING(command_id) JOIN bindings b USING(binding_id)
             LEFT JOIN turns t ON t.command_id=c.command_id
             LEFT JOIN queue_entries q ON q.command_id=c.command_id AND q.entry_id=c.turn_id AND q.session_id=c.session_id
             LEFT JOIN dispatch_claims d ON d.command_id=o.command_id AND d.generation=(
                SELECT max(generation) FROM dispatch_claims WHERE command_id=o.command_id)
             LEFT JOIN dispatch_attempts a ON a.command_id=o.command_id
             WHERE c.operation NOT IN ('turn.follow_up','turn.steer') AND o.state IN ('claimed','attempting','dispatched')
             ORDER BY o.command_id LIMIT 1")
            .fetch_optional(&mut *tx).await? else {
                tx.rollback().await?;
                break;
            };
        let profile: &str = row.try_get("profile_id")?;
        let namespace: &str = row.try_get("namespace")?;
        if !((namespace == "mock-local" && (profile == "mock" || profile.starts_with("mock-")))
            || super::super::coding::namespace(profile) == Some(namespace))
        {
            return Err(Failure::InvalidState.into());
        }
        let job = Job {
            command: row.try_get("command_id")?,
            session: SessionId::decode(row.try_get("session_id")?).ok_or(Failure::InvalidState)?,
            login: row.try_get("login_id")?,
        };
        let generation: i64 = row.try_get("generation")?;
        let attempt: Option<i64> = row.try_get("attempted")?;
        let state: &str = row.try_get("state")?;
        let step = match (state, attempt) {
            ("claimed", None)
                if matches!(row.try_get::<&str, _>("turn_state")?, "accepted" | "queued") =>
            {
                Step::Requeue
            }
            ("attempting" | "dispatched", Some(value)) if value == generation => Step::Unknown {
                rate_limited: false,
            },
            _ => return Err(Failure::InvalidState.into()),
        };
        // Release exactly the old claim. A different holder is not ours.
        one(sqlx::query(
            "UPDATE native_leases SET holder=NULL,binding_id=NULL
            WHERE namespace=? AND native_id=? AND binding_id=? AND generation=? AND holder=?",
        )
        .bind(namespace)
        .bind(row.try_get::<&str, _>("native_id")?)
        .bind(row.try_get::<&str, _>("binding_id")?)
        .bind(generation)
        .bind(row.try_get::<&[u8], _>("holder")?)
        .execute(&mut *tx)
        .await?
        .rows_affected())?;
        transition(&mut tx, &job, step, clock()?).await?;
        commit(tx).await?;
    }

    // Freeze the pre-listener set, including work behind a blocked head.
    // Queue edits replace the command but retain the logical turn ID.
    let mut tx = db.begin_with("BEGIN IMMEDIATE").await?;
    let settings = super::super::settings::current(&mut tx).await?;
    let policy = settings.overrides().get("restart").copied();
    sqlx::query("DELETE FROM history_holds")
        .execute(&mut *tx)
        .await?;
    if policy == Some(Value::Choice("historyOnly")) {
        sqlx::query(
            "INSERT INTO history_holds(session_id,turn_id)
            SELECT DISTINCT c.session_id,c.turn_id FROM outbox o JOIN commands c USING(command_id)
            JOIN bindings b USING(binding_id,session_id)
            WHERE b.namespace IN ('mock-local','codex-native','rpi-native','claude-native','pi-native','grok-native','agy-native','acp-native') AND o.state='queued'
            AND c.operation IN ('turn.start','queue.add','queue.update')
            AND NOT EXISTS(SELECT 1 FROM dispatch_attempts a WHERE a.command_id=c.command_id)",
        )
        .execute(&mut *tx)
        .await?;
    }
    commit(tx).await?;
    Ok(policy)
}
