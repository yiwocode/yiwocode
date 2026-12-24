//! An attempt without a durable outcome is already uncertain. Do not
//! reconstruct its payload or resume it on startup.
mod native;
use super::{
    Store,
    commands::queue,
    holds,
    sessions::{handoff::load, preflight::Context},
    step_up::{client, one},
};
use crate::application::login::{
    Clock, Failure, PasswordSession,
    commands::{Receipt, Submission},
    delivery::{Capture, Confirmation, DeliveryStore, Outcome, Stage},
    projects::{Error, ProjectResult},
};
use sha2::{Digest, Sha256};
use sqlx::{Connection, Sqlite, SqliteConnection, Transaction};
use std::time::Instant;

async fn persist(
    db: &mut SqliteConnection,
    actor: &PasswordSession,
    input: &Submission,
    attempt: &str,
    action: &str,
    revision: i64,
    now: i64,
) -> ProjectResult<String> {
    // Retain only a comparison digest of the normalized command. In
    // particular, the preview handle must not survive in canonical.
    let command=sqlx::query_scalar("INSERT INTO commands(command_id,server_id,user_id,session_id,request_id,
        device_id,device_bound,client,login_id,binding_id,operation,digest,canonical,revision,turn_id,recorded_at)
        SELECT lower(hex(randomblob(16))),m.server_id,?,b.session_id,?,?,1,?,?,b.binding_id,?,?,x'',?,?,?
        FROM active_bindings b CROSS JOIN server_meta m WHERE b.session_id=? AND m.singleton=1 RETURNING command_id")
        .bind(&actor.user).bind(&input.request).bind(actor.binding.device.as_slice()).bind(client(actor.binding)).bind(&actor.login_id)
        .bind(action).bind(Sha256::digest(input.canonical.as_slice()).as_slice()).bind(revision).bind(attempt).bind(now)
        .bind(input.session.encode()).fetch_one(db).await?;
    Ok(command)
}

fn receipt(input: &Submission, action: &str, attempt: &str, revision: i64, state: &str) -> Receipt {
    Receipt {
        request_id: input.request.clone(),
        operation: action.into(),
        revision,
        turn_id: attempt.into(),
        attempt: None,
        state: state.into(),
    }
}

async fn block(tx: &mut Transaction<'_, Sqlite>, id: &str, now: i64) -> ProjectResult<()> {
    let entries: Vec<String> = sqlx::query_scalar(
        "SELECT q.command_id FROM queue_entries q JOIN outbox o USING(command_id)
        WHERE q.session_id=? AND o.state='queued' ORDER BY q.position",
    )
    .bind(id)
    .fetch_all(&mut **tx)
    .await?;
    for command in entries {
        one(sqlx::query(
            "UPDATE outbox SET state='blocked' WHERE command_id=? AND state='queued'",
        )
        .bind(&command)
        .execute(&mut **tx)
        .await?
        .rows_affected())?;
        queue::event(tx, &command, "queue.blocked", now, false).await?;
    }
    Ok(())
}

