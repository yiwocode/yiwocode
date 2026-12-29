//! Check the caller, workspace and current profile policy in one transaction.
//! Creation never launches a process or submits conversation content.

mod archive;
pub(super) mod attachments;
mod capabilities;
mod changes;
pub(super) mod handoff;
pub(super) mod preflight;
mod restore;
mod shares;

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
    type Reader = crate::infrastructure::mock::native::Reader;
    async fn capability_plan(
        &mut self,
        actor: &PasswordSession,
        session: SessionId,
        clock: &Clock,
    ) -> ProjectResult<crate::application::login::capabilities::Plan> {
        capabilities::plan(self, actor, session, clock).await
    }

    async fn native_reader(
        &mut self,
        actor: &PasswordSession,
        session: SessionId,
        clock: &Clock,
    ) -> ProjectResult<crate::application::login::native::Target<Self::Reader>> {
        let exposure = self.exposure();
        let mut tx = self.0.begin().await?;
        writers::authorize(&mut tx, actor, session, clock, exposure, self.3).await?;
        let id = session.encode();
        let row = sqlx::query(
            "SELECT b.binding_id,b.profile_id,b.profile_revision,s.revision
             FROM sessions s JOIN active_bindings b USING(session_id)
             WHERE s.session_id=? AND b.namespace='mock-local' AND b.native_id=CASE b.since_revision WHEN 1 THEN s.session_id ELSE b.binding_id END
             AND NOT EXISTS(SELECT 1 FROM archived_sessions a WHERE a.session_id=s.session_id)",
        )
        .bind(&id)
        .fetch_optional(&mut *tx)
        .await?
        .ok_or(Error::Conflict)?;
        let (launch, _) = parameters::resolve(&mut tx, &id, Default::default()).await?;
        let target = crate::application::login::native::Target {
            binding: row.try_get("binding_id")?,
            revision: row.try_get("revision")?,
            profile: row.try_get("profile_id")?,
            profile_revision: row.try_get("profile_revision")?,
            adapter: crate::infrastructure::mock::native::Reader(launch),
        };
        tx.commit()
            .await
            .map_err(|e| Failure::Commit(Box::new(e)))?;
        Ok(target)
    }

    async fn handoff_plan(
        &mut self,
        actor: &PasswordSession,
        query: &crate::application::login::handoff::Query,
        clock: &Clock,
    ) -> ProjectResult<crate::application::login::handoff::Plan> {
        handoff::plan(self, actor, query, clock).await
    }

    async fn input_plan(
        &mut self,
        actor: &PasswordSession,
        query: &crate::application::login::preflight::Query,
        clock: &Clock,
    ) -> ProjectResult<crate::application::login::preflight::Plan> {
        preflight::plan(self, actor, query, clock).await
    }
    async fn sessions(
        &mut self,
        actor: &PasswordSession,
        op: Operation,
        clock: &Clock,
    ) -> ProjectResult<Output> {
        let exposure = self.exposure();
        let mut tx = if matches!(
            op,
            Operation::List { .. }
                | Operation::Detail(_)
                | Operation::TurnChanges(..)
                | Operation::Changes(..)
                | Operation::Recovery(..)
                | Operation::Display(..)
                | Operation::Download(..)
        ) {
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
        let mut release = match &op {
            Operation::Transition(input)
                if input.action == crate::application::login::sessions::Action::Archive =>
            {
                Some(input.session)
            }
            _ => None,
        };
        let result = match op {
            Operation::LookupUpload(session, key) => {
                writers::authorize(&mut tx, actor, session, clock, exposure, self.3).await?;
                access.lookup_upload(&mut tx, &server, session, key).await?
            }
            Operation::RemoveUpload(session, id) => {
                writers::authorize(&mut tx, actor, session, clock, exposure, self.3).await?;
                access.remove_upload(&mut tx, &server, session, id).await?
            }
            Operation::Upload(session, object, key, revision) => {
                writers::authorize(&mut tx, actor, session, clock, exposure, self.3).await?;
                attachments::audience(&mut tx, session, revision, object.media()).await?;
                access
                    .upload(&mut tx, &server, now, session, object, key)
                    .await?
            }
            Operation::Download(session, id, offset) => {
                access.download(&mut tx, session, id, offset).await?
            }
            Operation::Share(input) => access.share(&mut tx, &server, now, input).await?,
            Operation::Members(id) => access.members(&mut tx, id).await?,
            Operation::Transition(input) => {
                let (out, changed) = access
                    .transition(&mut tx, &server, now, input, None)
                    .await?;
                if !changed {
                    release = None;
                }
                out
            }
            Operation::Coding(_) => return Err(Error::Unsupported),
            Operation::Create(input) => {
                Output::Created(access.create(&mut tx, &server, now, input).await?)
            }
            Operation::Preview(id, turn) => {
                writers::authorize(&mut tx, actor, id, clock, exposure, self.3).await?;
                let (effective, restart) = parameters::resolve(&mut tx, &id.encode(), turn).await?;
                Output::Preview(effective, restart)
            }
            Operation::Changes(id, _) | Operation::TurnChanges(id) => {
                let session = access
                    .read(&mut tx, Some(id), None, None, 1)
                    .await?
                    .pop()
                    .ok_or(Error::Missing)?;
                if let Operation::Changes(_, after) = op {
                    changes::read(&mut tx, &session, after).await?
                } else {
                    changes::turns(&mut tx, &session).await?
                }
            }
            Operation::Recovery(id, _) | Operation::Display(id, _, _) => {
                let (page, kinds) = match op {
                    Operation::Recovery(_, page) => (page, Vec::new()),
                    Operation::Display(_, page, kinds) => (page, kinds),
                    _ => return Err(Error::Invalid),
                };
                let session = access
                    .read(&mut tx, Some(id), None, None, 1)
                    .await?
                    .pop()
                    .ok_or(Error::Missing)?;
                let mut recovery =
                    super::replay::read(&mut tx, server, session, page, &actor.user, kinds, now)
                        .await?;
                super::replay::display::thinking(&mut tx, &mut recovery, &actor.user, now, &self.4)
                    .await?;
                if let Some(frame) = &mut recovery.display {
                    frame
                        .attach_reading(|command| {
                            self.4.active.iter().find_map(|run| run.reading(command))
                        })
                        .ok_or(Failure::InvalidState)?;
                }
                Output::Recovery(Box::new(recovery))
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
        if let Some(id) = release {
            self.4.release_acp(id);
        }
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
        if sqlx::query_scalar::<_, bool>(
            "SELECT EXISTS(SELECT 1 FROM coding_opens WHERE owner_id=? AND create_key=?)",
        )
        .bind(&self.actor.user)
        .bind(key.as_slice())
        .fetch_one(&mut *db)
        .await?
        {
            return Err(Error::Key);
        }
        if let Some(previous) = sqlx::query(
            "SELECT session_id,workspace_id,title,profile_id,profile_revision,model
                FROM sessions WHERE owner_id=? AND create_key=?",
        )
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
            let id =
                SessionId::decode(previous.try_get("session_id")?).ok_or(Failure::InvalidState)?;
            return self
                .read(db, Some(id), None, None, 1)
                .await?
                .pop()
                .ok_or(Error::Missing);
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
             session_id,workspace_id,title,profile_id,profile_revision,model,revision,last_seq,0 AS archived,NULL AS shared_revision",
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
        // The common exact owner read needs no grant history. Fall back
        // within this transaction and merge both sources before list paging.
        let rows = if let Some(id) = id {
            let owned = self
                .query(false)
                .push(" AND s.session_id=")
                .push_bind(id.encode())
                .build()
                .fetch_all(&mut *db)
                .await?;
            if owned.is_empty() {
                self.query(true)
                    .push(" AND s.session_id=")
                    .push_bind(id.encode())
                    .build()
                    .fetch_all(db)
                    .await?
            } else {
                owned
            }
        } else {
            let mut query = self.query(true);
            if let Some(workspace) = workspace {
                query
                    .push(" AND s.workspace_id=")
                    .push_bind(workspace.encode());
            }
            query
                .push(" AND s.session_id>")
                .push_bind(after.map(SessionId::encode).unwrap_or_default());
            query.push(" ORDER BY s.session_id LIMIT ").push_bind(limit);
            query.build().fetch_all(db).await?
        };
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
                // A view includes the session's immutable binding summary.
                // It grants no catalog or execution access.
                let visible = row.try_get::<Option<i64>, _>("shared_revision")?.is_some()
                    || Workspace::allowed_profiles(
                        scope.can_execute(self.role)
                            && (row.try_get::<bool, _>("is_default")?
                                || scope.can_write_git(self.role)),
                        owner,
                        self.role,
                        self.fixture,
                    )
                    .is_ok_and(|catalog| {
                        managed
                            || super::coding::namespace(profile).is_some()
                            || (profile == "rpi-history"
                                && model == "model-a"
                                && revision == 1
                                && catalog.fixture.is_some_and(Fixture::has_history))
                            || (catalog.find(profile, model).is_some()
                                && revision == Profile::REVISION)
                    });
                let mut session = project_row(row, visible)?;
                if !row.try_get::<bool, _>("is_default")? {
                    session.project = Some(
                        ProjectId::decode(row.try_get("project_id")?)
                            .ok_or(Failure::InvalidState)?,
                    );
                }
                if visible && session.shared_revision.is_none() {
                    if id.is_none() {
                        session.updated_at = Some(row.try_get("updated_at")?);
                    }
                    session.activity = row.try_get("activity")?;
                }
                Ok(session)
            })
            .collect()
    }

    fn query(&self, include_views: bool) -> sqlx::QueryBuilder<sqlx::Sqlite> {
        let mut query = sqlx::QueryBuilder::new(
            "WITH permitted(session_id,shared_revision) AS (
                SELECT session_id,NULL FROM sessions WHERE owner_id=",
        );
        query.push_bind(&self.actor.user);
        if include_views {
            query.push(" UNION ALL SELECT session_id,acl_revision FROM current_session_views WHERE target_id=")
                .push_bind(&self.actor.user);
        }
        query.push(")
            SELECT w.project_id,w.is_default,s.session_id,s.workspace_id,s.title,b.profile_id,b.profile_revision,
             COALESCE((SELECT recorded_at FROM events e WHERE e.session_id=s.session_id AND e.seq=s.last_seq),s.created_at) AS updated_at,
             b.model,s.revision,s.last_seq,p.owner_id AS creator,m.scope,permitted.shared_revision,
             (SELECT state FROM turns t WHERE t.session_id=s.session_id
                AND state NOT IN ('completed','interrupted','failed','closed')) AS activity,
             EXISTS(SELECT 1 FROM archived_sessions a WHERE a.session_id=s.session_id) AS archived,
             EXISTS(SELECT 1 FROM profile_versions v WHERE v.project_id=w.project_id AND v.profile_id=b.profile_id
                 AND v.revision=b.profile_revision AND v.model=b.model AND v.executable='mock') AS managed
             FROM permitted JOIN sessions s USING(session_id) JOIN active_bindings b USING(session_id)
            JOIN workspaces w ON w.workspace_id=s.workspace_id
            JOIN projects p ON p.project_id=w.project_id AND p.removed=0
            LEFT JOIN project_members m ON m.project_id=p.project_id AND m.user_id=",
        );
        query
            .push_bind(&self.actor.user)
            .push(" WHERE (p.owner_id=")
            .push_bind(&self.actor.user)
            .push(" OR m.user_id IS NOT NULL)");
        // Imported content requires the installed host grant in addition
        // to administrator ownership or a current explicit session view.
        query
            .push(" AND (s.profile_id<>'rpi-history' OR (p.owner_id=s.owner_id AND ")
            .push_bind(self.fixture.is_some_and(Fixture::has_history))
            .push(" AND (permitted.shared_revision IS NOT NULL OR ")
            .push_bind(self.role.is_admin())
            .push(")))");
        query
    }
}

pub(super) fn project_row(row: &SqliteRow, visible: bool) -> ProjectResult<Session> {
    Ok(Session {
        project: None,
        id: SessionId::decode(row.try_get("session_id")?).ok_or(Failure::InvalidState)?,
        workspace: WorkspaceId::decode(row.try_get("workspace_id")?)
            .ok_or(Failure::InvalidState)?,
        title: row.try_get("title")?,
        revision: row.try_get("revision")?,
        last_seq: row.try_get("last_seq")?,
        updated_at: None,
        activity: None,
        archived: row.try_get("archived")?,
        shared_revision: row.try_get("shared_revision")?,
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
