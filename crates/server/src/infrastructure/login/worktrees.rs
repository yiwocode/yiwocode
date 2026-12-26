//! The service serializes project mutations and revocation. Do expensive
//! preparation before reserving the request. A committed attempt without an
//! outcome blocks further actions on this project until manual reconciliation.
use super::{Store, authorization::current_authority, membership, step_up::one};
use crate::{
    application::login::{
        Clock, Failure, PasswordSession,
        projects::{Error, Output, ProjectResult, TreeAction, Worktree},
    },
    domain::authorization::{ProjectId, WorkspaceId},
    infrastructure::roots::inputs::{
        Workspace,
        managed::{self, Proof},
    },
};
use sha2::{Digest, Sha256};
use sqlx::{Connection, Row, SqliteConnection};
use tokio::sync::{Semaphore, oneshot};

pub(super) static SLOT: Semaphore = Semaphore::const_new(1);

pub(super) async fn in_use(db: &mut SqliteConnection, id: ProjectId) -> ProjectResult<bool> {
    Ok(sqlx::query_scalar(
        "SELECT EXISTS(SELECT 1 FROM managed_worktrees WHERE project_id=?)
        OR EXISTS(SELECT 1 FROM worktree_attempts a LEFT JOIN worktree_results r USING(attempt_id)
        WHERE a.project_id=? AND r.attempt_id IS NULL)
        OR EXISTS(SELECT 1 FROM git_attempts a JOIN workspaces w USING(workspace_id)
        LEFT JOIN git_results r USING(attempt_id) WHERE w.project_id=?1 AND r.attempt_id IS NULL)",
    )
    .bind(id.encode())
    .bind(id.encode())
    .fetch_one(db)
    .await?)
}

#[derive(PartialEq, Eq)]
struct Scope {
    server: String,
    root: String,
    identity: String,
    acl: i64,
    revision: i64,
}

async fn scope(
    db: &mut SqliteConnection,
    actor: &PasswordSession,
    plan: &Worktree,
    now: i64,
    exposure: crate::domain::login::Exposure,
    parent: &str,
) -> ProjectResult<Scope> {
    let (server, role) = current_authority(db, actor, now, exposure).await?;
    let access = membership::workspace(db, &actor.user, role, plan.project).await?;
    if !access.git_write {
        return Err(Error::Forbidden);
    }
    let row=sqlx::query("SELECT root,root_identity,revision,
        coalesce((SELECT max(acl_revision) FROM membership_audit WHERE project_id=p.project_id),1) AS acl
        FROM projects p WHERE project_id=? AND removed=0 AND parent_identity=?")
        .bind(plan.project.encode()).bind(parent).fetch_optional(&mut *db).await?.ok_or(Error::Missing)?;
    Ok(Scope {
        server,
        root: row.try_get("root")?,
        identity: row.try_get("root_identity")?,
        acl: row.try_get("acl")?,
        revision: row.try_get("revision")?,
    })
}

async fn check(
    db: &mut SqliteConnection,
    actor: &PasswordSession,
    plan: &Worktree,
) -> ProjectResult<Option<Proof>> {
    let pending: bool = sqlx::query_scalar(
        "SELECT EXISTS(SELECT 1 FROM worktree_attempts a
        LEFT JOIN worktree_results r USING(attempt_id) WHERE project_id=?1 AND r.attempt_id IS NULL)
        OR EXISTS(SELECT 1 FROM git_attempts a JOIN workspaces w USING(workspace_id)
        LEFT JOIN git_results r USING(attempt_id) WHERE w.project_id=?1 AND r.attempt_id IS NULL)",
    )
    .bind(plan.project.encode())
    .fetch_one(&mut *db)
    .await?;
    if pending {
        return Err(Error::Busy);
    }
    let Some(id) = plan.action.workspace() else {
        let count: i64 =
            sqlx::query_scalar("SELECT count(*) FROM managed_worktrees WHERE project_id=?")
                .bind(plan.project.encode())
                .fetch_one(&mut *db)
                .await?;
        if count >= 32 {
            return Err(Error::Busy);
        }
        return Ok(None);
    };
    let row = sqlx::query(
        "SELECT a.*,p.owner_id,p.root FROM managed_worktrees a JOIN projects p USING(project_id)
        WHERE a.project_id=? AND a.workspace_id=? AND (a.user_id=? OR p.owner_id=?)",
    )
    .bind(plan.project.encode())
    .bind(id.encode())
    .bind(&actor.user)
    .bind(&actor.user)
    .fetch_optional(&mut *db)
    .await?
    .ok_or(Error::Missing)?;
    if row.try_get::<&str, _>("branch")? != plan.branch
        || row.try_get::<&str, _>("oid")? != plan.oid
    {
        return Err(Error::Conflict);
    }
    let tree = row.try_get::<&str, _>("tree_identity")?;
    let admin = row.try_get::<&str, _>("admin_identity")?;
    let name = format!("yiwo-{}", id.encode());
    let path = format!("{}/.git/worktrees/{name}", row.try_get::<&str, _>("root")?);
    let busy:bool=sqlx::query_scalar(
        "SELECT EXISTS(SELECT 1 FROM sessions WHERE workspace_id=?1)
        OR EXISTS(SELECT 1 FROM coding_opens WHERE workspace_id=?1)
        OR EXISTS(SELECT 1 FROM projects p WHERE p.removed=0 AND
          (p.root_identity IN (?2,?3) OR instr(p.root||'/',?4||'/')=1 OR instr(p.root||'/',?5||'/')=1
           OR EXISTS (SELECT 1 FROM project_ancestors a WHERE a.project_id=p.project_id AND a.identity IN (?2,?3))))",
    ).bind(id.encode()).bind(tree).bind(admin).bind(name).bind(path)
    .fetch_one(&mut *db).await?;
    if busy {
        return Err(Error::Busy);
    }
    Ok(Some(Proof {
        repository: row.try_get("repository_identity")?,
        tree: row.try_get("tree_identity")?,
        admin: row.try_get("admin_identity")?,
        digest: row
            .try_get::<Vec<u8>, _>("manifest")?
            .try_into()
            .map_err(|_| Failure::InvalidState)?,
    }))
}

