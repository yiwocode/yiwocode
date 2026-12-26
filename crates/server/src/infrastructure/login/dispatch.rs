//! Only commands with an original grant can enter the dispatcher. Normal
//! access-token rotation does not revoke a live background device family.

pub(super) mod coding;
pub(super) mod follow_up;
pub(super) mod interactions;
mod playback;
pub(super) use playback::command_text;
#[cfg(all(feature = "rpi-acceptance", target_os = "linux"))]
pub(super) mod probe;
mod queued;
mod restart;

use super::{Store, account, membership, step_up::one, writers};
use crate::application::login::{
    Clock, Failure,
    dispatch::{DispatchClaim, DispatchStore},
    projects::{Error, ProjectResult},
};
use crate::domain::{
    authorization::{ProjectId, SessionId},
    login::Exposure,
    profiles::{Launch, Overrides, Profile},
};
use sqlx::{Connection, Row, Sqlite, SqliteConnection, Transaction};

pub(super) fn projection(
    row: &sqlx::sqlite::SqliteRow,
) -> ProjectResult<Option<crate::application::login::dispatch::Attempt>> {
    let Some(id) = row.try_get::<Option<String>, _>("attempt_id")? else {
        return Ok(None);
    };
    let state: String = row.try_get("dispatch_state")?;
    if !matches!(
        state.as_str(),
        "attempting" | "dispatched" | "unknown" | "closed" | "completed" | "failed" | "cancelled"
    ) {
        return Err(Failure::InvalidState.into());
    }
    Ok(Some(crate::application::login::dispatch::Attempt {
        id,
        state,
        turn: row.try_get("turn_id")?,
        binding: row.try_get("binding_id")?,
        operation: row.try_get("operation")?,
    }))
}

struct Job {
    command: String,
    session: SessionId,
    login: Vec<u8>,
}

