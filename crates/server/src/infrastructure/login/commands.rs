//! Compare the normalized operation before checking the revision for a new
//! request. The database writer lock covers authorization and receipt creation.

use super::{
    Store,
    step_up::{client, one},
    writers,
};
use crate::application::login::{
    Clock, Failure, PasswordSession,
    commands::{CommandStore, Intent, Receipt, Submission},
    projects::{Error, ProjectResult},
};
use crate::domain::authorization::SessionId;
use sha2::{Digest, Sha256};
use sqlx::{Connection, Row};
impl CommandStore for Store {
    async fn receipt(
        &mut self,
        actor: &PasswordSession,
        session: SessionId,
        request: &str,
        submission: Option<&Submission>,
        clock: &Clock,
    ) -> ProjectResult<Receipt> {
        let exposure = self.exposure();
        let mut tx = self.0.begin_with("BEGIN IMMEDIATE").await?;
        let server = writers::authorize(&mut tx, actor, session, clock, exposure, self.3).await?;
        let id = session.encode();
        let prior = sqlx::query(
            "SELECT operation,device_bound,device_id,login_id,digest,revision,turn_id
            FROM commands WHERE server_id=? AND user_id=? AND session_id=? AND request_id=?",
        )
        .bind(&server)
        .bind(&actor.user)
        .bind(&id)
        .bind(request)
        .fetch_optional(&mut *tx)
        .await?;
        let receipt = if let Some(row) = prior {
            let operation: &str = row.try_get("operation")?;
            if operation != "turn.start"
                || (row.try_get::<bool, _>("device_bound")?
                    && (row.try_get::<&[u8], _>("device_id")? != actor.binding.device.as_slice()
                        || row.try_get::<&[u8], _>("login_id")? != actor.login_id.as_slice()))
            {
                return Err(Error::Missing);
            }
            if let Some(input) = submission
                && Sha256::digest(input.canonical.as_slice()).as_slice()
                    != row.try_get::<&[u8], _>("digest")?
            {
                return Err(Error::Key);
            }
            Receipt {
                request_id: request.into(),
                operation: operation.into(),
                revision: row.try_get("revision")?,
                turn_id: row.try_get("turn_id")?,
                state: "blocked",
            }
        } else {
            let input = submission.ok_or(Error::Missing)?;
            if !matches!(input.intent, Intent::TextStart) {
                return Err(Error::Unsupported);
            }
            let expected = input.expected_revision;
            let revision = expected
                .checked_add(1)
                .filter(|r| *r <= 9007199254740991)
                .ok_or(Error::Conflict)?;
            let body = &input.canonical;
            let digest = Sha256::digest(body.as_slice());
            let binding: String = sqlx::query_scalar(
                "SELECT binding_id FROM bindings
                WHERE session_id=? AND profile_id='mock'",
            )
            .bind(&id)
            .fetch_optional(&mut *tx)
            .await?
            .ok_or(Error::Unsupported)?;
            let changed =
                sqlx::query("UPDATE sessions SET revision=? WHERE session_id=? AND revision=?")
                    .bind(revision)
                    .bind(&id)
                    .bind(expected)
                    .execute(&mut *tx)
                    .await?;
            if changed.rows_affected() != 1 {
                return Err(Error::Conflict);
            }
            let turn: String = sqlx::query_scalar("SELECT lower(hex(randomblob(16)))")
                .fetch_one(&mut *tx)
                .await?;
            one(sqlx::query(
                "INSERT INTO commands(command_id,server_id,user_id,session_id,request_id,
                device_id,device_bound,client,login_id,binding_id,operation,digest,canonical,revision,turn_id,recorded_at)
                VALUES(lower(hex(randomblob(16))),?,?,?,?,?,?,?,?,?,'turn.start',?,?,?,?,?)")
                .bind(server).bind(&actor.user).bind(&id).bind(request).bind(actor.binding.device.as_slice())
                .bind(input.device_bound).bind(client(actor.binding)).bind(&actor.login_id)
                .bind(binding).bind(digest.as_slice()).bind(body.as_slice()).bind(revision).bind(&turn).bind(clock()?)
                .execute(&mut *tx).await?.rows_affected())?;
            Receipt {
                request_id: request.into(),
                operation: "turn.start".into(),
                revision,
                turn_id: turn,
                state: "blocked",
            }
        };
        tx.commit()
            .await
            .map_err(|e| Failure::Commit(Box::new(e)))?;
        Ok(receipt)
    }
}
