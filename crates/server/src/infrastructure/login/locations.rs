//! A project grant is the outer boundary. A managed workspace additionally
//! requires a visible registration and a matching checkout on the host.
use super::membership;
use crate::{
    application::login::{
        Failure,
        projects::{Error, ProjectResult, Workspace as Access},
    },
    domain::authorization::{ProjectId, Role, WorkspaceId},
    infrastructure::roots::{
        Parent,
        inputs::{Workspace, managed::Link},
    },
};
use sqlx::{Row, SqliteConnection};
use std::sync::Arc;

pub(super) async fn selected(
    db: &mut SqliteConnection,
    user: &str,
    role: Role,
    project: ProjectId,
    id: &str,
) -> ProjectResult<Access> {
    let access = membership::workspace(db, user, role, project).await?;
    select(db, user, project, access, id).await
}

pub(super) async fn select(
    db: &mut SqliteConnection,
    user: &str,
    project: ProjectId,
    mut access: Access,
    id: &str,
) -> ProjectResult<Access> {
    if access.id == id {
        return Ok(access);
    }
    if !access.git_write || !sqlx::query_scalar::<_,bool>(
        "SELECT EXISTS(SELECT 1 FROM managed_worktrees t JOIN workspaces w USING(project_id,workspace_id)
        WHERE w.is_default=0 AND t.workspace_id=? AND t.project_id=? AND (t.user_id=? OR ?))"
    ).bind(id).bind(project.encode()).bind(user).bind(access.owner).fetch_one(&mut *db).await? {
        return Err(Error::Missing);
    }
    access.id = id.into();
    Ok(access)
}

/// Resolve only the exact workspace authorized by the caller in this transaction.
/// A pending removal or rename fences reads and new sessions even before publication.
pub(super) async fn resolve(
    db: &mut SqliteConnection,
    parent: &Arc<Parent>,
    id: &str,
) -> ProjectResult<Workspace> {
    let row = sqlx::query(
        "SELECT w.is_default,p.root,p.root_identity,t.tree_identity,t.repository_identity,t.admin_identity,t.branch
        FROM workspaces w JOIN projects p USING(project_id)
        LEFT JOIN managed_worktrees t USING(project_id,workspace_id)
        WHERE w.workspace_id=? AND p.parent_identity=? AND p.removed=0
        AND (w.is_default=1 OR (t.workspace_id IS NOT NULL AND NOT EXISTS(
            SELECT 1 FROM worktree_attempts a LEFT JOIN worktree_results r USING(attempt_id)
            WHERE a.workspace_id=w.workspace_id AND a.action IN ('remove','rename') AND r.attempt_id IS NULL)))"
    ).bind(id).bind(&parent.identity).fetch_optional(&mut *db).await?.ok_or(Error::Missing)?;
    let mut workspace = Workspace {
        parent: parent.clone(),
        root: row.try_get("root")?,
        identity: row.try_get("root_identity")?,
        managed: None,
    };
    if !row.try_get::<bool, _>("is_default")? {
        let id = WorkspaceId::decode(id).ok_or(Failure::InvalidState)?;
        workspace.managed = Some(Link {
            root: workspace.root,
            identity: workspace.identity,
            repository: row.try_get("repository_identity")?,
            admin: row.try_get("admin_identity")?,
            branch: row.try_get("branch")?,
        });
        workspace.root = format!("yiwo-{}", id.encode());
        workspace.identity = row.try_get("tree_identity")?;
    }
    Ok(workspace)
}

/// Reject a stale managed target before accepting new work. Receipt lookup,
/// interruption and cancellation must remain possible during recovery.
pub(super) async fn verify_session(
    db: &mut SqliteConnection,
    parent: Option<&Arc<Parent>>,
    session: &str,
) -> ProjectResult<()> {
    let managed: Option<String> = sqlx::query_scalar(
        "SELECT w.workspace_id FROM sessions s JOIN workspaces w USING(workspace_id)
         WHERE s.session_id=? AND w.is_default=0",
    )
    .bind(session)
    .fetch_optional(&mut *db)
    .await?;
    if let Some(id) = managed {
        resolve(db, parent.ok_or(Error::Missing)?, &id)
            .await?
            .verify_checkout()
            .map_err(Error::Worktree)?;
    }
    Ok(())
}
