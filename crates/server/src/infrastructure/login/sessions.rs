//! Check the caller, workspace and current profile policy in one transaction.
//! Creation never launches a process or submits conversation content.

mod archive;

use super::{
    Store, authorization::current_authority, membership, parameters, step_up::one, writers,
};
use crate::application::login::{
    Clock, Failure, PasswordSession,
    projects::{Error, ProjectResult, Scope, Workspace},
    sessions::{Create, Operation, Output, Session, SessionStore},
};
use crate::domain::{
    authorization::{ProjectId, Role, SessionId, WorkspaceId},
    profiles::{Fixture, Profile},
};
use sha2::{Digest, Sha256};
use sqlx::{Connection, Row, SqliteConnection, sqlite::SqliteRow};

struct Access<'a> {
    actor: &'a PasswordSession,
    role: Role,
    fixture: Option<Fixture>,
}

impl SessionStore for Store {
    async fn sessions(
        &mut self,
        actor: &PasswordSession,
        op: Operation,
        clock: &Clock,
    ) -> ProjectResult<Output> {
        let exposure = self.exposure();
        let mut tx = if matches!(op, Operation::Recovery(..)) {
            self.0.begin().await?
        } else {
            self.0.begin_with("BEGIN IMMEDIATE").await?
        };
        let now = clock()?;
        let (server, role) = current_authority(&mut tx, actor, now, exposure).await?;
        let access = Access {
            actor,
            role,
            fixture: self.3,
        };
        let result = match op {
            Operation::Transition(input) => access.transition(&mut tx, &server, now, input).await?,
            Operation::Create(input) => {
                Output::Created(access.create(&mut tx, &server, now, input).await?)
            }
            Operation::Preview(id, turn) => {
                writers::authorize(&mut tx, actor, id, clock, exposure, self.3).await?;
                let (effective, restart) = parameters::resolve(&mut tx, &id.encode(), turn).await?;
                Output::Preview(effective, restart)
            }
            Operation::Recovery(id, page) => {
                let session = access
                    .read(&mut tx, Some(id), None, None, 1)
                    .await?
                    .pop()
                    .ok_or(Error::Missing)?;
                Output::Recovery(Box::new(
                    super::replay::read(&mut tx, server, session, page).await?,
                ))
            }
            Operation::Detail(id) => {
                let mut page = access.read(&mut tx, Some(id), None, None, 1).await?;
                Output::Detail(page.pop().ok_or(Error::Missing)?)
            }
            Operation::List {
                workspace,
                after,
                limit,
            } => {
                let mut page = access
                    .read(
                        &mut tx,
                        None,
                        workspace,
                        after,
                        limit.checked_add(1).ok_or(Error::Invalid)?,
                    )
                    .await?;
                let next = if page.len() > usize::from(limit) {
                    page.pop();
                    page.last().map(|s| s.id)
                } else {
                    None
                };
                Output::Listed(page, next)
            }
        };
        tx.commit()
            .await
            .map_err(|e| Failure::Commit(Box::new(e)))?;
        Ok(result)
    }
}

