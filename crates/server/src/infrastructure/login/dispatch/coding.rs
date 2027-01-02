//! Native scheduling shares the service authority fence with revocations.
//! Preparation and reads yield immediately. Only bounded writes retain the
//! fence after committing an attempt. Unknown delivery is never retried.
mod agy;
mod events;
mod grok;
use crate::infrastructure::login::coding::grok as forks;
mod history;
mod pi;
mod residents;
use super::{
    Clock, Failure, Job, ProjectResult, SessionId, Step, Store, commit, device_role, full,
    interactions, one, playback, transition, writers,
};
use crate::{
    application::login::{playback::Reply, projects::Error, writers::WriterLease},
    domain::authorization::ProjectId,
    infrastructure::{
        codex::live::Live as Codex,
        coding::{Delivery, Event, Input, Live},
        login::{coding::native_error, locations},
        rpi::live::Live as Rpi,
    },
};
use futures_util::FutureExt;
use sqlx::{Connection, Row, Sqlite, SqliteConnection, Transaction};
use std::{
    future::Future,
    path::PathBuf,
    pin::Pin,
    time::{Duration, Instant},
};
use zeroize::Zeroizing;

type Checked = (Delivery, String);
type Ready = (Live, Option<Checked>);
type Task = Pin<Box<dyn Future<Output = ProjectResult<Ready>> + Send>>;
enum Pending {
    Receiver(Task),
    Resident(Pin<Box<dyn Future<Output = ProjectResult<()>> + Send>>),
}

type Scope = crate::domain::login::Exposure;
type Root = std::sync::Arc<crate::infrastructure::roots::Parent>;

#[derive(PartialEq, Eq)]
struct Target {
    grok_parent: forks::Parent,
    session_choice: bool,
    compact: bool,
    output: Option<yiwocode_protocol::native::turn::Choice>,
    subagent: bool,
    profile_revision: i64,
    storage: SessionId,
    thread: String,
    namespace: String,
    resource: Option<yiwocode_protocol::native::resource::Resource>,
    turn_model: Option<String>,
    model: String,
    effort: String,
    directory: PathBuf,
    turn: String,
}

impl Target {
    // Model overrides do not change the binding. Exact consent must still
    // identify who receives the result, even when the tool args are identical.
    fn action_fingerprint(&self, operation: &[u8; 32]) -> Option<[u8; 32]> {
        use sha2::{Digest, Sha256};
        if self.subagent || self.resource.is_some() {
            return None;
        }
        let recipient = self.turn_model.as_ref().unwrap_or(&self.model);
        Some(
            Sha256::new()
                .chain_update(operation)
                .chain_update(recipient.as_bytes())
                .finalize()
                .into(),
        )
    }
}

pub(in crate::infrastructure::login) struct Preparing {
    job: Job,
    target: Target,
    pending: Pending,
    opening: bool,
}

pub(in crate::infrastructure::login) struct Running {
    job: Job,
    target: Target,
    lease: WriterLease,
    process: Live,
    native: Option<String>,
    decision: Option<(u64, bool)>,
    permitted_tool: Option<u64>,
    checking: Option<Pin<Box<dyn Future<Output = bool> + Send + Sync>>>,
    touched: Instant,
    stopping: Option<Instant>,
    text: bool,
    live_input: u8,
    thinking: crate::domain::display::thinking::Thinking,
}

pub(super) async fn check_edit(
    db: &mut SqliteConnection,
    job: &Job,
    now: i64,
    scope: Scope,
    parent: Option<&Root>,
) -> ProjectResult<()> {
    target(db, job, now, scope, parent)
        .await?
        .ok_or(Error::Forbidden)?;
    Ok(())
}

