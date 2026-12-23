//! Receipt lookup always follows a fresh permission check. A write key and
//! preview can each be consumed once, independently of the transport result.
use super::{Store, authorization::current_authority, locations, step_up::one};
use crate::{
    application::login::{
        Clock, Failure, PasswordSession,
        git::{Inspection, Job, Observation, Preview, Receipt, Request, Scope, Step},
        projects::{Error, Output, ProjectResult},
    },
    domain::{
        authorization::{ProjectId, WorkspaceId},
        login::Exposure,
    },
    infrastructure::roots::inputs::{Workspace, preview},
};
use sha2::{Digest, Sha256};
use sqlx::{Connection, Row, SqliteConnection};

const TTL: i64 = 90;

impl Scope {
    fn witness(&self, obs: &Observation) -> [u8; 32] {
        let mut hash = Sha256::new();
        hash.update(self.revision.to_be_bytes());
        hash.update(self.acl.to_be_bytes());
        hash.update(obs.inventory);
        // A preview without an executor cannot authorize a write after an
        // upgrade. Keep the plan digest stable for durable receipt lookup.
        hash.update([u8::from(obs.publish.is_some())]);
        let mut field = |value: &str| {
            hash.update((value.len() as u64).to_be_bytes());
            hash.update(value.as_bytes());
        };
        for value in [
            &self.server,
            &self.project.encode(),
            &self.root,
            &self.identity,
            &obs.repository,
            &obs.index,
        ] {
            field(value);
        }
        for value in [&obs.head, &obs.branch, &obs.target] {
            field(value.as_deref().unwrap_or_default());
        }
        if let Some(commit) = &obs.commit {
            field(&commit.author);
            field(&commit.email);
            field(&commit.tree);
        }
        hash.finalize().into()
    }
}