impl Access<'_> {
    async fn create(
        &self,
        db: &mut SqliteConnection,
        server: &str,
        now: i64,
        input: Create,
    ) -> ProjectResult<Session> {
        let workspace_id = input.workspace.encode();
        let project: String = sqlx::query_scalar(
            "SELECT project_id FROM workspaces WHERE workspace_id=? AND is_default=1",
        )
        .bind(&workspace_id)
        .fetch_optional(&mut *db)
        .await?
        .ok_or(Error::Missing)?;
        let project = ProjectId::decode(&project).ok_or(Failure::InvalidState)?;
        let workspace = membership::workspace(db, &self.actor.user, self.role, project).await?;
        if workspace.id != workspace_id {
            return Err(Error::Missing);
        }
        let catalog = workspace.catalog(self.role, self.fixture)?;
        let selected = input.profile.as_str();
        let (model, revision) =
            if let Some(profile) = catalog.profiles().find(|p| p.id() == selected) {
                if input.model.as_ref().is_some_and(|m| m != profile.model()) {
                    return Err(Error::Missing);
                }
                profile.ready().map_err(|_| Error::Conflict)?;
                (profile.model(), Profile::REVISION)
            } else {
                let p = super::profiles::list(db, project)
                    .await?
                    .into_iter()
                    .find(|p| p.alias.id() == selected)
                    .ok_or(Error::Missing)?;
                (p.launch.model(), p.revision)
            };
        if input.model.as_ref().is_some_and(|m| m != model) {
            return Err(Error::Missing);
        }
        if input.profile_revision.is_some_and(|v| v != revision) {
            return Err(Error::Conflict);
        }
        if input.overrides.is_some() && selected != "mock" && !selected.starts_with("mock-") {
            return Err(Error::Unsupported);
        }
        let settings = input.overrides.unwrap_or_default();
        let key = Sha256::digest(input.key.as_bytes());
        if let Some(previous) =
            sqlx::query("SELECT session_id,workspace_id,title,profile_id,profile_revision,model,revision,last_seq,
                EXISTS(SELECT 1 FROM archived_sessions a WHERE a.session_id=sessions.session_id) AS archived
                FROM sessions WHERE owner_id=? AND create_key=?")
                .bind(&self.actor.user)
                .bind(key.as_slice())
                .fetch_optional(&mut *db)
                .await?
        {
            if previous.try_get::<&str, _>("workspace_id")? != workspace_id
                || previous.try_get::<&str, _>("title")? != input.title
                || previous.try_get::<&str, _>("profile_id")? != selected
                || previous.try_get::<i64, _>("profile_revision")? != revision
                || previous.try_get::<&str, _>("model")? != model
                || parameters::session(db, previous.try_get("session_id")?).await? != settings
            {
                return Err(Error::Key);
            }
            return project_row(&previous, true);
        }
        if selected == "rpi-probe"
            && sqlx::query_scalar::<_, bool>(
                "SELECT EXISTS(SELECT 1 FROM sessions WHERE profile_id='rpi-probe')",
            )
            .fetch_one(&mut *db)
            .await?
        {
            return Err(Error::Conflict);
        }
        let row = sqlx::query(
            "INSERT INTO sessions(session_id,owner_id,workspace_id,title,profile_id,
             profile_revision,model,created_at,create_key)
            VALUES(lower(hex(randomblob(16))),?,?,?,?,?,?,?,?) RETURNING
             session_id,workspace_id,title,profile_id,profile_revision,model,revision,last_seq,0 AS archived",
        )
        .bind(&self.actor.user)
        .bind(workspace_id)
        .bind(input.title)
        .bind(selected)
        .bind(revision)
        .bind(model)
        .bind(now)
        .bind(key.as_slice())
        .fetch_one(&mut *db)
        .await?;
        let session = project_row(&row, true)?;
        parameters::save(db, &session.id.encode(), settings).await?;
        one(sqlx::query(
            "INSERT INTO session_creation_audit(session_id,event_id,request_id,recorded_at,
             server_id,user_id,device_id,action,outcome,reason)
            VALUES(?,randomblob(16),randomblob(16),?,?,?,?,'session.create','success','private')",
        )
        .bind(session.id.encode())
        .bind(now)
        .bind(server)
        .bind(&self.actor.user)
        .bind(self.actor.binding.device.as_slice())
        .execute(db)
        .await?
        .rows_affected())?;
        Ok(session)
    }

    async fn read(
        &self,
        db: &mut SqliteConnection,
        id: Option<SessionId>,
        workspace: Option<WorkspaceId>,
        after: Option<SessionId>,
        limit: u8,
    ) -> ProjectResult<Vec<Session>> {
        let mut query = sqlx::QueryBuilder::<sqlx::Sqlite>::new(
            "SELECT s.session_id,s.workspace_id,s.title,s.profile_id,s.profile_revision,
             s.model,s.revision,s.last_seq,p.owner_id AS creator,m.scope,
             EXISTS(SELECT 1 FROM archived_sessions a WHERE a.session_id=s.session_id) AS archived,
             EXISTS(SELECT 1 FROM profile_versions v WHERE v.project_id=w.project_id AND v.profile_id=s.profile_id
                 AND v.revision=s.profile_revision AND v.model=s.model AND v.executable='mock') AS managed
             FROM sessions s
            JOIN workspaces w ON w.workspace_id=s.workspace_id
            JOIN projects p ON p.project_id=w.project_id AND p.removed=0
            LEFT JOIN project_members m ON m.project_id=p.project_id AND m.user_id=s.owner_id
            WHERE (p.owner_id=s.owner_id OR m.user_id IS NOT NULL) AND s.owner_id=",
        );
        query.push_bind(&self.actor.user);
        // This synthetic source grants its archived content only to the
        // administrator who owns the project while the grant is installed.
        query
            .push(" AND (s.profile_id<>'rpi-history' OR (p.owner_id=s.owner_id AND ")
            .push_bind(self.role.is_admin() && self.fixture.is_some_and(Fixture::has_history))
            .push("))");
        if let Some(id) = id {
            query.push(" AND s.session_id=").push_bind(id.encode());
        } else {
            if let Some(workspace) = workspace {
                query
                    .push(" AND s.workspace_id=")
                    .push_bind(workspace.encode());
            }
            query
                .push(" AND s.session_id>")
                .push_bind(after.map(SessionId::encode).unwrap_or_default());
            query.push(" ORDER BY s.session_id LIMIT ").push_bind(limit);
        }
        let rows = query.build().fetch_all(db).await?;
        rows.iter()
            .map(|row| {
                let owner = row.try_get::<&str, _>("creator")? == self.actor.user;
                let scope = if owner {
                    Scope::ExecuteAndGitWrite
                } else {
                    Scope::decode(row.try_get("scope")?).ok_or(Failure::InvalidState)?
                };
                let profile: &str = row.try_get("profile_id")?;
                let model: &str = row.try_get("model")?;
                let managed = row.try_get::<bool, _>("managed")?;
                let revision = row.try_get::<i64, _>("profile_revision")?;
                let visible = Workspace::allowed_profiles(
                    scope.can_execute(self.role),
                    owner,
                    self.role,
                    self.fixture,
                )
                .is_ok_and(|catalog| {
                    managed
                        || (profile == "rpi-history"
                            && model == "model-a"
                            && revision == 1
                            && catalog.fixture.is_some_and(Fixture::has_history))
                        || (catalog.find(profile, model).is_some() && revision == Profile::REVISION)
                });
                project_row(row, visible)
            })
            .collect()
    }
}

