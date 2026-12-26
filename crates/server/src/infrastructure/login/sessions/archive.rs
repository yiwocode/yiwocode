//! Session state, audit and the local fixture's resume receipt share one
//! transaction. Opening a timeline does not acquire a native writer.
use super::*;
use crate::application::login::sessions::{Action, Transition};

impl Access<'_> {
    pub(super) async fn check_transition(
        &self,
        db: &mut SqliteConnection,
        input: &Transition,
    ) -> ProjectResult<Option<Session>> {
        let session = self
            .read(db, Some(input.session), None, None, 1)
            .await?
            .pop()
            .ok_or(Error::Missing)?;
        if session.shared_revision.is_some() {
            return Err(Error::Missing);
        }
        session.execution.as_ref().ok_or(Error::Forbidden)?;
        let key = Sha256::digest(&input.key);
        let id = input.session.encode();
        let action = input.action;
        let revision = input
            .expected
            .checked_add(1)
            .filter(|r| *r <= 9_007_199_254_740_991)
            .ok_or(Error::Conflict)?;
        if let Some(row) = sqlx::query(
            "SELECT action,revision FROM session_transitions WHERE session_id=? AND user_id=? AND request_key=?",
        ).bind(&id).bind(&self.actor.user).bind(key.as_slice()).fetch_optional(&mut *db).await? {
            if row.try_get::<&str,_>("action")? != action.label()
                || row.try_get::<i64,_>("revision")? != revision {
                return Err(Error::Key);
            }
            return Ok(None);
        }
        super::super::holds::require_free(db, &id).await?;
        if session.revision != input.expected || session.archived != (action == Action::Reopen) {
            return Err(Error::Conflict);
        }
        // Unknown work on another binding to this exact native history
        // also prevents claiming a safe handoff point.
        let busy: bool = sqlx::query_scalar(
            "SELECT EXISTS(SELECT 1 FROM bindings b JOIN bindings other USING(namespace,native_id)
             WHERE b.session_id=? AND (
                EXISTS(SELECT 1 FROM native_leases n WHERE n.namespace=b.namespace AND n.native_id=b.native_id
                       AND n.holder IS NOT NULL)
                OR EXISTS(SELECT 1 FROM turns t WHERE t.session_id=other.session_id
                       AND t.state NOT IN ('completed','interrupted','failed','closed'))
                OR EXISTS(SELECT 1 FROM outbox o JOIN commands c USING(command_id)
                       WHERE c.session_id=other.session_id AND o.state IN ('queued','claimed','attempting','dispatched','blocked'))))",
        ).bind(&id).fetch_one(&mut *db).await?;
        if busy {
            return Err(Error::Busy);
        }
        Ok(Some(session))
    }

    pub(super) async fn transition(
        &self,
        db: &mut SqliteConnection,
        server: &str,
        now: i64,
        input: Transition,
        restored: Option<&super::restore::Verified>,
    ) -> ProjectResult<(Output, bool)> {
        let action = input.action;
        let Some(session) = self.check_transition(db, &input).await? else {
            return Ok((Output::Changed(action, input.expected + 1), false));
        };
        let (profile, _, _) = session.execution.as_ref().ok_or(Error::Forbidden)?;
        if (profile == "acp" && action == Action::Reopen) != restored.is_some() {
            return Err(Error::Unsupported);
        }
        let id = input.session.encode();
        let revision = input.expected + 1;
        let key = Sha256::digest(input.key);
        let generation = if action == Action::Resume {
            if profile != "rpi-history" {
                return Err(Error::Unsupported);
            }
            Some(super::super::imports::resume(db, self.actor, &session, self.fixture).await?)
        } else {
            None
        };
        one(sqlx::query(
            "UPDATE sessions SET revision=? WHERE session_id=? AND owner_id=? AND revision=?",
        )
        .bind(revision)
        .bind(&id)
        .bind(&self.actor.user)
        .bind(input.expected)
        .execute(&mut *db)
        .await?
        .rows_affected())?;
        one(sqlx::query(
            "INSERT INTO session_transitions(session_id,revision,action,generation,request_key,request_id,
             event_id,outcome,server_id,user_id,device_id,recorded_at)
             VALUES(?,?,?,?,?,randomblob(16),randomblob(16),'success',?,?,?,?)",
        ).bind(&id).bind(revision).bind(action.label()).bind(generation).bind(key.as_slice())
          .bind(server).bind(&self.actor.user).bind(self.actor.binding.device.as_slice()).bind(now)
          .execute(db).await?.rows_affected())?;
        Ok((Output::Changed(action, revision), true))
    }
}
