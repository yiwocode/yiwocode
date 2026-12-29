//! Transactions cover the complete registration, default workspace and audit.
//! Filesystem lookups and page reads run outside SQLite. No source writes.

use super::locations;
use super::{Store, authorization::current_authority, membership, step_up::one};
use crate::application::login::workspace::{Plan, Scope};
use crate::application::login::{
    Clock, Failure, PasswordSession,
    projects::{Error, Operation, Output, Project, ProjectResult, ProjectStore},
};
use crate::domain::authorization::{ProjectId, WorkspaceId};
use sqlx::{Connection, Row, sqlite::SqliteRow};
use tokio::sync::Semaphore;

impl From<sqlx::Error> for Error {
    fn from(source: sqlx::Error) -> Self {
        Self::Login(Failure::from(source))
    }
}

fn project(row: &SqliteRow) -> ProjectResult<Project> {
    let id = ProjectId::decode(row.try_get("project_id")?).ok_or(Failure::InvalidState)?;
    Ok(Project {
        id,
        name: row.try_get("name")?,
        workspace: row.try_get("workspace_id")?,
        acl_revision: row.try_get("acl_revision")?,
        revision: row.try_get("revision")?,
    })
}

// Timed-out callers cannot release a slot until the OS lookup finishes.
pub(super) static LOOKUPS: Semaphore = Semaphore::const_new(2);

impl ProjectStore for Store {
    async fn workspace_plan(
        &mut self,
        actor: &PasswordSession,
        workspace: WorkspaceId,
        clock: &Clock,
    ) -> ProjectResult<Plan> {
        let exposure = self.exposure();
        let mut tx = self.0.begin().await?;
        let (server, role) = current_authority(&mut tx, actor, clock()?, exposure).await?;
        let row = sqlx::query(
            "SELECT p.project_id,p.parent_identity,p.root,p.root_identity,p.revision,
            coalesce((SELECT max(acl_revision) FROM membership_audit WHERE project_id=p.project_id),1) AS acl
            FROM projects p JOIN workspaces w ON w.project_id=p.project_id
            WHERE w.workspace_id=? AND p.removed=0",
        ).bind(workspace.encode()).fetch_optional(&mut *tx).await?.ok_or(Error::Missing)?;
        let project = ProjectId::decode(row.try_get("project_id")?).ok_or(Failure::InvalidState)?;
        let access =
            locations::selected(&mut tx, &actor.user, role, project, &workspace.encode()).await?;
        let parent = self.2.clone().ok_or(Error::Forbidden)?;
        let reader = std::sync::Arc::new(locations::resolve(&mut tx, &parent, &access.id).await?);
        let scope = Scope {
            server,
            project,
            workspace,
            parent: row.try_get("parent_identity")?,
            root: reader.root.clone(),
            identity: reader.identity.clone(),
            revision: row.try_get("revision")?,
            acl: row.try_get("acl")?,
        };
        if scope.parent != parent.identity || access.id != workspace.encode() {
            return Err(Error::Forbidden);
        }
        tx.commit()
            .await
            .map_err(|e| Failure::Commit(Box::new(e)))?;
        Ok(Plan { scope, reader })
    }