async fn authorized(
    db: &mut SqliteConnection,
    job: &Job,
    now: i64,
    exposure: Exposure,
    fixture: Option<crate::domain::profiles::Fixture>,
) -> ProjectResult<Option<Launch>> {
    let Some(row)=sqlx::query("SELECT c.user_id,f.credential_version,f.admin,f.has_factor,w.project_id,w.workspace_id,
        b.profile_id,b.profile_revision,b.model,t.model AS effective_model,t.reasoning
        FROM commands c JOIN dispatch_grants g USING(command_id)
        LEFT JOIN turn_parameters t ON t.command_id=c.command_id
        JOIN sessions s ON s.session_id=c.session_id AND s.owner_id=c.user_id
        JOIN workspaces w ON w.workspace_id=s.workspace_id
        JOIN active_bindings b ON b.binding_id=c.binding_id AND b.session_id=c.session_id
        JOIN device_families f ON f.login_id=c.login_id AND f.user_id=c.user_id AND f.server_id=c.server_id
        AND f.device_id=c.device_id AND f.client=c.client
        WHERE c.command_id=? AND c.session_id=? AND c.login_id=? AND c.operation IN ('turn.start','queue.add','queue.update')
        AND c.server_id=(SELECT server_id FROM server_meta WHERE singleton=1)
        AND f.revoked_at IS NULL AND f.created_at<=? AND f.expires_at>? AND c.recorded_at<=?
        AND ((b.namespace='mock-local' AND (b.profile_id='mock' OR b.profile_id GLOB 'mock-*')) OR
            (b.profile_id='rpi-probe' AND b.namespace='rpi-isolated'))
        AND b.native_id=CASE b.since_revision WHEN 1 THEN c.session_id ELSE b.binding_id END
        AND NOT EXISTS(SELECT 1 FROM archived_sessions a WHERE a.session_id=s.session_id)
        AND NOT EXISTS(SELECT 1 FROM membership_audit a WHERE a.project_id=w.project_id
          AND a.target_id=c.user_id AND a.acl_revision>g.acl_revision
          AND (a.action='project.revoke' OR a.scope IN ('view','gitWrite')))")
        .bind(&job.command).bind(job.session.encode()).bind(&job.login).bind(now).bind(now).bind(now)
        .fetch_optional(&mut *db).await? else {return Ok(None)};
    let user: &str = row.try_get("user_id")?;
    let Some(role) = device_role(db, &row, now, exposure).await? else {
        return Ok(None);
    };
    let project = ProjectId::decode(row.try_get("project_id")?).ok_or(Failure::InvalidState)?;
    let workspace = match membership::workspace(db, user, role, project).await {
        Ok(workspace) => workspace,
        Err(Error::Missing | Error::Forbidden) => return Ok(None),
        Err(error) => return Err(error),
    };
    if !workspace.execute || workspace.id != row.try_get::<&str, _>("workspace_id")? {
        return Ok(None);
    }
    let model: Option<&str> = row.try_get("effective_model")?;
    let reasoning: Option<&str> = row.try_get("reasoning")?;
    // The upgrade snapshots pending Mock commands. A missing snapshot after
    // migration must never silently change a queued invocation.
    if row.try_get::<&str, _>("profile_id")? != "rpi-probe"
        && (model.is_none() || reasoning.is_none())
    {
        return Err(Failure::InvalidState.into());
    }
    let settings = Overrides::parse(model, reasoning).ok_or(Failure::InvalidState)?;
    if let Some(launch) = super::profiles::pinned(db, project, &row).await? {
        return Ok(Some(launch.apply(settings)));
    }
    if row.try_get::<&str, _>("profile_id")? != "mock" && settings != Overrides::default() {
        return Ok(None);
    }
    let allowed = row.try_get::<i64, _>("profile_revision")? == Profile::REVISION
        && workspace
            .catalog(role, fixture)?
            .find(row.try_get("profile_id")?, row.try_get("model")?)
            .is_some_and(|p| p.ready().is_ok());
    Ok(allowed.then_some(Launch::default().apply(settings)))
}

pub(super) async fn revalidate_edit(
    db: &mut SqliteConnection,
    session: SessionId,
    command: &str,
    now: i64,
    exposure: Exposure,
    parent: Option<&std::sync::Arc<crate::infrastructure::roots::Parent>>,
    native: bool,
) -> ProjectResult<()> {
    let login = sqlx::query_scalar("SELECT login_id FROM commands WHERE command_id=?")
        .bind(command)
        .fetch_one(&mut *db)
        .await?;
    let job = Job {
        command: command.into(),
        session,
        login,
    };
    if native {
        return coding::check_edit(db, &job, now, exposure, parent).await;
    }
    authorized(db, &job, now, exposure, None)
        .await?
        .ok_or(Error::Forbidden)?;
    Ok(())
}

// Within the same writer transaction, reserve room for accepted immediate
// turns and eligible queue heads before admitting another immediate request.
pub(super) async fn full(
    db: &mut SqliteConnection,
    limits: crate::MockLimits,
    admission: bool,
) -> ProjectResult<bool> {
    let used: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM outbox o JOIN commands c USING(command_id)
         JOIN active_bindings b ON b.binding_id=c.binding_id AND b.session_id=c.session_id
         WHERE b.namespace IN ('mock-local','codex-native','rpi-native','claude-native','pi-native','grok-native','agy-native','acp-native') AND c.operation NOT IN ('turn.follow_up','turn.steer') AND o.state IN ('claimed','attempting','dispatched')",
    )
    .fetch_one(&mut *db)
    .await?;
    // Both immediate acceptance and a later queued claim read policy
    // inside their writer transaction, including after a restart.
    let policy = super::settings::current(db).await?;
    let capacity = i64::from(limits.resolve(&policy).capacity());
    if !admission || used >= capacity {
        return Ok(used >= capacity);
    }
    let pending: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM (SELECT 1 FROM ready_dispatch
        WHERE namespace IN ('mock-local','codex-native','rpi-native','claude-native','pi-native','grok-native','agy-native','acp-native') LIMIT ?)",
    )
    .bind(capacity - used)
    .fetch_one(db)
    .await?;
    Ok(used + pending >= capacity)
}

enum Step {
    Claim,
    Attempt,
    Cancel,
    Requeue,
    Unknown { rate_limited: bool },
}