async fn scope(
    db: &mut SqliteConnection,
    actor: &PasswordSession,
    id: WorkspaceId,
    now: i64,
    exposure: Exposure,
    parent: &std::sync::Arc<crate::infrastructure::roots::Parent>,
) -> ProjectResult<(Scope, Workspace)> {
    let (server, role) = current_authority(db, actor, now, exposure).await?;
    let row=sqlx::query("SELECT p.project_id,p.revision,
        coalesce((SELECT max(acl_revision) FROM membership_audit WHERE project_id=p.project_id),1) AS acl
        FROM projects p JOIN workspaces w USING(project_id)
        WHERE w.workspace_id=? AND p.parent_identity=? AND p.removed=0")
        .bind(id.encode()).bind(&parent.identity).fetch_optional(&mut *db).await?.ok_or(Error::Missing)?;
    let project = ProjectId::decode(row.try_get("project_id")?).ok_or(Failure::InvalidState)?;
    let access = locations::selected(db, &actor.user, role, project, &id.encode()).await?;
    if !access.git_write || access.id != id.encode() {
        return Err(Error::Forbidden);
    }
    let workspace = locations::resolve(db, parent, &access.id).await?;
    let mut identity = workspace.identity.clone();
    if let Some(link) = &workspace.managed {
        // Bind both grants and the preview to the same registration.
        let mut hash = Sha256::new();
        for field in [
            &workspace.identity,
            &link.root,
            &link.identity,
            &link.repository,
            &link.admin,
            &link.branch,
        ] {
            hash.update((field.len() as u64).to_be_bytes());
            hash.update(field.as_bytes());
        }
        identity = data_encoding::HEXLOWER.encode(&hash.finalize());
    }
    Ok((
        Scope {
            actor: actor.user.clone(),
            device: actor.binding.device,
            login: actor.login_id.clone(),
            server,
            project,
            root: workspace.root.clone(),
            identity,
            revision: row.try_get("revision")?,
            acl: row.try_get("acl")?,
        },
        workspace,
    ))
}

async fn receipt(
    db: &mut SqliteConnection,
    actor: &PasswordSession,
    req: &Request,
    key: &[u8],
) -> ProjectResult<Option<Output>> {
    let Some(row)=sqlx::query("SELECT a.device_id,a.workspace_id,a.preview_id,a.plan_digest,a.revision,a.action,r.outcome,r.commit_id
        FROM git_attempts a LEFT JOIN git_results r USING(attempt_id) WHERE a.user_id=? AND a.key_digest=?")
        .bind(&actor.user).bind(key).fetch_optional(db).await? else{return Ok(None);};
    if row.try_get::<&[u8], _>("device_id")? != actor.binding.device
        || row.try_get::<&str, _>("workspace_id")? != req.workspace.encode()
    {
        return Err(Error::Missing);
    }
    match &req.step {
        Step::Receipt => (),
        Step::Confirm { preview, plan }
            if row.try_get::<&str, _>("preview_id")? == preview
                && row.try_get::<&[u8], _>("plan_digest")? == plan.digest() => {}
        _ => return Err(Error::Key),
    }
    let state = match row.try_get::<Option<&str>, _>("outcome")? {
        Some("failed") => "failed",
        Some("completed") => "completed",
        None => "unknown",
        _ => return Err(Failure::InvalidState.into()),
    };
    let commit_id: Option<String> = row.try_get("commit_id")?;
    let committed = state == "completed" && row.try_get::<&str, _>("action")? == "commit";
    if committed != commit_id.is_some()
        || commit_id
            .as_ref()
            .is_some_and(|id| id.len() != 40 || !id.bytes().all(|c| c.is_ascii_hexdigit()))
    {
        return Err(Failure::InvalidState.into());
    }
    Ok(Some(Output::Receipt(Receipt {
        commit_id,
        key: req.key.clone(),
        revision: row.try_get("revision")?,
        state,
    })))
}

async fn authorize(
    db: &mut SqliteConnection,
    actor: &PasswordSession,
    req: &Request,
    key: &[u8],
    now: i64,
) -> ProjectResult<Option<Vec<u8>>> {
    let Step::Confirm { preview, plan } = &req.step else {
        return Ok(None);
    };
    let row=sqlx::query("SELECT plan_digest,observation,created_at,expires_at,
        EXISTS(SELECT 1 FROM git_attempts WHERE preview_id=p.preview_id) AS used,
        EXISTS(SELECT 1 FROM git_previews WHERE user_id=p.user_id AND key_digest=?) AS reused
        FROM git_previews p WHERE preview_id=? AND user_id=? AND device_id=? AND login_id=? AND workspace_id=?")
        .bind(key).bind(preview).bind(&actor.user).bind(actor.binding.device.as_slice()).bind(&actor.login_id)
        .bind(req.workspace.encode()).fetch_optional(db).await?.ok_or(Error::Missing)?;
    if row.try_get::<bool, _>("used")? || row.try_get::<bool, _>("reused")? {
        return Err(Error::Key);
    }
    if row.try_get::<i64, _>("created_at")? > now || row.try_get::<i64, _>("expires_at")? <= now {
        return Err(Error::Expired);
    }
    if row.try_get::<&[u8], _>("plan_digest")? != plan.digest() {
        return Err(Error::Conflict);
    }
    Ok(Some(row.try_get("observation")?))
}

pub(super) async fn execute(
    store: &mut Store,
    actor: &PasswordSession,
    req: Request,
    clock: &Clock,
) -> ProjectResult<Output> {
    let parent = store.2.clone().ok_or(Error::Forbidden)?;
    let exposure = store.exposure();
    let key = Sha256::digest(req.key.as_bytes());
    let mut tx = store.0.begin().await?;
    let now = clock()?;
    let (original, ws) = scope(&mut tx, actor, req.workspace, now, exposure, &parent).await?;
    if let Some(result) = receipt(&mut tx, actor, &req, &key).await? {
        return Ok(result);
    }
    if !matches!(req.step, Step::Receipt) {
        free(&mut tx, req.workspace).await?;
    }
    let plan = match &req.step {
        Step::Receipt => return Err(Error::Missing),
        Step::Confirm { plan, .. } | Step::Preview(plan) => plan.clone(),
    };
    authorize(&mut tx, actor, &req, &key, now).await?;
    tx.commit()
        .await
        .map_err(|e| Failure::Commit(Box::new(e)))?;

    Ok(Output::GitJob(Box::new(Job {
        req,
        original,
        inspect: Box::new(move |cancelled| preview::inspect(&ws, &plan, cancelled)),
    })))
}

pub(super) async fn finish(
    store: &mut Store,
    actor: &PasswordSession,
    inspection: Inspection,
    clock: &Clock,
) -> ProjectResult<Output> {
    let Inspection {
        req,
        original,
        observed,
    } = inspection;
    let parent = store.2.clone().ok_or(Error::Forbidden)?;
    let exposure = store.exposure();
    let key = Sha256::digest(req.key.as_bytes());
    let mut tx = store.0.begin_with("BEGIN IMMEDIATE").await?;
    let now = clock()?;
    if scope(&mut tx, actor, req.workspace, now, exposure, &parent)
        .await?
        .0
        != original
    {
        return Err(Error::Conflict);
    }
    if let Some(result) = receipt(&mut tx, actor, &req, &key).await? {
        return Ok(result);
    }
    free(&mut tx, req.workspace).await?;
    let expected = authorize(&mut tx, actor, &req, &key, now).await?;
    let observed = observed.map_err(|e| {
        if e.kind() == std::io::ErrorKind::Unsupported {
            Error::Unsupported
        } else {
            Error::Worktree(e)
        }
    })?;
    let witness = original.witness(&observed);
    let result = match req.step {
        Step::Receipt => return Err(Error::Missing),
        Step::Preview(plan) => {
            sqlx::query("DELETE FROM git_previews WHERE expires_at<=?")
                .bind(now)
                .execute(&mut *tx)
                .await?;
            let (id, expires) = if let Some(row) =
                sqlx::query("SELECT * FROM git_previews WHERE user_id=? AND key_digest=?")
                    .bind(&actor.user)
                    .bind(key.as_slice())
                    .fetch_optional(&mut *tx)
                    .await?
            {
                if row.try_get::<&[u8], _>("device_id")? != actor.binding.device
                    || row.try_get::<&[u8], _>("login_id")? != actor.login_id
                    || row.try_get::<&str, _>("workspace_id")? != req.workspace.encode()
                    || row.try_get::<&[u8], _>("plan_digest")? != plan.digest()
                    || row.try_get::<&[u8], _>("observation")? != witness
                {
                    return Err(Error::Key);
                }
                (row.try_get("preview_id")?, row.try_get("expires_at")?)
            } else {
                if sqlx::query_scalar::<_, i64>("SELECT count(*) FROM git_previews WHERE user_id=?")
                    .bind(&actor.user)
                    .fetch_one(&mut *tx)
                    .await?
                    >= 128
                {
                    return Err(Error::Busy);
                }
                let expires = now.saturating_add(TTL).min(actor.expires_at());
                let id=sqlx::query_scalar("INSERT INTO git_previews VALUES(lower(hex(randomblob(16))),?,?,?,?,?,?,?,?,?) RETURNING preview_id")
                    .bind(&actor.user).bind(actor.binding.device.as_slice()).bind(&actor.login_id).bind(req.workspace.encode())
                    .bind(key.as_slice()).bind(plan.digest().as_slice()).bind(witness.as_slice()).bind(now).bind(expires)
                    .fetch_one(&mut *tx).await?;
                (id, expires)
            };
            Output::Preview(Box::new(Preview {
                id,
                expires,
                workspace: req.workspace,
                plan,
                observed,
            }))
        }
        Step::Confirm { preview, plan } => {
            if expected.as_deref() != Some(witness.as_slice()) {
                return Err(Error::Conflict);
            }
            let revision = i64::try_from(plan.revision).map_err(|_| Error::Invalid)?;
            let attempt:Vec<u8>=sqlx::query_scalar("INSERT INTO git_attempts VALUES(randomblob(16),?,?,?,?,?,?,?,?,?,?,?) RETURNING attempt_id")
                .bind(&preview).bind(now).bind(&original.server).bind(&actor.user).bind(actor.binding.device.as_slice())
                .bind(req.workspace.encode()).bind(key.as_slice()).bind(plan.digest().as_slice()).bind(witness.as_slice())
                .bind(plan.kind()).bind(revision).fetch_one(&mut *tx).await?;
            if let Some(publish) = observed.publish {
                let attempt_id = attempt.clone();
                let slot = super::worktrees::SLOT
                    .try_acquire()
                    .map_err(|_| Failure::Busy)?;
                tx.commit()
                    .await
                    .map_err(|e| Failure::Commit(Box::new(e)))?;
                let original = std::sync::Arc::new(original);
                let (send, gates) = tokio::sync::mpsc::channel(1);
                let worker = tokio::task::spawn_blocking(move || {
                    let _slot = slot;
                    let allowed = || {
                        let (allow, receive) = std::sync::mpsc::sync_channel(1);
                        let gate = crate::application::login::git::Gate {
                            original: original.clone(),
                            preview: preview.clone(),
                            workspace: req.workspace,
                            allow,
                        };
                        send.try_send(gate).is_ok()
                            && receive
                                .recv_timeout(std::time::Duration::from_secs(2))
                                .is_ok()
                    };
                    if !allowed() {
                        return Ok(false);
                    }
                    publish(&attempt_id, &allowed)
                });
                let request = Request {
                    key: req.key,
                    workspace: req.workspace,
                    step: Step::Receipt,
                };
                return Ok(Output::Publishing(Box::new(
                    crate::application::login::git::Running {
                        attempt,
                        commit_id: observed.commit.map(|c| c.id),
                        request,
                        worker,
                        gates,
                    },
                )));
            }
            // Unsupported executors fail durably. A later upgrade must never
            // dispatch this request retroactively or report a successful write.
            one(
                sqlx::query("INSERT INTO git_results VALUES(?,?,'failed',NULL)")
                    .bind(attempt)
                    .bind(now)
                    .execute(&mut *tx)
                    .await?
                    .rows_affected(),
            )?;
            Output::Receipt(Receipt {
                key: req.key,
                revision,
                state: "failed",
                commit_id: None,
            })
        }
    };
    tx.commit()
        .await
        .map_err(|e| Failure::Commit(Box::new(e)))?;
    Ok(result)
}

async fn free(db: &mut SqliteConnection, id: WorkspaceId) -> ProjectResult<()> {
    if sqlx::query_scalar::<_, bool>(
        "SELECT EXISTS(SELECT 1 FROM git_attempts a LEFT JOIN git_results r USING(attempt_id)
        WHERE workspace_id IN (SELECT workspace_id FROM workspaces WHERE project_id =
            (SELECT project_id FROM workspaces WHERE workspace_id=?1)) AND r.attempt_id IS NULL)
        OR EXISTS(SELECT 1 FROM worktree_attempts a JOIN workspaces w USING(project_id)
        LEFT JOIN worktree_results r USING(attempt_id) WHERE w.workspace_id=?1 AND r.attempt_id IS NULL)",
    )
    .bind(id.encode())
    .fetch_one(db)
    .await?
    {
        return Err(Error::Busy);
    }
    Ok(())
}

pub(super) async fn record(
    store: &mut Store,
    actor: &PasswordSession,
    finished: crate::application::login::git::Finished,
    clock: &Clock,
) -> ProjectResult<Output> {
    // A disconnected request or ambiguous external result leaves an attempt
    // without an outcome. Its receipt remains unknown and blocks new writes.
    if let Ok(success) = finished.result {
        let mut tx = store.0.begin_with("BEGIN IMMEDIATE").await?;
        one(sqlx::query("INSERT INTO git_results VALUES(?,?,?,?)")
            .bind(finished.attempt)
            .bind(clock()?)
            .bind(if success { "completed" } else { "failed" })
            .bind(if success { finished.commit_id } else { None })
            .execute(&mut *tx)
            .await?
            .rows_affected())?;
        tx.commit()
            .await
            .map_err(|e| Failure::Commit(Box::new(e)))?;
    }
    execute(store, actor, finished.request, clock).await
}

// Grant only a waiting worker, once before preparation and once after the
// locked inventory. No database transaction survives either handoff.
pub(super) async fn grant(
    store: &mut Store,
    actor: &PasswordSession,
    gate: crate::application::login::git::Gate,
    clock: &Clock,
) -> ProjectResult<Output> {
    let parent = store.2.clone().ok_or(Error::Forbidden)?;
    let exposure = store.exposure();
    let mut tx = store.0.begin().await?;
    let now = clock()?;
    if scope(&mut tx, actor, gate.workspace, now, exposure, &parent)
        .await?
        .0
        != *gate.original
    {
        return Err(Error::Conflict);
    }
    let valid:bool=sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM git_previews WHERE preview_id=? AND created_at<=? AND expires_at>?)")
    .bind(&gate.preview).bind(now).bind(now).fetch_one(&mut *tx).await?;
    tx.commit()
        .await
        .map_err(|e| Failure::Commit(Box::new(e)))?;
    if !valid {
        return Err(Error::Expired);
    }
    gate.allow.send(()).map_err(|_| Error::Busy)?;
    Ok(Output::GitGranted)
}

#[test]
fn preview_cannot_gain_execution_after_upgrade() {
    let scope = Scope {
        actor: "member".into(),
        device: [1; 16],
        login: vec![2; 16],
        server: "server".into(),
        project: ProjectId::from(3),
        root: "root".into(),
        identity: "identity".into(),
        revision: 1,
        acl: 1,
    };
    let mut observed = Observation {
        repository: "repo".into(),
        head: None,
        branch: Some("main".into()),
        target: None,
        index: "index".into(),
        inventory: [4; 32],
        changes: vec![],
        staged: vec![],
        commit: None,
        publish: None,
    };
    let unavailable = scope.witness(&observed);
    observed.publish = Some(Box::new(|_, _| Ok(true)));
    assert_ne!(scope.witness(&observed), unavailable);
}