    async fn project(
        &mut self,
        actor: &PasswordSession,
        op: Operation,
        clock: &Clock,
    ) -> ProjectResult<Output> {
        if let Operation::GitGate(gate) = op {
            return super::git::grant(self, actor, *gate, clock).await;
        }
        if let Operation::Published(result) = op {
            return super::git::record(self, actor, *result, clock).await;
        }
        if let Operation::Inspected(result) = op {
            return super::git::finish(self, actor, *result, clock).await;
        }
        if let Operation::Git(request) = op {
            return super::git::execute(self, actor, request, clock).await;
        }
        if let Operation::Worktree(plan) = op {
            return super::worktrees::execute(self, actor, plan, clock).await;
        }
        if self.3.is_none() && matches!(op, Operation::Import(_) | Operation::Histories(_)) {
            return super::imports::native::execute(self, actor, op, clock).await;
        }
        let resolved = if let Operation::Register { root, .. } = &op {
            let parent = self.2.clone().ok_or(Error::Forbidden)?;
            let path = root.clone();
            let permit = LOOKUPS.try_acquire().map_err(|_| Failure::Busy)?;
            let identity = tokio::task::spawn_blocking(move || {
                let _permit = permit;
                let ancestors = path
                    .match_indices('/')
                    .map(|(index, _)| parent.identify(&path[..index]))
                    .collect::<std::io::Result<Vec<_>>>()?;
                parent
                    .identify(&path)
                    .map(|id| (parent.identity.clone(), id, ancestors))
            })
            .await
            .map_err(|e| Failure::Storage(Box::new(e)))?;
            Some(identity)
        } else {
            None
        };
        let exposure = self.exposure();
        let mut tx = if matches!(op, Operation::List { .. }) {
            self.0.begin().await?
        } else {
            self.0.begin_with("BEGIN IMMEDIATE").await?
        };
        let now = clock()?;
        let (server, role) = current_authority(&mut tx, actor, now, exposure).await?;
        op.authorize(role)?;
        let mut audit = None;
        let result = match op {
            Operation::Onboard(request) => {
                let parent = self.2.clone().ok_or(Error::Forbidden)?;
                let grant = super::onboarding::grant(
                    &mut tx,
                    actor,
                    role,
                    server.clone(),
                    &parent,
                    &request,
                )
                .await?;
                Output::PlanSetup(Box::new(crate::application::login::onboarding::Plan {
                    request: *request,
                    grant,
                    host: std::sync::Arc::new(
                        crate::infrastructure::roots::inputs::setup::SetupHost(parent),
                    ),
                }))
            }
            Operation::Observed(obs) => {
                let parent = self.2.as_ref().ok_or(Error::Forbidden)?;
                let grant = super::onboarding::grant(
                    &mut tx,
                    actor,
                    role,
                    server.clone(),
                    parent,
                    &obs.request,
                )
                .await?;
                Output::Setup(Box::new(
                    super::onboarding::finish(&mut tx, actor, now, grant, *obs).await?,
                ))
            }
            Operation::GitGate(_)
            | Operation::Published(_)
            | Operation::Inspected(_)
            | Operation::Git(_)
            | Operation::Worktree(_) => {
                return Err(Error::Invalid);
            }
            Operation::Register { name, root, key } => {
                let resolved = resolved.ok_or(Failure::InvalidState)?;
                if let Some(row) = sqlx::query(
                    "SELECT p.project_id,p.name,p.revision,p.removed,p.root,
                    p.parent_identity,p.root_identity,w.workspace_id,
                    coalesce((SELECT max(acl_revision) FROM membership_audit WHERE project_id=p.project_id),1)
                    AS acl_revision FROM projects p
                    JOIN workspaces w ON p.project_id=w.project_id AND w.is_default=1
                    WHERE p.owner_id=? AND p.create_key=?",
                )
                .bind(&actor.user)
                .bind(&key)
                .fetch_optional(&mut *tx)
                .await?
                {
                    if row.try_get::<&str, _>("root")? != root
                        || row.try_get::<&str, _>("name")? != name
                    {
                        return Err(Error::Key);
                    }
                    let (parent, identity, _) = resolved.map_err(Error::Directory)?;
                    if row.try_get::<i64, _>("removed")? != 0
                        || row.try_get::<&str, _>("parent_identity")? != parent
                        || row.try_get::<&str, _>("root_identity")? != identity
                    {
                        return Err(Error::Conflict);
                    }
                    Output::Registered(project(&row)?)
                } else {
                    let (parent, identity, ancestors) = resolved.map_err(Error::Directory)?;
                    let id: String = sqlx::query_scalar(
                        "INSERT INTO projects(project_id,owner_id,name,
                        parent_identity,root,root_identity,create_key)
                        VALUES (lower(hex(randomblob(16))),?,?,?,?,?,?) ON CONFLICT DO NOTHING
                        RETURNING project_id",
                    )
                    .bind(&actor.user)
                    .bind(&name)
                    .bind(parent)
                    .bind(root)
                    .bind(identity)
                    .bind(key)
                    .fetch_optional(&mut *tx)
                    .await?
                    .ok_or(Error::Conflict)?;
                    for ancestor in ancestors {
                        one(sqlx::query("INSERT INTO project_ancestors VALUES (?,?)")
                            .bind(&id).bind(ancestor).execute(&mut *tx).await?.rows_affected())?;
                    }
                    let workspace: String = sqlx::query_scalar(
                        "INSERT INTO workspaces(workspace_id,project_id,is_default)
                        VALUES (lower(hex(randomblob(16))),?,1) RETURNING workspace_id",
                    )
                    .bind(&id)
                    .fetch_one(&mut *tx)
                    .await?;
                    let id = ProjectId::decode(&id).ok_or(Failure::InvalidState)?;
                    audit = Some(("project.register", id));
                    Output::Registered(Project {
                        id,
                        name,
                        workspace,
                        revision: 1,
                        acl_revision: 1,
                    })
                }
            }
            Operation::Remove { id, revision, key } => {
                let row = sqlx::query(
                    "SELECT revision,remove_key FROM projects WHERE project_id=? AND owner_id=?",
                )
                .bind(id.encode())
                .bind(&actor.user)
                .fetch_optional(&mut *tx)
                .await?
                .ok_or(Error::Missing)?;
                let current: i64 = row.try_get("revision")?;
                if let Some(previous) = row.try_get::<Option<String>, _>("remove_key")? {
                    if previous != key {
                        return Err(Error::Missing);
                    }
                    if revision != current - 1 {
                        return Err(Error::Key);
                    }
                } else {
                    if super::worktrees::in_use(&mut tx, id).await? {
                        return Err(Error::Busy);
                    }
                    if current != revision {
                        return Err(Error::Conflict);
                    }
                    one(sqlx::query(
                        "UPDATE projects SET removed=1,remove_key=?,revision=revision+1
                        WHERE project_id=? AND owner_id=? AND removed=0 AND revision=?",
                    )
                    .bind(key)
                    .bind(id.encode())
                    .bind(&actor.user)
                    .bind(revision)
                    .execute(&mut *tx)
                    .await?
                    .rows_affected())?;
                    audit = Some(("project.remove", id));
                }
                Output::Removed
            }
            Operation::List { after, limit } => {
                let rows=sqlx::query("SELECT p.project_id,p.name,p.revision,w.workspace_id,
                    coalesce((SELECT max(acl_revision) FROM membership_audit WHERE project_id=p.project_id),1)
                    AS acl_revision
                    FROM projects p JOIN workspaces w ON p.project_id=w.project_id AND w.is_default=1
                    LEFT JOIN project_members m ON m.project_id=p.project_id AND m.user_id=?
                    WHERE (p.owner_id=? OR m.user_id IS NOT NULL) AND p.removed=0 AND p.project_id>? ORDER BY p.project_id LIMIT ?")
                    .bind(&actor.user).bind(&actor.user).bind(after.map(ProjectId::encode).unwrap_or_default())
                    .bind(i64::from(limit)+1).fetch_all(&mut *tx).await?;
                let page = rows
                    .iter()
                    .take(limit as usize)
                    .map(project)
                    .collect::<ProjectResult<Vec<_>>>()?;
                let next = if rows.len() > limit as usize {
                    page.last().map(|p| p.id)
                } else {
                    None
                };
                Output::Listed(page, next)
            }
            Operation::SaveProfile(input) => {
                let access =
                    membership::workspace(&mut tx, &actor.user, role, input.project).await?;
                if !access.owner || !access.execute {
                    return Err(Error::Forbidden);
                }
                super::profiles::save(&mut tx, actor, &server, now, input).await?
            }
            Operation::Import(input) => {
                let access =
                    membership::workspace(&mut tx, &actor.user, role, input.project).await?;
                if !access.owner {
                    return Err(Error::Forbidden);
                }
                if access.id != input.workspace.encode() {
                    return Err(Error::Missing);
                }
                let catalog = access.catalog(role, self.3)?;
                super::imports::associate(&mut tx, actor, &server, now, input, &catalog).await?
            }
            Operation::Histories(id) => {
                let access = membership::workspace(&mut tx, &actor.user, role, id).await?;
                if !access.owner {
                    return Err(Error::Forbidden);
                }
                let catalog = access.catalog(role, self.3)?;
                // Only immutable in-memory indexes may be read in this transaction.
                Output::Histories(super::history::list(id, &catalog)?)
            }
            Operation::Profiles(id, selection) => {
                let access = membership::workspace(&mut tx, &actor.user, role, id).await?;
                let catalog = access.catalog(role, self.3)?;
                let admin = access.owner && role.is_admin();
                let managed = super::profiles::list(&mut tx, id).await?;
                match selection {
                    Some((id, model)) => {
                        if let Some(profile) = catalog.find(&id, &model) {
                            Output::Profile(profile)
                        } else {
                            Output::Managed(
                                managed
                                    .into_iter()
                                    .find(|p| p.alias.id() == id && p.launch.model() == model)
                                    .ok_or(Error::Missing)?,
                                admin,
                            )
                        }
                    }
                    None => Output::Profiles(catalog, managed, admin),
                }
            }
            op @ (Operation::Worktrees(id) | Operation::Workspaces(id)) => {
                let list = matches!(op, Operation::Workspaces(_));
                let access = membership::workspace(&mut tx, &actor.user, role, id).await?;
                if !access.git_write && !list {
                    return Err(Error::Forbidden);
                }
                // Match the removal scope. Registrations cannot attest to current disk state.
                let rows = sqlx::query(
                    "SELECT t.workspace_id,branch,oid,
                     EXISTS(SELECT 1 FROM sessions WHERE workspace_id=t.workspace_id)
                       OR EXISTS(SELECT 1 FROM coding_opens WHERE workspace_id=t.workspace_id) AS busy
                     FROM managed_worktrees t
                     WHERE project_id=? AND (user_id=? OR ?) AND ? ORDER BY workspace_id LIMIT 33",
                )
                .bind(id.encode())
                .bind(&actor.user)
                .bind(access.owner)
                .bind(access.git_write)
                .fetch_all(&mut *tx)
                .await?;
                if rows.len() > 32 {
                    return Err(Failure::InvalidState.into());
                }
                let mut trees = Vec::with_capacity(rows.len());
                for row in rows {
                    let branch: String = row.try_get("branch")?;
                    let oid: String = row.try_get("oid")?;
                    if !crate::domain::workspace::valid_branch(&branch, &oid) {
                        return Err(Failure::InvalidState.into());
                    }
                    trees.push(crate::application::login::projects::RegisteredWorktree {
                        busy: row.try_get("busy")?,
                        workspace: WorkspaceId::decode(row.try_get("workspace_id")?)
                            .ok_or(Failure::InvalidState)?,
                        branch,
                        oid,
                    });
                }
                if list {
                    // Signal potential contention to executors without listing
                    // other users, conversations or counts.
                    let busy = access.execute && sqlx::query_scalar::<_,bool>(
                        "SELECT EXISTS(SELECT 1 FROM sessions s WHERE s.workspace_id=?1
                            AND NOT EXISTS(SELECT 1 FROM archived_sessions a WHERE a.session_id=s.session_id))
                        OR EXISTS(SELECT 1 FROM coding_opens o WHERE o.workspace_id=?1
                            AND NOT EXISTS(SELECT 1 FROM sessions s WHERE s.session_id=o.session_id))",
                    ).bind(&access.id).fetch_one(&mut *tx).await?;
                    let root = if access.execute || access.owner {
                        Some(
                            sqlx::query_scalar("SELECT root FROM projects WHERE project_id=?")
                                .bind(id.encode())
                                .fetch_one(&mut *tx)
                                .await?,
                        )
                    } else {
                        None
                    };
                    Output::Workspaces {
                        root,
                        primary: access,
                        busy,
                        trees,
                    }
                } else {
                    Output::Worktrees(trees)
                }
            }
            Operation::GitWriteCheck(id, workspace) => {
                let access =
                    locations::selected(&mut tx, &actor.user, role, id, &workspace).await?;
                if !access.git_write {
                    return Err(Error::Forbidden);
                }
                Output::WriteCheck(access.overlap)
            }
            Operation::Membership(change) => {
                membership::change(&mut tx, actor, &server, now, change).await?
            }
        };
        if let Some((action, id)) = audit {
            one(sqlx::query("INSERT INTO project_audit(event_id,recorded_at,server_id,user_id,device_id,
                request_id,action,project_id,outcome) VALUES(randomblob(16),?,?,?,?,randomblob(16),?,?,'success')")
                .bind(now).bind(server).bind(&actor.user).bind(actor.binding.device.as_slice())
                .bind(action).bind(id.encode()).execute(&mut *tx).await?.rows_affected())?;
        }
        tx.commit()
            .await
            .map_err(|e| Failure::Commit(Box::new(e)))?;
        Ok(result)
    }
}
