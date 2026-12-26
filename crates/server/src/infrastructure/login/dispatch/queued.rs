//! A queue claim does not create a turn. Only the attempt transaction
//! promotes the latest authored command into the normal turn lifecycle.
use super::super::commands::queue::event;
use super::{Job, ProjectResult, Step, one};
use sqlx::{Sqlite, Transaction};

pub(super) async fn transition(
    tx: &mut Transaction<'_, Sqlite>,
    job: &Job,
    step: &Step,
    stage: &str,
    now: i64,
) -> ProjectResult<bool> {
    if matches!(step, Step::Unknown { .. }) {
        // Never release older work automatically after an uncertain attempt.
        block(tx, job, now).await?;
        return Ok(false);
    }
    let queued: bool =
        sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM queue_entries WHERE command_id=?)")
            .bind(&job.command)
            .fetch_one(&mut **tx)
            .await?;
    if !queued {
        return Ok(false);
    }
    let kind = match step {
        Step::Claim => "queue.claimed",
        Step::Cancel => "queue.cancelled",
        Step::Requeue => "queue.updated",
        Step::Attempt => {
            one(sqlx::query("INSERT INTO turns(turn_id,session_id,command_id,state)
                SELECT entry_id,session_id,command_id,'accepted' FROM queue_entries WHERE command_id=?")
                .bind(&job.command).execute(&mut **tx).await?.rows_affected())?;
            let (seq, revision): (i64, i64) = sqlx::query_as(
                "UPDATE sessions SET revision=revision+1,last_seq=last_seq+1
                WHERE session_id=? RETURNING last_seq,revision",
            )
            .bind(job.session.encode())
            .fetch_one(&mut **tx)
            .await?;
            one(sqlx::query("INSERT INTO events(session_id,seq,command_id,turn_id,recorded_at,kind,revision,payload)
                SELECT session_id,?,command_id,turn_id,?,'turn.accepted',?,json_object('revision',?) FROM commands WHERE command_id=?")
                .bind(seq).bind(now).bind(revision).bind(revision).bind(&job.command).execute(&mut **tx).await?.rows_affected())?;
            return Ok(false);
        }
        Step::Unknown { .. } => return Ok(false),
    };
    let seq = event(tx, &job.command, kind, now, true).await?;
    sqlx::query("INSERT INTO dispatch_audit(command_id,seq,state,recorded_at) VALUES(?,?,?,?)")
        .bind(&job.command)
        .bind(seq)
        .bind(stage)
        .bind(now)
        .execute(&mut **tx)
        .await?;
    Ok(true)
}

pub(super) async fn block(
    tx: &mut Transaction<'_, Sqlite>,
    job: &Job,
    now: i64,
) -> ProjectResult<()> {
    let waiting: Vec<String> = sqlx::query_scalar(
        "SELECT q.command_id FROM queue_entries q JOIN outbox o USING(command_id)
             WHERE q.session_id=? AND o.state='queued' ORDER BY q.position",
    )
    .bind(job.session.encode())
    .fetch_all(&mut **tx)
    .await?;
    for command in waiting {
        one(sqlx::query(
            "UPDATE outbox SET state='blocked' WHERE command_id=? AND state='queued'",
        )
        .bind(&command)
        .execute(&mut **tx)
        .await?
        .rows_affected())?;
        event(tx, &command, "queue.blocked", now, true).await?;
    }
    Ok(())
}