async fn transition(
    tx: &mut Transaction<'_, Sqlite>,
    job: &Job,
    step: Step,
    now: i64,
) -> ProjectResult<()> {
    let (stage, kind) = match step {
        Step::Claim => ("claimed", "dispatch.claimed"),
        Step::Attempt => ("attempting", "dispatch.attempting"),
        Step::Requeue => ("queued", "dispatch.requeued"),
        Step::Unknown { .. } => ("unknown", "dispatch.unknown"),
        Step::Cancel => ("cancelled", "turn.interrupted"),
    };
    one(sqlx::query("UPDATE outbox SET state=? WHERE command_id=?")
        .bind(stage)
        .bind(&job.command)
        .execute(&mut **tx)
        .await?
        .rows_affected())?;
    if queued::transition(tx, job, &step, stage, now).await? {
        return Ok(());
    }
    let changed = matches!(step, Step::Cancel | Step::Unknown { .. });
    if matches!(step, Step::Unknown { .. }) {
        interactions::invalidate(tx, &job.command, now).await?;
        follow_up::recover(tx, &job.command, now).await?;
        one(sqlx::query("UPDATE turns SET state='unknown' WHERE command_id=? AND state IN ('accepted','running','waiting_approval','waiting_input','cancelling')")
        .bind(&job.command).execute(&mut **tx).await?.rows_affected())?;
    }
    if matches!(step, Step::Cancel) {
        one(sqlx::query(
            "UPDATE turns SET state='interrupted' WHERE command_id=? AND state='accepted'",
        )
        .bind(&job.command)
        .execute(&mut **tx)
        .await?
        .rows_affected())?;
    }
    let (seq, revision): (i64, i64) = sqlx::query_as(
        "UPDATE sessions SET last_seq=last_seq+1,revision=revision+?
        WHERE session_id=? RETURNING last_seq,revision",
    )
    .bind(i64::from(changed))
    .bind(job.session.encode())
    .fetch_one(&mut **tx)
    .await?;
    let payload = if matches!(step, Step::Unknown { rate_limited: true }) {
        serde_json::json!({"revision":revision,"rateLimited":true})
    } else {
        serde_json::json!({"revision":revision})
    };
    one(sqlx::query(
        "INSERT INTO events(session_id,seq,command_id,turn_id,recorded_at,kind,revision,payload)
            SELECT session_id,?,command_id,turn_id,?,?,?,? FROM commands WHERE command_id=?",
    )
    .bind(seq)
    .bind(now)
    .bind(kind)
    .bind(revision)
    .bind(payload.to_string())
    .bind(&job.command)
    .execute(&mut **tx)
    .await?
    .rows_affected())?;
    sqlx::query("INSERT INTO dispatch_audit(command_id,seq,state,recorded_at) VALUES(?,?,?,?)")
        .bind(&job.command)
        .bind(seq)
        .bind(stage)
        .bind(now)
        .execute(&mut **tx)
        .await?;
    Ok(())
}

async fn commit(tx: Transaction<'_, Sqlite>) -> ProjectResult<()> {
    tx.commit().await.map_err(super::commit_failure)?;
    Ok(())
}

impl DispatchStore for Store {
    async fn recover_mock(
        &mut self,
        clock: &Clock,
    ) -> ProjectResult<Option<crate::domain::settings::Value>> {
        restart::recover(&mut self.0, clock).await
    }

    async fn claim_turn(
        &mut self,
        session: SessionId,
        limits: crate::MockLimits,
        clock: &Clock,
    ) -> ProjectResult<DispatchClaim> {
        let exposure = self.exposure();
        let mut tx = self.0.begin_with("BEGIN IMMEDIATE").await?;
        let (command, login, namespace, binding): (String, Vec<u8>, String, String) =
            sqlx::query_as(
                "SELECT d.command_id,d.login_id,d.namespace,c.binding_id FROM ready_dispatch d
             JOIN commands c USING(command_id,session_id) WHERE d.session_id=? LIMIT 1",
            )
            .bind(session.encode())
            .fetch_optional(&mut *tx)
            .await?
            .ok_or(Error::Conflict)?;
        let job = Job {
            command,
            session,
            login,
        };
        let now = clock()?;
        let Some(launch) = authorized(&mut tx, &job, now, exposure, self.3).await? else {
            transition(&mut tx, &job, Step::Cancel, now).await?;
            commit(tx).await?;
            return Err(Error::Forbidden);
        };
        if namespace == "mock-local"
            && (self.4.slots_full(&mut tx, limits, false, false).await?
                || full(&mut tx, limits, false).await?)
        {
            return Err(Error::Busy);
        }
        let writer = writers::reserve(&mut tx, session, job.login.clone()).await?;
        sqlx::query(
            "INSERT INTO dispatch_claims(command_id,generation,holder,claimed_at) VALUES(?,?,?,?)",
        )
        .bind(&job.command)
        .bind(writer.generation)
        .bind(writer.holder.as_slice())
        .bind(now)
        .execute(&mut *tx)
        .await?;
        transition(&mut tx, &job, Step::Claim, now).await?;
        commit(tx).await?;
        Ok(DispatchClaim {
            disconnected: false,
            binding,
            launch,
            writer,
            command: job.command,
        })
    }