pub(super) async fn execute(
    store: &mut Store,
    actor: &PasswordSession,
    plan: Worktree,
    clock: &Clock,
) -> ProjectResult<Output> {
    let parent = store.2.clone().ok_or(Error::Forbidden)?;
    let exposure = store.exposure();
    let action = match plan.action {
        TreeAction::Create => "create",
        TreeAction::Rename(..) => "rename",
        TreeAction::Remove(_) => "remove",
    };
    let key = Sha256::digest(plan.key.as_bytes());
    let mut tx = store.0.begin().await?;
    let original = scope(&mut tx, actor, &plan, clock()?, exposure, &parent.identity).await?;
    if let Some(row) = sqlx::query(
        "SELECT a.*,r.outcome FROM worktree_attempts a
        LEFT JOIN worktree_results r USING(attempt_id) WHERE user_id=? AND request_digest=?",
    )
    .bind(&actor.user)
    .bind(key.as_slice())
    .fetch_optional(&mut *tx)
    .await?
    {
        let id = WorkspaceId::decode(row.try_get("workspace_id")?).ok_or(Failure::InvalidState)?;
        if row.try_get::<&str, _>("project_id")? != plan.project.encode()
            || row.try_get::<&str, _>("branch")? != plan.branch
            || row.try_get::<&str, _>("oid")? != plan.oid
            || row.try_get::<&str, _>("action")? != action
            || row.try_get::<Option<&str>, _>("new_branch")? != plan.action.destination()
            || plan.action.workspace().is_some_and(|w| w != id)
            || row.try_get::<&[u8], _>("device_id")? != actor.binding.device
        {
            return Err(Error::Key);
        }
        return match row.try_get::<Option<&str>, _>("outcome")? {
            Some("success") => Ok(Output::Worktree(id)),
            _ => Err(Error::Conflict),
        };
    }
    let expected = check(&mut tx, actor, &plan).await?;
    let id = match plan.action.workspace() {
        Some(id) => id,
        None => WorkspaceId::decode(
            &sqlx::query_scalar::<_, String>("SELECT lower(hex(randomblob(16)))")
                .fetch_one(&mut *tx)
                .await?,
        )
        .ok_or(Failure::InvalidState)?,
    };
    tx.commit()
        .await
        .map_err(|e| Failure::Commit(Box::new(e)))?;

    let permit = SLOT.try_acquire().map_err(|_| Failure::Busy)?;
    let source = Workspace {
        managed: None,
        parent: parent.clone(),
        root: original.root.clone(),
        identity: original.identity.clone(),
    };
    let (branch, oid) = (plan.branch.clone(), plan.oid.clone());
    let destination = plan.action.destination().map(str::to_owned);
    let (cancel, _guard) = oneshot::channel::<()>();
    let (prepared, permit, cancel) = tokio::task::spawn_blocking(move || {
        let ready = managed::prepare(
            source,
            format!("yiwo-{}", id.encode()),
            branch,
            oid,
            expected,
            &|| cancel.is_closed(),
        );
        let ready = ready
            .and_then(|prepared| prepared.with_destination(destination, &|| cancel.is_closed()));
        (ready, permit, cancel)
    })
    .await
    .map_err(|e| Failure::Storage(Box::new(e)))?;
    let prepared = prepared.map_err(Error::Worktree)?;
    let mut tx = store.0.begin_with("BEGIN IMMEDIATE").await?;
    let now = clock()?;
    if scope(&mut tx, actor, &plan, now, exposure, &parent.identity).await? != original {
        return Err(Error::Conflict);
    }
    let proof = &prepared.proof;
    if check(&mut tx, actor, &plan).await?.as_ref() != plan.action.workspace().map(|_| proof) {
        return Err(Error::Conflict);
    }
    let attempt: Vec<u8> = sqlx::query_scalar(
        "INSERT INTO worktree_attempts VALUES(
        NULL,randomblob(16),?,?,?,?,?,?,?,?,?,?,?,?,?,?,?) RETURNING attempt_id",
    )
    .bind(now)
    .bind(&original.server)
    .bind(&actor.user)
    .bind(actor.binding.device.as_slice())
    .bind(key.as_slice())
    .bind(plan.project.encode())
    .bind(id.encode())
    .bind(action)
    .bind(&plan.branch)
    .bind(&plan.oid)
    .bind(&proof.repository)
    .bind(&proof.tree)
    .bind(&proof.admin)
    .bind(prepared.final_digest().as_slice())
    .bind(plan.action.destination())
    .fetch_one(&mut *tx)
    .await?;
    tx.commit()
        .await
        .map_err(|e| Failure::Commit(Box::new(e)))?;

    let operation = attempt.clone();
    // The permit remains with the worker across a cancelled HTTP request.
    // A known pre-write refusal can be recorded. Uncertain effects stay fenced.
    let applied = tokio::task::spawn_blocking(move || {
        let _permit = permit;
        prepared.apply(&operation, &|| cancel.is_closed())
    })
    .await
    .map_err(|e| Failure::Storage(Box::new(e)))?
    .map_err(Error::Worktree)?;
    let mut tx = store.0.begin_with("BEGIN IMMEDIATE").await?;
    if plan.action.workspace().is_none() {
        one(sqlx::query(
            "INSERT INTO workspaces(workspace_id,project_id,is_default) VALUES(?,?,0)",
        )
        .bind(id.encode())
        .bind(plan.project.encode())
        .execute(&mut *tx)
        .await?
        .rows_affected())?;
    }
    one(sqlx::query("INSERT INTO worktree_results VALUES(?,?,?)")
        .bind(attempt)
        .bind(clock()?)
        .bind(if applied { "success" } else { "rejected" })
        .execute(&mut *tx)
        .await?
        .rows_affected())?;
    tx.commit()
        .await
        .map_err(|e| Failure::Commit(Box::new(e)))?;
    if !applied {
        return Err(Error::Conflict);
    }
    Ok(Output::Worktree(id))
}