async fn target(
    db: &mut SqliteConnection,
    job: &Job,
    now: i64,
    scope: Scope,
    parent: Option<&Root>,
) -> ProjectResult<Option<Target>> {
    let Some(parent) = parent else {
        return Ok(None);
    };
    let Some(row)=sqlx::query("SELECT b.binding_id,c.user_id,f.credential_version,f.admin,f.has_factor,w.project_id,w.workspace_id,
        cs.selected_model IS NOT NULL AS session_choice,cs.service_revision AS profile_revision,coalesce(cs.selected_model,b.model) AS model,b.native_id,b.namespace,
        CASE WHEN b.namespace IN ('pi-native','rpi-native') AND c.operation='turn.start'
            THEN json_extract(CAST(c.canonical AS TEXT),'$.payload.overrides.resource') END AS resource,
        CASE WHEN b.namespace IN ('rpi-native','pi-native','codex-native') AND c.operation='turn.start'
            THEN json_extract(CAST(c.canonical AS TEXT),'$.payload.overrides.modelForTurn') END AS turn_model,
        CASE WHEN b.namespace IN ('claude-native','pi-native','rpi-native','codex-native') AND c.operation='turn.start'
            AND json_extract(CAST(c.canonical AS TEXT),'$.payload.content[0].type') IS 'native_command'
            AND json_extract(CAST(c.canonical AS TEXT),'$.payload.content[0].name') IS NOT 'compact'
            THEN json_extract(CAST(c.canonical AS TEXT),'$.payload.content[0]') END AS local_part,
        CASE WHEN b.namespace IN ('claude-native','pi-native','rpi-native','codex-native','grok-native') AND c.operation='turn.start' THEN
            json_extract(CAST(c.canonical AS TEXT),'$.payload.content[0].type') IS 'native_command'
            AND json_extract(CAST(c.canonical AS TEXT),'$.payload.content[0].name') IS 'compact'
            ELSE 0 END AS compact,
        CASE WHEN b.namespace IN ('claude-native','pi-native','rpi-native') AND c.operation='turn.start'
            THEN coalesce(json_extract(CAST(c.canonical AS TEXT),'$.payload.overrides.reasoning'),x.effort)
            ELSE coalesce(cs.selected_effort,x.effort) END AS effort,x.directory,p.root,p.root_identity,c.turn_id,
        CASE WHEN b.namespace IN ('pi-native','codex-native') AND c.operation='turn.start' THEN
          json_type(CAST(c.canonical AS TEXT),'$.payload.overrides.subagent') IS 'true'
        ELSE 0 END AS subagent,
        CASE WHEN b.namespace IN ('claude-native','agy-native','grok-native') AND c.operation='turn.start' THEN
          CASE WHEN json_type(CAST(c.canonical AS TEXT),'$.payload.overrides.reasoning') IS NULL THEN
              json_extract(CAST(c.canonical AS TEXT),'$.payload.overrides') END END AS output,
        EXISTS(SELECT 1 FROM history_imports h WHERE h.session_id=s.session_id) AS imported
        FROM commands c JOIN dispatch_grants g USING(command_id)
        JOIN sessions s ON s.session_id=c.session_id AND s.owner_id=c.user_id
        JOIN workspaces w ON w.workspace_id=s.workspace_id
        JOIN projects p ON p.project_id=w.project_id AND p.removed=0 AND p.parent_identity=?
        JOIN active_bindings b ON b.binding_id=c.binding_id AND b.session_id=c.session_id AND b.namespace=CASE b.profile_id WHEN 'rpi' THEN 'rpi-native' WHEN 'claude' THEN 'claude-native' WHEN 'pi' THEN 'pi-native' WHEN 'grok' THEN 'grok-native' WHEN 'agy' THEN 'agy-native' WHEN 'acp' THEN 'acp-native' ELSE 'codex-native' END
        JOIN coding_services cs ON cs.session_id=c.session_id
        JOIN active_coding x ON x.session_id=c.session_id AND x.owner_id=c.user_id AND x.workspace_id=w.workspace_id
         AND x.profile_id=b.profile_id AND x.profile_revision=b.profile_revision AND x.model=b.model
        JOIN device_families f ON f.login_id=c.login_id AND f.user_id=c.user_id AND f.server_id=c.server_id
         AND f.device_id=c.device_id AND f.client=c.client
        WHERE c.command_id=? AND c.session_id=? AND c.login_id=?
        AND ((c.operation='turn.start' AND EXISTS(SELECT 1 FROM turns t WHERE t.command_id=c.command_id
            AND t.session_id=c.session_id AND t.turn_id=c.turn_id))
          OR (c.operation IN ('queue.add','queue.update') AND EXISTS(SELECT 1 FROM queue_entries q
            WHERE q.command_id=c.command_id AND q.session_id=c.session_id AND q.entry_id=c.turn_id)))
        AND c.server_id=(SELECT server_id FROM server_meta WHERE singleton=1)
        AND f.revoked_at IS NULL AND f.created_at<=? AND f.expires_at>? AND c.recorded_at<=?
        AND NOT EXISTS(SELECT 1 FROM archived_sessions a WHERE a.session_id=s.session_id)
        AND NOT EXISTS(SELECT 1 FROM membership_audit a WHERE a.project_id=w.project_id
          AND a.target_id=c.user_id AND a.acl_revision>g.acl_revision
          AND (a.action='project.revoke' OR a.scope IN ('view','gitWrite') OR (w.is_default=0 AND a.scope='execute')))")
        .bind(&parent.identity).bind(&job.command).bind(job.session.encode()).bind(&job.login).bind(now).bind(now).bind(now)
        .fetch_optional(&mut *db).await? else {return Ok(None)};
    let Some(role) = device_role(db, &row, now, scope).await? else {
        return Ok(None);
    };
    let project = ProjectId::decode(row.try_get("project_id")?).ok_or(Failure::InvalidState)?;
    let access = match locations::selected(
        db,
        row.try_get("user_id")?,
        role,
        project,
        row.try_get("workspace_id")?,
    )
    .await
    {
        Ok(a) => a,
        Err(Error::Forbidden | Error::Missing) => return Ok(None),
        Err(e) => return Err(e),
    };
    if (row.try_get::<bool, _>("imported")? && (!access.owner || !role.is_admin()))
        || access.overlap
        || !access.execute
        || access.id != row.try_get::<&str, _>("workspace_id")?
    {
        return Ok(None);
    }
    let location = match locations::resolve(db, parent, &access.id).await {
        Ok(ws) => ws,
        Err(Error::Missing | Error::Worktree(_)) => return Ok(None),
        Err(error) => return Err(error),
    };
    if location.verify_checkout().is_err() {
        return Ok(None);
    }
    let Ok(directory) = parent.coding_path(&location.root, &location.identity) else {
        return Ok(None);
    };
    Ok(Some(Target {
        grok_parent: if row.try_get::<&str, _>("namespace")? == "grok-native" {
            forks::pending(db, row.try_get("binding_id")?).await?
        } else {
            forks::Parent::None
        },
        compact: row.try_get("compact")?,
        session_choice: row.try_get("session_choice")?,
        profile_revision: row.try_get("profile_revision")?,
        subagent: row.try_get("subagent")?,
        output: if let Some(encoded) = row.try_get::<Option<String>, _>("local_part")? {
            let part = serde_json::from_str(&encoded).map_err(|e| Failure::Storage(Box::new(e)))?;
            let op = yiwocode_protocol::native::local::Local::part(&part)
                .ok_or(Failure::InvalidState)?;
            Some(yiwocode_protocol::native::turn::Choice::Local(op))
        } else {
            row.try_get::<Option<String>, _>("output")?
                .map(|s| serde_json::from_str(&s).map_err(|_| Failure::InvalidState))
                .transpose()?
        },
        storage: SessionId::decode(row.try_get("directory")?).ok_or(Failure::InvalidState)?,
        thread: row.try_get("native_id")?,
        namespace: row.try_get("namespace")?,
        resource: row
            .try_get::<Option<String>, _>("resource")?
            .map(|s| serde_json::from_str(&s).map_err(|_| Failure::InvalidState))
            .transpose()?,
        turn_model: row.try_get("turn_model")?,
        model: row.try_get("model")?,
        effort: row.try_get("effort")?,
        directory,
        turn: row.try_get("turn_id")?,
    }))
}

pub(in crate::infrastructure::login) async fn poll(
    store: &mut Store,
    clock: &Clock,
    limits: crate::MockLimits,
) -> ProjectResult<(bool, bool)> {
    if !store.4.idle.is_empty() {
        let policy = super::super::settings::current(&mut store.0).await?;
        store.4.trim(&policy, limits);
    }
    let mut changed = false;
    for i in (0..store.4.active.len()).rev() {
        let mut running = store.4.active.swap_remove(i);
        let (visible, done) = running.advance(store, clock).await?;
        changed |= visible;
        if done {
            let recent = &mut store.4.recent_mcp;
            recent.retain(|(id, ..)| *id != running.job.session);
            if let Live::Rpi(peer) = &running.process
                && !peer.inventory().0.is_empty()
            {
                recent.truncate(31);
                recent.push_front((
                    running.job.session,
                    running.target.thread.clone(),
                    running.lease.generation,
                    peer.inventory().0.to_vec(),
                ));
            }
            let recent = &mut store.4.recent_thinking;
            recent.retain(|(id, _, _)| *id != running.job.session);
            recent.truncate(31);
            recent.push_front((
                running.job.session,
                running.job.command.clone(),
                std::mem::take(&mut running.thinking),
            ));
        }
        if !done {
            store.4.active.push(running);
        } else if let Live::Acp(live) = running.process
            && live.settled()
        {
            store.4.idle.push(super::super::coding::Resident {
                session: running.job.session,
                live: Live::Acp(live),
                since: Instant::now(),
            });
        }
    }
    if let Some(mut p) = store.4.pending.take() {
        // A preparation poll can start an operator-configured MCP process.
        // Drop the entire future if the queue head, authority, or capacity
        // changed since the previous poll, before allowing any more work.
        if p.target.namespace == "rpi-native" && !p.can_prepare_rpi(store, clock, limits).await? {
            return Ok((changed, true));
        }
        let ready = match &mut p.pending {
            Pending::Receiver(task) => task.as_mut().now_or_never().map(Some),
            Pending::Resident(task) => task
                .as_mut()
                .now_or_never()
                .map(|check| check.err().map(Err)),
        };
        if let Some(result) = ready {
            changed |= p.launch(store, clock, result, limits).await?;
        } else {
            store.4.pending = Some(p);
        }
    } else {
        changed |= schedule(store, clock, limits).await?;
    }
    Ok((
        changed,
        store.4.pending.is_some() || !store.4.active.is_empty(),
    ))
}

fn admitted(target: &Target, raw: &[u8]) -> ProjectResult<(bool, bool)> {
    if let Some(yiwocode_protocol::native::turn::Choice::Local(op)) = &target.output {
        let value: serde_json::Value =
            serde_json::from_slice(raw).map_err(|e| Failure::Storage(Box::new(e)))?;
        return Ok((
            false,
            ((target.namespace == "codex-native" && op.codex_local())
                || (target.namespace == "claude-native" && op.claude_local())
                || (target.namespace == "pi-native" && op.pi_local())
                || (target.namespace == "rpi-native" && op.rpi_local()))
                && value["type"] == "turn.start"
                && value["payload"] == op.payload(),
        ));
    }
    let extended = target.compact
        || matches!(
            target.namespace.as_str(),
            "codex-native" | "claude-native" | "pi-native" | "rpi-native"
        ) && super::super::composer::extended(raw)?;
    let allowed = if extended {
        match super::super::composer::action(&target.namespace, raw) {
            Ok(_) => true,
            Err(Error::Invalid) => false,
            Err(e) => return Err(e),
        }
    } else {
        let draft = playback::command_text(raw)?;
        if target.subagent {
            yiwocode_protocol::native::slash::delegation(&draft)
        } else {
            super::super::commands::ordinary(&target.namespace, &draft).is_some()
        }
    };
    Ok((extended, allowed))
}

async fn schedule(
    store: &mut Store,
    clock: &Clock,
    limits: crate::MockLimits,
) -> ProjectResult<bool> {
    let acp_only = store
        .4
        .slots_full(&mut store.0, limits, false, false)
        .await?;
    let Some((id,command,login))=sqlx::query_as::<_,(String,String,Vec<u8>)>(
        "SELECT session_id,command_id,login_id FROM ready_dispatch WHERE namespace IN ('codex-native','rpi-native','claude-native','pi-native','grok-native','agy-native','acp-native') AND (NOT ? OR namespace='acp-native') ORDER BY arrival LIMIT 1").bind(acp_only)
        .fetch_optional(&mut store.0).await? else {return Ok(false)};
    let session = SessionId::decode(&id).ok_or(Failure::InvalidState)?;
    let job = Job {
        session,
        command,
        login,
    };
    let scope = store.exposure();
    let mut tx = store.0.begin().await?;
    let now = clock()?;
    let target = target(&mut tx, &job, now, scope, store.2.as_ref()).await?;
    if target.as_ref().is_some_and(|t| {
        matches!(
            t.namespace.as_str(),
            "grok-native" | "agy-native" | "pi-native" | "rpi-native"
        )
    }) && full(&mut tx, limits, false).await?
    {
        tx.rollback().await?;
        return Ok(false);
    }
    // A legacy draft must pass before spawning even a preparation process.
    // Route refusals through launch's fenced queue hold or terminal receipt.
    let mut resource_draft = None;
    if let Some(current) = &target {
        let raw: Vec<u8> = sqlx::query_scalar(
            "SELECT canonical FROM commands WHERE command_id=? AND session_id=?",
        )
        .bind(&job.command)
        .bind(&id)
        .fetch_one(&mut *tx)
        .await?;
        let raw = Zeroizing::new(raw);
        if !admitted(current, &raw)?.1 {
            tx.rollback().await?;
            store.4.pending = Some(Preparing {
                job,
                target: target.ok_or(Failure::InvalidState)?,
                pending: Pending::Receiver(Box::pin(async { Err(Error::Unsupported) })),
                opening: false,
            });
            return Ok(false);
        }
        if current.resource.is_some() {
            resource_draft = Some(playback::command_text(&raw)?);
        }
    }
    tx.rollback().await?;
    let Some(target) = target else {
        let mut tx = store.0.begin_with("BEGIN IMMEDIATE").await?;
        transition(&mut tx, &job, Step::Cancel, now).await?;
        commit(tx).await?;
        return Ok(true);
    };
    // A resident stays in the pool until the command is still current
    // under the final authorization check, including after a queue edit.
    if target.namespace == "acp-native" {
        let revision = target.profile_revision;
        store.4.pending = Some(Preparing {
            job,
            target,
            pending: Pending::Resident(Box::pin(async move {
                crate::infrastructure::acp::live::Live::verify_profile(revision)
                    .await
                    .map_err(native_error)
            })),
            opening: false,
        });
        return Ok(false);
    }
    let (pending, opening): (Task, bool) = if target.namespace == "pi-native" {
        (pi::prepare(store, &target, resource_draft).await?, false)
    } else if target.namespace == "grok-native" {
        (grok::prepare(store, &target, &job.command).await?, false)
    } else if target.namespace == "agy-native" {
        (agy::prepare(store, &target, session).await?, false)
    } else if target.namespace == "claude-native" {
        let workspace = target.directory.clone();
        let workspace_id: String =
            sqlx::query_scalar("SELECT workspace_id FROM sessions WHERE session_id=?")
                .bind(session.encode())
                .fetch_one(&mut store.0)
                .await?;
        let reader = locations::resolve(
            &mut store.0,
            store.2.as_ref().ok_or(Error::Missing)?,
            &workspace_id,
        )
        .await?;
        let thread = target.thread.clone();
        let resume=sqlx::query_scalar::<_,bool>("SELECT EXISTS(SELECT 1 FROM active_bindings b WHERE b.session_id=? AND (b.since_revision>1 OR EXISTS(SELECT 1 FROM history_imports i WHERE i.session_id=b.session_id) OR EXISTS(SELECT 1 FROM claude_forks f WHERE f.session_id=b.session_id AND f.cleared=1) OR EXISTS(SELECT 1 FROM commands c JOIN dispatch_attempts a USING(command_id) WHERE c.binding_id=b.binding_id AND c.operation IN ('turn.start','queue.add','queue.update'))))")
            .bind(session.encode()).fetch_one(&mut store.0).await?;
        let compact = target.compact;
        let output = target.output.clone();
        let prior_read = if matches!(
            output,
            Some(yiwocode_protocol::native::turn::Choice::ReadState(_))
        ) {
            super::super::coding::forks::verified_read(&mut store.0, session).await?
        } else {
            None
        };
        let restore = if matches!(
            output,
            Some(yiwocode_protocol::native::turn::Choice::RewindFiles(_))
        ) {
            super::super::coding::forks::restore(&mut store.0, session).await?
        } else {
            None
        };
        let parent = store.2.as_ref().ok_or(Error::Missing)?;
        let fork = super::super::coding::forks::pending(&mut store.0, session, resume).await?;
        let custody =
            super::super::imports::native::custody(&mut store.0, parent, &workspace, &thread)
                .await?;
        let model = target.model.clone();
        let effort = target.effort.clone();
        (
            Box::pin(async move {
                use crate::infrastructure::claude::live::{Live as Claude, Purpose};
                let live = Claude::open(
                    workspace,
                    &thread,
                    if compact && resume {
                        Purpose::Compact
                    } else {
                        Purpose::Conversation { resume }
                    },
                    crate::infrastructure::claude::live::Options {
                        custody,
                        fork,
                        output,
                        prior_read,
                        restore,
                    },
                    &model,
                    &effort,
                    Some(reader),
                )
                .await
                .map_err(native_error)?;
                Ok((Live::Claude(Box::new(live)), None))
            }),
            false,
        )
    } else if target.namespace == "rpi-native" {
        let workspace_id: String =
            sqlx::query_scalar("SELECT workspace_id FROM sessions WHERE session_id=?")
                .bind(session.encode())
                .fetch_one(&mut store.0)
                .await?;
        let reader = locations::resolve(
            &mut store.0,
            store.2.as_ref().ok_or(Error::Missing)?,
            &workspace_id,
        )
        .await?;
        let dir = store
            .2
            .as_deref()
            .ok_or(Failure::InvalidState)?
            .rpi_sessions(target.storage);
        let handoff = history::handoff(&mut store.0, session).await?;
        let selected = target.resource.clone();
        let service = target.profile_revision;
        let action = target.output.clone();
        let compact = target.compact;
        let host = store.2.clone().ok_or(Failure::InvalidState)?;
        let prior = history::expected(&mut store.0, session).await?;
        let (workspace, model, effort, thread) = (
            target.directory.clone(),
            target.turn_model.as_ref().unwrap_or(&target.model).clone(),
            target.effort.clone(),
            target.thread.clone(),
        );
        (
            Box::pin(async move {
                let prior = prior.ok_or(Error::Conflict)?;
                let mut writer = None;
                let mut dir = dir;
                if let Some(grant) = handoff {
                    let cwd = workspace.clone();
                    let native = thread.clone();
                    let history = tokio::task::spawn_blocking(move || {
                        grant.acquire(host.history_root(), cwd, &native)
                    })
                    .await
                    .map_err(native_error)??;
                    writer = Some(history.writer);
                    dir = history.directory;
                }
                let mut live = Rpi::open(
                    &workspace,
                    &dir,
                    &model,
                    &effort,
                    service,
                    Some((&thread, &prior)),
                    match (writer, selected) {
                        (None, None) => None,
                        (Some(file), None) => {
                            Some(crate::infrastructure::rpi::live::Source::Import(file))
                        }
                        (None, Some(entry)) => {
                            Some(crate::infrastructure::rpi::live::Source::Prompt(entry))
                        }
                        _ => return Err(Error::Unsupported),
                    },
                )
                .await
                .map_err(native_error)?;
                live.prepare(action, compact, &workspace)
                    .map_err(native_error)?;
                live.bind(reader);
                Ok((Live::Rpi(Box::new(live)), None))
            }),
            false,
        )
    } else if !target.subagent
        && let Some(index) = store.4.idle.iter().position(|r| r.session == session)
    {
        let live = store.4.idle.swap_remove(index).live;
        (
            Box::pin(async move {
                if !matches!(live, Live::Codex(_)) {
                    return Err(Error::Conflict);
                }
                Ok((live, None))
            }),
            false,
        )
    } else {
        let service = target.profile_revision;
        let delegate = target.subagent;
        if delegate {
            store.4.idle.retain(|r| r.session != session);
        }
        (
            Box::pin(async move {
                Ok((
                    Live::Codex(Box::new(
                        Codex::prepare_turn(service, delegate)
                            .await
                            .map_err(native_error)?,
                    )),
                    None,
                ))
            }),
            true,
        )
    };
    store.4.pending = Some(Preparing {
        job,
        target,
        pending: Pending::Receiver(pending),
        opening,
    });
    Ok(false)
}

impl Preparing {
    async fn can_prepare_rpi(
        &self,
        store: &mut Store,
        clock: &Clock,
        limits: crate::MockLimits,
    ) -> ProjectResult<bool> {
        let scope = store.exposure();
        let mut tx = store.0.begin().await?;
        let ready:bool=sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM ready_dispatch WHERE session_id=? AND command_id=? AND namespace='rpi-native')")
            .bind(self.job.session.encode()).bind(&self.job.command).fetch_one(&mut *tx).await?;
        let allowed = ready
            && !full(&mut tx, limits, false).await?
            && !store.4.slots_full(&mut tx, limits, false, false).await?
            && target(&mut tx, &self.job, clock()?, scope, store.2.as_ref())
                .await?
                .as_ref()
                == Some(&self.target);
        tx.rollback().await?;
        Ok(allowed)
    }

    async fn launch(
        mut self,
        store: &mut Store,
        clock: &Clock,
        result: Option<ProjectResult<Ready>>,
        limits: crate::MockLimits,
    ) -> ProjectResult<bool> {
        let resident = if result.is_none() {
            self.check_peer(store).await
        } else {
            None
        };
        let scope = store.exposure();
        let mut tx = store.0.begin_with("BEGIN IMMEDIATE").await?;
        let now = clock()?;
        let job = &self.job;
        let Some((raw, queued)) = sqlx::query_as::<_, (Vec<u8>, bool)>(
            "SELECT c.canonical,d.position IS NOT NULL FROM ready_dispatch d JOIN commands c USING(command_id,session_id)
            WHERE d.command_id=? AND d.session_id=? AND d.namespace IN ('codex-native','rpi-native','claude-native','pi-native','grok-native','agy-native','acp-native')",
        )
        .bind(&job.command)
        .bind(job.session.encode())
        .fetch_optional(&mut *tx)
        .await?
        else {
            return Ok(false);
        };
        let raw = Zeroizing::new(raw);
        let current = target(&mut tx, job, now, scope, store.2.as_ref()).await?;
        // A parent can advance during asynchronous preparation. Apply the
        // same failure or FIFO block as a stale parent at first admission.
        let stale = current
            .as_ref()
            .is_some_and(|t| t.grok_parent == forks::Parent::Stale);
        if stale {
            self.target.grok_parent = forks::Parent::Stale;
        }
        if current.as_ref() != Some(&self.target) {
            transition(&mut tx, job, Step::Cancel, now).await?;
            commit(tx).await?;
            return Ok(true);
        }
        // Old clients and persisted queue entries may predate slash routing.
        // Refuse before opening a thread, reserving a writer or starting an attempt.
        let (extended, allowed) = admitted(&self.target, &raw)?;
        let result = if stale || !allowed {
            Err(Error::Unsupported)
        } else if let Some(prepared) = result {
            prepared
        } else if let Some(index) = resident {
            if full(&mut tx, limits, false).await? {
                tx.rollback().await?;
                return Ok(false);
            }
            Ok((store.4.idle.remove(index).live, None))
        } else {
            Err(Error::Conflict)
        };
        let Ok((mut live, checked)) = result else {
            // The host refused setup before any prompt or attempt. A queued
            // command has no turn yet. Hold its FIFO successors as well.
            if queued {
                super::queued::block(&mut tx, job, now).await?;
                commit(tx).await?;
                return Ok(true);
            }
            let sid = job.session.encode();
            playback::Context::coding(&sid, &self.target.turn, &job.command, now)
                .project(
                    &mut tx,
                    crate::application::stream::StreamEvent::TurnFailed,
                    vec![],
                )
                .await?;
            commit(tx).await?;
            return Ok(true);
        };
        if self.opening {
            tx.rollback().await?;
            let Live::Codex(mut live) = live else {
                return Err(Failure::InvalidState.into());
            };
            let result = live
                .open(
                    &self.target.directory,
                    &self.target.model,
                    (!self.target.subagent).then_some(self.target.thread.as_str()),
                )
                .await;
            self.opening = false;
            self.pending = Pending::Receiver(Box::pin(async move {
                result.map_err(native_error)?;
                live.opened().await.map_err(native_error)?;
                Ok((Live::Codex(live), None))
            }));
            store.4.pending = Some(self);
            return Ok(false);
        }
        if resident.is_none() && store.4.slots_full(&mut tx, limits, false, false).await? {
            tx.rollback().await?;
            return Ok(false);
        }
        if resident.is_none() && full(&mut tx, limits, false).await? {
            if matches!(
                live,
                Live::Grok(_) | Live::Agy(_) | Live::Pi(_) | Live::Rpi(_) | Live::Claude(_)
            ) {
                // Never retain a preverified native login across a capacity wait.
                tx.rollback().await?;
                return Ok(false);
            }
            self.pending = Pending::Receiver(Box::pin(async move { Ok((live, None)) }));
            store.4.pending = Some(self);
            return Ok(false);
        }
        if extended && let Live::Rpi(peer) = &mut live {
            peer.require_history_seal();
        }
        let (delivery, effort) = if let Some(checked) = checked {
            checked
        } else if extended
            && matches!(
                live,
                Live::Claude(_) | Live::Pi(_) | Live::Rpi(_) | Live::Grok(_)
            )
        {
            let input =
                super::super::composer::prepare(&mut tx, job.session, store.2.as_ref(), &raw)
                    .await?;
            tx.rollback().await?;
            self.pending = Pending::Receiver(Box::pin(async move {
                Ok((live, Some(input.materialize().await?)))
            }));
            store.4.pending = Some(self);
            return Ok(false);
        } else if matches!(live, Live::Codex(_)) {
            // Reassemble after receiver startup. A refusal before the claim
            // can restore the draft. Check the grant again on the next poll.
            let input = if extended {
                Some(
                    super::super::composer::prepare(&mut tx, job.session, store.2.as_ref(), &raw)
                        .await?,
                )
            } else {
                None
            };
            tx.rollback().await?;
            let service = self.target.profile_revision;
            let model = self.target.model.clone();
            let delegate = self.target.subagent;
            let session_choice = self.target.session_choice;
            let effort = self.target.effort.clone();
            let local = match &self.target.output {
                Some(yiwocode_protocol::native::turn::Choice::Local(
                    yiwocode_protocol::native::local::Local::Codex(argument),
                )) => Some(Delivery::Codex {
                    argument: argument.clone(),
                    operation: format!("rpc-{}", self.target.turn),
                }),
                None => None,
                _ => return Err(Failure::InvalidState.into()),
            };
            self.pending = Pending::Receiver(Box::pin(async move {
                let checked = if let Some(local) = local {
                    super::super::composer::verify_model(
                        &model,
                        &effort,
                        false,
                        service,
                        session_choice,
                    )
                    .await?;
                    (local, effort)
                } else if let Some(input) = input {
                    input.materialize().await?
                } else {
                    super::super::composer::verify_model(
                        &model,
                        &effort,
                        false,
                        service,
                        session_choice,
                    )
                    .await?;
                    let text = playback::command_text(&raw)?;
                    let literal = if delegate {
                        let task = text.strip_prefix("/subagent ").ok_or(Error::Invalid)?;
                        std::borrow::Cow::Owned(format!(
                            "Use one native subagent with the current model and no forked context to complete this task. Wait for the result and report it. Task:\n{task}"
                        ))
                    } else {
                        super::super::commands::ordinary("codex-native", &text)
                            .ok_or(Error::Unsupported)?
                    };
                    (
                        Delivery::Message(vec![Input::Text(Zeroizing::new(literal.into_owned()))]),
                        effort,
                    )
                };
                Ok((live, Some(checked)))
            }));
            store.4.pending = Some(self);
            return Ok(false);
        } else {
            let mut text = playback::command_text(&raw)?;
            if !self.target.subagent
                && let Some(std::borrow::Cow::Owned(literal)) =
                    super::super::commands::ordinary(&self.target.namespace, &text)
            {
                text = Zeroizing::new(literal);
            }
            (
                Delivery::Message(vec![Input::Text(text)]),
                self.target.effort.clone(),
            )
        };
        if self.target.namespace == "claude-native" && effort != self.target.effort {
            return Err(Failure::InvalidState.into());
        }
        if let Live::Codex(peer) = &mut live
            && let Some(model) = &self.target.turn_model
        {
            peer.select_model(model).map_err(native_error)?;
        }
        if let Live::Rpi(peer) = &mut live
            && let Err(err) = peer.stage_prompt(&delivery)
        {
            tx.rollback().await?;
            self.pending = Pending::Receiver(Box::pin(async move { Err(native_error(err)) }));
            store.4.pending = Some(self);
            return Ok(false);
        }
        let lease = match writers::reserve(&mut tx, job.session, job.login.clone()).await {
            Ok(lease) => lease,
            Err(Error::Conflict) => {
                if resident.is_some() {
                    store.4.idle.push(super::super::coding::Resident {
                        session: job.session,
                        live,
                        since: Instant::now(),
                    });
                }
                transition(&mut tx, job, Step::Cancel, now).await?;
                commit(tx).await?;
                return Ok(true);
            }
            Err(e) => return Err(e),
        };
        if let Live::Pi(peer) = &live
            && peer.generation != lease.generation
        {
            tx.rollback().await?;
            return Ok(false);
        }
        if let Live::Grok(peer) = &live
            && peer.generation != lease.generation
        {
            tx.rollback().await?;
            return Ok(false);
        }
        if let Live::Agy(peer) = &live
            && u64::try_from(lease.generation).ok() != Some(peer.generation())
        {
            tx.rollback().await?;
            return Ok(false);
        }
        sqlx::query(
            "INSERT INTO dispatch_claims(command_id,generation,holder,claimed_at) VALUES(?,?,?,?)",
        )
        .bind(&job.command)
        .bind(lease.generation)
        .bind(lease.holder.as_slice())
        .bind(now)
        .execute(&mut *tx)
        .await?;
        transition(&mut tx, job, Step::Claim, now).await?;
        let attempt: String = sqlx::query_scalar(
            "INSERT INTO dispatch_attempts(command_id,generation,attempt_id,attempted_at)
            VALUES(?,?,lower(hex(randomblob(16))),?) RETURNING attempt_id",
        )
        .bind(&job.command)
        .bind(lease.generation)
        .bind(now)
        .fetch_one(&mut *tx)
        .await?;
        transition(&mut tx, job, Step::Attempt, now).await?;
        commit(tx).await?;
        if let Live::Rpi(peer) = &mut live {
            peer.enable_queue(lease.generation);
        }
        let sent = live
            .start(&delivery, &effort, &self.target.turn, &attempt)
            .await;
        let running = Running {
            job: self.job,
            target: self.target,
            lease,
            process: live,
            native: None,
            decision: None,
            permitted_tool: None,
            checking: None,
            touched: Instant::now(),
            stopping: None,
            text: false,
            live_input: 0,
            thinking: Default::default(),
        };
        if sent.is_err() {
            running.unknown(store, clock).await?;
        } else {
            store.4.active.push(running);
        }
        Ok(true)
    }
}