    async fn attempt(&mut self, claim: &DispatchClaim, clock: &Clock) -> ProjectResult<()> {
        let exposure = self.exposure();
        let mut tx = self.0.begin_with("BEGIN IMMEDIATE").await?;
        let lease = &claim.writer;
        let job = Job {
            command: claim.command.clone(),
            session: lease.session,
            login: lease.login.clone(),
        };
        let matches:bool=sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM dispatch_claims d
            JOIN commands c USING(command_id) LEFT JOIN turns t USING(command_id) JOIN outbox o USING(command_id)
            LEFT JOIN queue_entries q ON q.command_id=c.command_id AND q.session_id=c.session_id AND q.entry_id=c.turn_id
            JOIN active_bindings b ON b.binding_id=c.binding_id AND b.session_id=c.session_id
            JOIN native_leases n ON n.binding_id=b.binding_id AND n.namespace=b.namespace AND n.native_id=b.native_id
            AND n.generation=d.generation AND n.holder=d.holder
            WHERE d.command_id=? AND d.generation=? AND d.holder=? AND c.session_id=? AND c.login_id=?
            AND o.state='claimed' AND ((t.state='accepted' AND t.session_id=c.session_id AND t.turn_id=c.turn_id AND c.operation='turn.start')
            OR (q.entry_id IS NOT NULL AND c.operation IN ('queue.add','queue.update')
                AND NOT EXISTS(SELECT 1 FROM turns busy WHERE busy.session_id=c.session_id
                    AND busy.state NOT IN ('completed','interrupted','failed','closed'))))
            AND NOT EXISTS(SELECT 1 FROM dispatch_attempts a WHERE a.command_id=d.command_id))")
            .bind(&job.command).bind(lease.generation).bind(lease.holder.as_slice()).bind(job.session.encode()).bind(&job.login)
            .fetch_one(&mut *tx).await?;
        if !matches {
            return Err(Error::Conflict);
        }
        let now = clock()?;
        if authorized(&mut tx, &job, now, exposure, self.3).await? != Some(claim.launch) {
            transition(&mut tx, &job, Step::Cancel, now).await?;
            one(sqlx::query("UPDATE native_leases SET binding_id=NULL,holder=NULL WHERE generation=? AND holder=?
                 AND binding_id=(SELECT binding_id FROM commands WHERE command_id=?)")
                .bind(lease.generation).bind(lease.holder.as_slice()).bind(&job.command).execute(&mut *tx).await?.rows_affected())?;
            commit(tx).await?;
            return Err(Error::Forbidden);
        }
        sqlx::query(
            "INSERT INTO dispatch_attempts(command_id,generation,attempt_id,attempted_at)
            VALUES(?,?,lower(hex(randomblob(16))),?)",
        )
        .bind(&job.command)
        .bind(lease.generation)
        .bind(now)
        .execute(&mut *tx)
        .await?;
        transition(&mut tx, &job, Step::Attempt, now).await?;
        commit(tx).await
    }
}

async fn device_role(
    db: &mut SqliteConnection,
    row: &sqlx::sqlite::SqliteRow,
    now: i64,
    exposure: Exposure,
) -> ProjectResult<Option<crate::domain::authorization::Role>> {
    let user: &str = row.try_get("user_id")?;
    let Some(identity) = account(&mut *db, None, Some(user)).await? else {
        return Ok(None);
    };
    let role = identity.policy.role;
    if identity.version != row.try_get::<i64, _>("credential_version")?
        || role.is_admin() != row.try_get::<bool, _>("admin")?
        || identity.policy.has_factor != row.try_get::<bool, _>("has_factor")?
        || !identity.policy.permits_device(now, exposure)
    {
        return Ok(None);
    }
    Ok(Some(role))
}
