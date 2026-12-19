//! All writes use the command transaction. No publication or external calls
//! may occur until the caller has committed successfully.

use super::step_up::one;
use crate::application::login::projects::{Error, ProjectResult};
use crate::domain::authorization::SessionId;
use sqlx::{Sqlite, Transaction};

pub(super) async fn accept(
    tx: &mut Transaction<'_, Sqlite>,
    session: SessionId,
    command: &str,
    turn: &str,
    revision: i64,
    now: i64,
) -> ProjectResult<()> {
    let id = session.encode();
    one(sqlx::query(
        "INSERT INTO turns(turn_id,session_id,command_id,state) VALUES(?,?,?,'accepted')",
    )
    .bind(turn)
    .bind(&id)
    .bind(command)
    .execute(&mut **tx)
    .await?
    .rows_affected())?;
    let seq: i64 = sqlx::query_scalar(
        "UPDATE sessions SET last_seq=last_seq+1
        WHERE session_id=? AND revision=? AND last_seq<9007199254740991 RETURNING last_seq",
    )
    .bind(&id)
    .bind(revision)
    .fetch_optional(&mut **tx)
    .await?
    .ok_or(Error::Conflict)?;
    one(sqlx::query(
        "INSERT INTO events(session_id,seq,command_id,turn_id,recorded_at,kind,revision,payload)
        VALUES(?,?,?,?,?,'turn.accepted',?,json_object('revision',?))",
    )
    .bind(id)
    .bind(seq)
    .bind(command)
    .bind(turn)
    .bind(now)
    .bind(revision)
    .bind(revision)
    .execute(&mut **tx)
    .await?
    .rows_affected())?;
    one(
        sqlx::query("INSERT INTO outbox(command_id,state) VALUES(?,'queued')")
            .bind(command)
            .execute(&mut **tx)
            .await?
            .rows_affected(),
    )?;
    Ok(())
}