impl Running {
    pub(in crate::infrastructure::login) fn agy_tools(
        &self,
        session: SessionId,
        native: &str,
        generation: i64,
    ) -> Option<Vec<&'static str>> {
        if self.job.session == session
            && self.target.thread == native
            && self.lease.generation == generation
            && self.stopping.is_none()
            && let Live::Agy(peer) = &self.process
        {
            return Some(peer.inventory());
        }
        None
    }

    pub(in crate::infrastructure::login) fn pending_codex(
        &self,
        session: SessionId,
        native: &str,
        generation: i64,
    ) -> Option<&'static str> {
        if self.job.session == session
            && self.target.thread == native
            && self.lease.generation == generation
            && self.stopping.is_none()
            && let Some((key, false)) = self.decision
            && let Live::Codex(peer) = &self.process
        {
            return peer.pending_feature(key);
        }
        None
    }

    pub(in crate::infrastructure::login) fn observed_mcp(
        &self,
        session: SessionId,
        native: &str,
        generation: i64,
    ) -> Option<(Vec<String>, bool)> {
        if self.job.session == session
            && self.target.thread == native
            && self.lease.generation == generation
            && self.stopping.is_none()
            && let Live::Rpi(peer) = &self.process
        {
            let (names, pending) = peer.inventory();
            return Some((names.to_vec(), pending));
        }
        None
    }

    pub(in crate::infrastructure::login) fn thinking(
        &self,
        command: &str,
    ) -> Option<&crate::domain::display::thinking::Thinking> {
        (self.job.command == command).then_some(&self.thinking)
    }

    pub(in crate::infrastructure::login) fn reading(
        &self,
        command: &str,
    ) -> Option<(u16, crate::application::login::replay::display::Reading)> {
        use crate::application::login::replay::display::Reading;
        if command != self.job.command || self.stopping.is_some() {
            return None;
        }
        match &self.process {
            Live::Codex(live) => live
                .window()
                .map(|(rev, tokens)| (rev, Reading::Window(tokens, live.live_usage()))),
            Live::Pi(live) => {
                let (rev, context) = live.reading();
                Some((
                    rev,
                    Reading::Context(context, live.display(&self.target.turn)),
                ))
            }
            Live::Acp(live) => {
                let (revision, context) = live.reading();
                Some((revision, Reading::Context(context?, Vec::new())))
            }
            Live::Agy(live) => {
                let (revision, step) = live.reading();
                Some((revision, Reading::Step(step)))
            }
            Live::Rpi(live) => live
                .reading(&self.target.turn)
                .map(|(rev, items)| (rev, Reading::Extensions(items))),
            Live::Grok(_) | Live::Claude(_) => None,
        }
    }

    async fn release(&self, tx: &mut Transaction<'_, Sqlite>) -> ProjectResult<()> {
        one(sqlx::query("UPDATE native_leases SET binding_id=NULL,holder=NULL WHERE namespace=?
            AND native_id=? AND generation=? AND holder=? AND binding_id=(SELECT binding_id FROM commands WHERE command_id=?)")
            .bind(&self.target.namespace).bind(&self.target.thread).bind(self.lease.generation).bind(self.lease.holder.as_slice()).bind(&self.job.command)
            .execute(&mut **tx).await?.rows_affected())?;
        Ok(())
    }

    async fn unknown(&self, store: &mut Store, clock: &Clock) -> ProjectResult<(bool, bool)> {
        let mut tx = store.0.begin_with("BEGIN IMMEDIATE").await?;
        self.release(&mut tx).await?;
        let rate_limited = matches!(&self.process,Live::Grok(peer) if peer.rate_limited());
        transition(&mut tx, &self.job, Step::Unknown { rate_limited }, clock()?).await?;
        commit(tx).await?;
        Ok((true, true))
    }

    fn optional_read(&self, key: u64) -> Option<&str> {
        match &self.process {
            Live::Pi(peer)
                if !self.target.subagent
                    && self.target.turn_model.is_none()
                    && self.target.resource.is_none() =>
            {
                peer.pending_read(key)
            }
            _ => None,
        }
    }

    async fn advance(&mut self, store: &mut Store, clock: &Clock) -> ProjectResult<(bool, bool)> {
        if (self.native.is_none() && self.touched.elapsed() > Duration::from_secs(15))
            || (self.decision.is_none_or(|(_, sent)| sent)
                && self.touched.elapsed() > Duration::from_secs(600))
            || self
                .stopping
                .is_some_and(|start| start.elapsed() > Duration::from_secs(15))
        {
            return self.unknown(store, clock).await;
        }
        // Poll the bounded workspace check outside SQL. Never retain a
        // transaction or block other sessions while waiting for the disk.
        let checked = if let Some(check) = &mut self.checking {
            let Some(valid) = check.as_mut().now_or_never() else {
                return Ok((false, false));
            };
            self.checking = None;
            Some(valid)
        } else {
            None
        };
        let scope = store.exposure();
        let mut tx = store.0.begin().await?;
        let now = clock()?;
        let state:String=sqlx::query_scalar("SELECT t.state FROM turns t JOIN outbox o USING(command_id)
            JOIN dispatch_attempts a USING(command_id) JOIN dispatch_claims d USING(command_id,generation)
            JOIN commands c USING(command_id) JOIN active_bindings b ON b.binding_id=c.binding_id AND b.session_id=t.session_id
            JOIN native_leases n ON n.native_id=b.native_id AND n.namespace=b.namespace AND n.binding_id=b.binding_id
             AND n.generation=d.generation AND n.holder=d.holder
            WHERE t.command_id=? AND t.turn_id=? AND t.session_id=? AND o.state='attempting' AND n.generation=? AND n.holder=?")
            .bind(&self.job.command).bind(&self.target.turn).bind(self.job.session.encode()).bind(self.lease.generation)
            .bind(self.lease.holder.as_slice()).fetch_one(&mut *tx).await?;
        let current = target(&mut tx, &self.job, now, scope, store.2.as_ref()).await?;
        let mut stop = state == "cancelling" || current.as_ref() != Some(&self.target);
        // Observe an already-buffered withdrawal or terminal result before
        // accepting the queued reply. A revocation has priority over both.
        let buffered = if !stop {
            self.process.next().now_or_never()
        } else {
            None
        };
        // The SDK must wait for permission to start the child inference.
        // Recheck the original login, binding, turn and lease above before
        // releasing the one-shot gate on this generation's private pipe.
        if matches!(buffered, Some(Ok(Event::ChildRequest))) {
            if state != "running"
                || self.stopping.is_some()
                || !self.target.subagent
                || self.native.is_none()
            {
                tx.rollback().await?;
                return self.unknown(store, clock).await;
            }
            commit(tx).await?;
            if let Live::Pi(peer) = &mut self.process
                && peer.grant_child().await.is_ok()
            {
                self.touched = Instant::now();
                return Ok((true, false));
            }
            return self.unknown(store, clock).await;
        }
        if !stop
            && state == "running"
            && !matches!(
                &buffered,
                Some(Err(_) | Ok(Event::Completed(_) | Event::Failed | Event::Interrupted))
            )
            && match &self.process {
                Live::Codex(peer) => peer.accepts_input(),
                Live::Pi(peer) => peer.accepts_input(),
                Live::Rpi(peer) => peer.accepts_input(),
                _ => false,
            }
        {
            use super::follow_up::{self, Action};
            let action =
                follow_up::advance(&mut tx, &self.job.command, None, false, now, scope).await?;
            if !matches!(action, Action::Continue) {
                // The parent writer and child login were checked under the
                // service fence. Commit the attempt before the bounded write.
                if let Some(Ok(event)) = buffered
                    && self.record(&mut tx, now, event).await?.is_none()
                {
                    tx.rollback().await?;
                    return self.unknown(store, clock).await;
                }
                commit(tx).await?;
                let Action::Send(mode, input) = action else {
                    return Ok((true, false));
                };
                if match &mut self.process {
                    Live::Codex(peer) => peer.steer(mode, input).await.is_ok(),
                    Live::Pi(peer) => peer.submit(mode, input).await.is_ok(),
                    Live::Rpi(peer) => peer.submit(mode, input).await.is_ok(),
                    _ => false,
                } {
                    return Ok((true, false));
                }
                return self.unknown(store, clock).await;
            }
        }
        let unsupported = matches!(buffered, Some(Ok(Event::UnsupportedQuestion)));
        stop |= unsupported;
        if buffered.is_none()
            && !stop
            && matches!(state.as_str(), "waiting_approval" | "waiting_input")
            && let Some((key, false)) = self.decision
        {
            let verified = if matches!(self.process, Live::Claude(_) | Live::Rpi(_)) {
                checked
            } else {
                Some(true)
            };
            let expired = matches!(&self.process, Live::Claude(peer) if peer.timer_expired(key));
            let action = if expired {
                interactions::Action::Obsolete
            } else {
                interactions::prepare(&mut tx, &self.job.command, now, scope, verified).await?
            };
            match action {
                interactions::Action::Check => {
                    tx.rollback().await?;
                    self.checking = Some(match &self.process {
                        Live::Claude(peer) => Box::pin(peer.check_approval(key)),
                        Live::Rpi(peer) => Box::pin(peer.check_approval(key)),
                        _ => return Err(Failure::InvalidState.into()),
                    });
                    return Ok((true, false));
                }
                interactions::Action::Obsolete => {
                    self.record(&mut tx,now,Event::Tool {
                        ordinal: key.try_into().map_err(|_| Failure::InvalidState)?,
                        stage: crate::infrastructure::coding::ToolStage::Failed,
                        text: if expired {
                            "Timer approval expired. No permission sent. Check whether the reminder already fired.".into()
                        } else {
                            "The preview is no longer valid. No permission sent. Check the file and request a new preview.".into()
                        },
                    }).await?;
                    stop = true;
                }
                interactions::Action::Cancel => stop = true,
                interactions::Action::Send(reply) => {
                    commit(tx).await?;
                    let result = match reply {
                        Reply::Approval(allow) => self.process.decide(key, allow).await,
                        Reply::Input(value) => self.process.answer(key, &value).await,
                    };
                    if result.is_err() {
                        return self.unknown(store, clock).await;
                    }
                    self.touched = Instant::now();
                    self.decision = Some((key, true));
                    return Ok((true, false));
                }
                _ => {}
            }
        }
        if stop
            && self.stopping.is_none()
            && let Some(id) = self.native.as_deref()
        {
            interactions::invalidate(&mut tx, &self.job.command, now).await?;
            if state != "cancelling" {
                one(
                    sqlx::query("UPDATE turns SET state='cancelling' WHERE command_id=?")
                        .bind(&self.job.command)
                        .execute(&mut *tx)
                        .await?
                        .rows_affected(),
                )?;
                let sid = self.job.session.encode();
                playback::Context::coding(&sid, &self.target.turn, &self.job.command, now)
                    .append(
                        &mut tx,
                        "turn.cancelling",
                        None,
                        if unsupported {
                            serde_json::json!({"unsupportedQuestion":true})
                        } else {
                            serde_json::json!({})
                        },
                        true,
                    )
                    .await?;
            }
            commit(tx).await?;
            if self.process.interrupt(id).await.is_err() {
                return self.unknown(store, clock).await;
            }
            self.stopping = Some(Instant::now());
            return Ok((true, false));
        }
        // Poll once per tick. A second read after checking for a question
        // could bypass the cancellation path for a newly arrived item.
        let event = if stop {
            self.process.next().now_or_never()
        } else {
            buffered
        };
        let Some(event) = event else {
            tx.rollback().await?;
            return Ok((false, false));
        };
        // Keep a verified storage warning and the unknown outcome atomic.
        // Never expose new detail on stop, revoked access or an unbound turn.
        if !stop
            && self.stopping.is_none()
            && self.native.is_some()
            && let Err(crate::infrastructure::coding::Error::Claude(
                crate::infrastructure::claude::live::Error::WriteLoss(loss),
            )) = &event
        {
            self.record(&mut tx, now, loss.notice()).await?;
            self.release(&mut tx).await?;
            transition(
                &mut tx,
                &self.job,
                Step::Unknown {
                    rate_limited: false,
                },
                now,
            )
            .await?;
            commit(tx).await?;
            return Ok((true, true));
        }
        let Ok(event) = event else {
            tx.rollback().await?;
            return self.unknown(store, clock).await;
        };
        self.touched = Instant::now();
        if let Live::Agy(peer) = &self.process
            && matches!(event, Event::Completed(_) | Event::Interrupted)
            && !agy::advance(&mut tx, self, peer.position()).await?
        {
            tx.rollback().await?;
            return self.unknown(store, clock).await;
        }
        // Only server-owned gates carry an operation fingerprint. Serialize the
        // durable attempt and launch with revocation under the service mutex.
        if let Event::Approval {
            key,
            allow: true,
            optional: Some(fingerprint),
            ..
        } = &event
            && !stop
            && state == "running"
            && self.native.is_some()
            && self.stopping.is_none()
            && self.decision.is_none()
            && self.permitted_tool.is_none()
            && let Some(fingerprint) = self.target.action_fingerprint(fingerprint)
            && super::super::read_grants::attempt(
                &mut tx,
                super::super::read_grants::Attempt {
                    session: self.job.session,
                    login: &self.job.login,
                    command: &self.job.command,
                    ordinal: *key,
                    path: self.optional_read(*key),
                    fingerprint: &fingerprint,
                    now,
                },
            )
            .await?
        {
            commit(tx).await?;
            self.permitted_tool = Some(*key);
            if self.process.decide(*key, true).await.is_err() {
                return self.unknown(store, clock).await;
            }
            return Ok((true, false));
        }
        let Some(done) = self.record(&mut tx, now, event).await? else {
            tx.rollback().await?;
            return self.unknown(store, clock).await;
        };
        if done {
            self.release(&mut tx).await?;
        }
        commit(tx).await?;
        Ok((true, done))
    }
}
