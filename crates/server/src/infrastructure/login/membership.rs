//! Only the owning administrator may replace project grants. The immutable
//! change record is also the receipt and source of the project's ACL revision.

use super::step_up::one;
use crate::application::login::{
    Failure, PasswordSession,
    projects::{Change, Error, Output, ProjectResult, Scope, Workspace},
};
use crate::domain::authorization::{ProjectId, Role};
use sha2::{Digest, Sha256};
use sqlx::{Row, SqliteConnection};

pub(super) async fn change(
    db: &mut SqliteConnection,
    actor: &PasswordSession,
    server: &str,
    now: i64,
    change: Change,
) -> ProjectResult<Output> {
    let id = change.id.encode();
    if actor.user == change.target {
        return Err(Error::Forbidden);
    }
    let current: i64 = sqlx::query_scalar("SELECT coalesce((SELECT max(acl_revision) FROM membership_audit
        WHERE project_id=p.project_id),1) FROM projects p WHERE project_id=? AND owner_id=? AND removed=0")
        .bind(&id).bind(&actor.user).fetch_optional(&mut *db).await?.ok_or(Error::Missing)?;
    let key = Sha256::digest(change.key.as_bytes());
    let scope = change.scope.map(Scope::encode);
    let next = change.revision.checked_add(1).ok_or(Error::Conflict)?;
    let result = scope.map_or(Output::Revoked, |_| Output::Granted(next));
    if let Some(row) = sqlx::query(
        "SELECT target_id,scope,acl_revision FROM membership_audit
            WHERE project_id=? AND user_id=? AND request_key=?",
    )
    .bind(&id)
    .bind(&actor.user)
    .bind(key.as_slice())
    .fetch_optional(&mut *db)
    .await?
    {
        if row.try_get::<&str, _>("target_id")? != change.target
            || row.try_get::<Option<&str>, _>("scope")? != scope
            || row.try_get::<i64, _>("acl_revision")? != next
        {
            return Err(Error::Key);
        }
        if current != next {
            return Err(Error::Conflict);
        }
        return Ok(result);
    }
    if current != change.revision {
        return Err(Error::Conflict);
    }
    let action = if let Some(scope) = scope {
        let changed = sqlx::query(
            "INSERT INTO project_members(project_id,user_id,scope)
            SELECT ?,user_id,? FROM password_policy WHERE user_id=? AND disabled=0
            ON CONFLICT(project_id,user_id) DO UPDATE SET scope=excluded.scope",
        )
        .bind(&id)
        .bind(scope)
        .bind(&change.target)
        .execute(&mut *db)
        .await?;
        if changed.rows_affected() != 1 {
            return Err(Error::Missing);
        }
        "project.grant"
    } else {
        let changed = sqlx::query("DELETE FROM project_members WHERE project_id=? AND user_id=?")
            .bind(&id)
            .bind(&change.target)
            .execute(&mut *db)
            .await?;
        if changed.rows_affected() != 1 {
            return Err(Error::Missing);
        }
        "project.revoke"
    };
    one(sqlx::query(
        "INSERT INTO membership_audit(project_id,acl_revision,user_id,target_id,device_id,
        recorded_at,server_id,event_id,reason,request_id,request_key,action,scope,outcome)
        VALUES(?,?,?,?,?,?,?,randomblob(16),'owner_change',randomblob(16),?,?,?,'success')",
    )
    .bind(id)
    .bind(next)
    .bind(&actor.user)
    .bind(change.target)
    .bind(actor.binding.device.as_slice())
    .bind(now)
    .bind(server)
    .bind(key.as_slice())
    .bind(action)
    .bind(scope)
    .execute(db)
    .await?
    .rows_affected())?;
    Ok(result)
}

/// Reload under the caller's transaction. A displayed warning grants no access.
/// Look for either containment direction, including projects hidden from the
/// caller. When parent identities differ or aliasing is uncertain, warn conservatively.
pub(super) async fn workspace(
    db: &mut SqliteConnection,
    user: &str,
    role: Role,
    id: ProjectId,
) -> ProjectResult<Workspace> {
    let row = sqlx::query(
        "SELECT w.workspace_id,p.owner_id,m.scope,
        EXISTS(SELECT 1 FROM projects other WHERE other.removed=0 AND other.project_id<>p.project_id AND
         (other.parent_identity<>p.parent_identity OR
          EXISTS(SELECT 1 FROM managed_worktrees t
            WHERE t.project_id IN (p.project_id,other.project_id) AND
             (t.tree_identity IN (p.root_identity,other.root_identity) OR
              instr(other.root||'/', 'yiwo-'||t.workspace_id||'/')=1 OR
              instr(p.root||'/', 'yiwo-'||t.workspace_id||'/')=1 OR
              EXISTS(SELECT 1 FROM project_ancestors a WHERE a.project_id IN (p.project_id,other.project_id)
                     AND a.identity=t.tree_identity))) OR
          instr(other.root||'/',p.root||'/')=1 OR instr(p.root||'/',other.root||'/')=1 OR
          EXISTS(SELECT 1 FROM project_ancestors WHERE project_id=other.project_id AND identity=p.root_identity) OR
          EXISTS(SELECT 1 FROM project_ancestors WHERE project_id=p.project_id AND identity=other.root_identity) OR
          (instr(p.root,'/')>0 AND NOT EXISTS(SELECT 1 FROM project_ancestors WHERE project_id=p.project_id)) OR
          (instr(other.root,'/')>0 AND NOT EXISTS(SELECT 1 FROM project_ancestors WHERE project_id=other.project_id))))
        AS overlap FROM projects p JOIN workspaces w ON w.project_id=p.project_id AND w.is_default=1
        LEFT JOIN project_members m ON m.project_id=p.project_id AND m.user_id=?
        WHERE p.project_id=? AND p.removed=0 AND (p.owner_id=? OR m.user_id IS NOT NULL)")
        .bind(user).bind(id.encode()).bind(user)
        .fetch_optional(db).await?.ok_or(Error::Missing)?;
    let owner = row.try_get::<&str, _>("owner_id")? == user;
    let scope = if owner {
        Scope::ExecuteAndGitWrite
    } else {
        Scope::decode(row.try_get("scope")?).ok_or(Failure::InvalidState)?
    };
    let execute = scope.can_execute(role);
    let git_write = scope.can_write_git(role);
    Ok(Workspace {
        owner,
        id: row.try_get("workspace_id")?,
        overlap: (execute || git_write) && row.try_get("overlap")?,
        execute,
        git_write,
    })
}