fn project_row(row: &SqliteRow, visible: bool) -> ProjectResult<Session> {
    Ok(Session {
        id: SessionId::decode(row.try_get("session_id")?).ok_or(Failure::InvalidState)?,
        workspace: WorkspaceId::decode(row.try_get("workspace_id")?)
            .ok_or(Failure::InvalidState)?,
        title: row.try_get("title")?,
        revision: row.try_get("revision")?,
        last_seq: row.try_get("last_seq")?,
        archived: row.try_get("archived")?,
        execution: if visible {
            Some((
                row.try_get("profile_id")?,
                row.try_get("profile_revision")?,
                row.try_get("model")?,
            ))
        } else {
            None
        },
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    #[tokio::test(flavor = "current_thread")]
    async fn corrupt_stored_ids_never_escape() -> sqlx::Result<()> {
        let mut db = SqliteConnection::connect("sqlite::memory:").await?;
        let good = "0123456789abcdef0123456789abcdef";
        let bad = "z".repeat(32);
        for (session, workspace) in [(good, bad.as_str()), (bad.as_str(), good)] {
            let row=sqlx::query("SELECT ? AS session_id,? AS workspace_id,'Test' AS title,1 AS revision,0 AS last_seq")
              .bind(session).bind(workspace).fetch_one(&mut db).await?;
            assert!(matches!(
                project_row(&row, false),
                Err(Error::Login(Failure::InvalidState))
            ));
        }
        db.close().await
    }
}