pub(super) async fn close(
    tx: &mut Transaction<'_, Sqlite>,
    actor: &PasswordSession,
    input: &Submission,
    attempt: &str,
    now: i64,
) -> ProjectResult<Option<Receipt>> {
    let id = input.session.encode();
    let pending:Option<String>=sqlx::query_scalar("SELECT u.attempt_id FROM unresolved_handoffs u
        JOIN active_bindings b USING(session_id) WHERE u.session_id=? AND b.binding_id=u.source_binding")
        .bind(&id).fetch_optional(&mut **tx).await?;
    let Some(existing) = pending else {
        return Ok(None);
    };
    if existing != attempt {
        return Err(Error::Conflict);
    }
    let revision = sqlx::query_scalar(
        "UPDATE sessions SET revision=revision+1 WHERE session_id=? AND owner_id=?
        AND revision=? AND revision<9007199254740991 RETURNING revision",
    )
    .bind(&id)
    .bind(&actor.user)
    .bind(input.expected_revision)
    .fetch_optional(&mut **tx)
    .await?
    .ok_or(Error::Conflict)?;
    let command = persist(tx, actor, input, attempt, "dispatch.resolve", revision, now).await?;
    one(sqlx::query(
        "INSERT INTO handoff_closures(attempt_id,command_id,decision,risk_confirmed,previous_seq)
            SELECT ?,?,'closeWithoutRetry',1,last_seq FROM sessions WHERE session_id=?",
    )
    .bind(attempt)
    .bind(command)
    .bind(&id)
    .execute(&mut **tx)
    .await?
    .rows_affected())?;
    block(tx, &id, now).await?;
    Ok(Some(receipt(
        input,
        "dispatch.resolve",
        attempt,
        revision,
        "closed",
    )))
}

impl DeliveryStore for Store {
    // Bound diagnostics per service process. No paths, remote output or error chains.
    fn receiver_failure(stage: Stage, cause: &Error) {
        use std::{io::Write, sync::Once};
        static PREPARE: Once = Once::new();
        static WRITE: Once = Once::new();
        static OBSERVE: Once = Once::new();
        let (once, phase, result) = match stage {
            Stage::Prepare => (&PREPARE, "prepare", "failed"),
            Stage::Write => (&WRITE, "write", "unknown"),
            Stage::Observe => (&OBSERVE, "observe", "unknown"),
        };
        once.call_once(|| {
            let kind = match cause {
                Error::Conflict => "identity",
                Error::Login(Failure::Native(_)) => "provider",
                Error::Unsupported => "unsupported",
                _ => "unavailable",
            };
            let _ = writeln!(
                std::io::stderr(),
                "{}",
                serde_json::json!({
                    "operation":"nativeTransfer", "phase":phase, "result":result, "kind":kind
                })
            );
        });
    }
    type Launch = native::Launch;
    type Receiver = native::Receiver;
    async fn launch_plan(
        &mut self,
        query: &crate::application::login::handoff::Query,
        limits: crate::MockLimits,
    ) -> ProjectResult<Self::Launch> {
        native::plan(self, query, limits).await
    }
    async fn open_receiver(plan: Self::Launch) -> ProjectResult<Self::Receiver> {
        plan.open().await
    }
    async fn write_receiver(
        receiver: &mut Self::Receiver,
        text: &str,
        attempt: &str,
    ) -> ProjectResult<()> {
        receiver.write(text, attempt).await
    }
    async fn observe_receiver(receiver: Self::Receiver, sent: Capture) -> ProjectResult<Outcome> {
        receiver.observe(sent).await
    }

    async fn begin_transfer(
        &mut self,
        actor: &PasswordSession,
        confirmation: &Confirmation<'_>,
        expected: Capture,
        clock: &Clock,
    ) -> ProjectResult<Receipt> {
        let context = Context::new(self);
        let mut tx = self.0.begin_with("BEGIN IMMEDIATE").await?;
        let request = &confirmation.request;
        let input = confirmation.command;
        let id = input.session.encode();
        let fresh = load(&mut tx, actor, request.query, clock, &context).await?;
        if input.session != request.query.inputs.session
            || fresh.history != request.current.history
            || fresh.history.share_revision >= 9_007_199_254_740_991
            || fresh.inputs.target != request.current.inputs.target
            || fresh.inputs.target.revision != input.expected_revision
        {
            return Err(Error::Conflict);
        }
        let dest = &fresh.history.destination;
        let now = clock()?;
        // Leave room for settlement and an explicit close after ambiguity.
        let (attempt,binding,mode):(String,String,String)=sqlx::query_as("SELECT lower(hex(randomblob(16))),lower(hex(randomblob(16))),h.mode
            FROM handoff_holds h JOIN sessions s USING(session_id) WHERE h.session_id=? AND h.user_id=? AND h.login_id=?
            AND h.device_id=? AND h.token_hash=? AND h.digest=? AND h.revision=s.revision AND h.revision=? AND h.revision<=9007199254740988
            AND s.last_seq<=9007199254740927 AND h.source_binding=? AND h.target_profile=? AND h.target_revision=?
            AND h.created_at<=? AND h.expires_at=? AND h.expires_at>?")
            .bind(&id).bind(&actor.user).bind(&actor.login_id).bind(actor.binding.device.as_slice()).bind(request.token.as_slice())
            .bind(request.digest.as_slice()).bind(input.expected_revision).bind(&fresh.inputs.target.binding)
            .bind(&dest.profile).bind(dest.revision).bind(now).bind(confirmation.expires).bind(now)
            .fetch_optional(&mut *tx).await?.ok_or(Error::Expired)?;
        let revision = holds::release(&mut tx, &id, "confirmed", now).await?;
        let command = persist(
            &mut tx,
            actor,
            input,
            &attempt,
            "handoff.confirm",
            revision,
            now,
        )
        .await?;
        one(sqlx::query("INSERT INTO handoff_attempts(attempt_id,command_id,session_id,source_binding,target_binding,target_profile,
            target_revision,target_model,mode,through_seq,manifest_hash,transfer_hash,transfer_bytes) VALUES(?,?,?,?,?,?,?,?,?,?,?,?,?)")
            .bind(&attempt).bind(command).bind(&id).bind(&fresh.inputs.target.binding).bind(binding).bind(&dest.profile).bind(dest.revision)
            .bind(dest.model()).bind(mode).bind(fresh.history.through).bind(request.digest.as_slice())
            .bind(expected.digest.as_slice()).bind(expected.bytes).execute(&mut *tx).await?.rows_affected())?;
        if Instant::now() >= confirmation.deadline || clock()? >= confirmation.expires {
            return Err(Error::Expired);
        }
        tx.commit()
            .await
            .map_err(|e| Failure::Commit(Box::new(e)))?;
        Ok(receipt(
            input,
            "handoff.confirm",
            &attempt,
            revision,
            "unknown",
        ))
    }

    async fn finish_transfer(
        &mut self,
        attempt: &str,
        outcome: Outcome,
        clock: &Clock,
    ) -> ProjectResult<()> {
        let mut tx = self.0.begin_with("BEGIN IMMEDIATE").await?;
        let (id, expected, size): (String, Vec<u8>, i64) = sqlx::query_as(
            "SELECT u.session_id,u.transfer_hash,u.transfer_bytes
            FROM unresolved_handoffs u JOIN commands c USING(command_id,session_id)
            JOIN sessions s USING(session_id) JOIN active_bindings b USING(session_id)
            WHERE u.attempt_id=? AND b.binding_id=u.source_binding AND s.revision=c.revision",
        )
        .bind(attempt)
        .fetch_one(&mut *tx)
        .await?;
        let (outcome, native) = match outcome {
            Outcome::Native(c, b) => (Outcome::Accepted(c), Some(b)),
            other => (other, None),
        };
        let (state, capture) = match outcome {
            Outcome::Native(..) | Outcome::Uncertain => ("unknown", None),
            Outcome::Rejected => ("failed", None),
            Outcome::Accepted(c) if c.digest.as_slice() == expected && c.bytes == size => {
                ("completed", Some(c))
            }
            Outcome::Accepted(c) | Outcome::Unknown(c) => ("unknown", Some(c)),
        };
        let now = clock()?;
        let revision: i64 = sqlx::query_scalar(
            "UPDATE sessions SET revision=revision+1 WHERE session_id=? RETURNING revision",
        )
        .bind(&id)
        .fetch_one(&mut *tx)
        .await?;
        one(sqlx::query("INSERT INTO handoff_outcomes(attempt_id,state,received_hash,received_bytes,revision,recorded_at) VALUES(?,?,?,?,?,?)")
            .bind(attempt).bind(state).bind(capture.as_ref().map(|c|c.digest.as_slice())).bind(capture.as_ref().map(|c|c.bytes))
            .bind(revision).bind(now).execute(&mut *tx).await?.rows_affected())?;
        if state == "completed" {
            if let Some(target) = native {
                one(sqlx::query("INSERT INTO native_transfers(attempt_id,native_id,directory,effort,answer_hash) VALUES(?,?,?,?,?)")
                    .bind(attempt).bind(target.id).bind(target.directory).bind(target.effort).bind(target.answer.as_slice()).execute(&mut *tx).await?.rows_affected())?;
            }
            one(sqlx::query("INSERT INTO bindings(binding_id,session_id,profile_id,profile_revision,model,namespace,native_id,since_revision,control_floor)
                SELECT target_binding,session_id,target_profile,target_revision,target_model,CASE WHEN n.attempt_id IS NULL THEN 'mock-local' ELSE target_profile||'-native' END,coalesce(n.native_id,target_binding),?,
                (SELECT revision+1 FROM session_access_versions WHERE session_id=handoff_attempts.session_id)
                FROM handoff_attempts LEFT JOIN native_transfers n USING(attempt_id) WHERE attempt_id=?")
                .bind(revision).bind(attempt).execute(&mut *tx).await?.rows_affected())?;
        }
        if state != "failed" {
            block(&mut tx, &id, now).await?;
        }
        tx.commit()
            .await
            .map_err(|e| Failure::Commit(Box::new(e)))?;
        Ok(())
    }
}
