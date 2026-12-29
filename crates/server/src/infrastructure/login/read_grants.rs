//! Login-scoped read consent. Bind every change and attempt to current authority.
//! An older grant never resurfaces after revocation or a scope change.
use super::{Store, commands::decisions, settings, step_up::one, writers};
use crate::{
    application::login::{
        Clock, Failure, PasswordSession,
        commands::Intent,
        projects::{Error, ProjectResult},
        read_grants::{Access, Change, ReadGrantStore, Scope},
    },
    domain::authorization::SessionId,
};
use sqlx::{Connection, Row, SqliteConnection};

async fn access(db: &mut SqliteConnection, id: &str, login: &[u8]) -> ProjectResult<Access> {
    let policy = settings::current(db).await?;
    let row=sqlx::query("SELECT s.revision,b.binding_id,b.namespace,b.profile_id,p.revision AS project,v.revision AS acl,
        g.version,g.mode,o.path,
        g.acl_revision=v.revision AND g.binding_id=b.binding_id AND g.project_revision=p.revision AND g.policy_revision=?3
        AND NOT EXISTS(SELECT 1 FROM session_transitions t WHERE t.session_id=s.session_id
            AND t.action='archive' AND t.revision>g.session_revision) AS valid,
        NOT EXISTS(SELECT 1 FROM current_session_views a WHERE a.session_id=s.session_id) AS private_scope,
        (SELECT r.request_id FROM live_requests r JOIN optional_reads a USING(request_id)
          JOIN commands c USING(command_id) WHERE r.session_id=s.session_id AND c.login_id=?2) AS pending
        FROM sessions s JOIN active_bindings b USING(session_id)
        JOIN workspaces w USING(workspace_id) JOIN projects p USING(project_id)
        JOIN session_access_versions v USING(session_id)
        JOIN current_responders u ON u.session_id=s.session_id AND u.target_id=s.owner_id AND u.approve=1
        LEFT JOIN read_grants g ON g.session_id=s.session_id AND g.login_id=?2
          AND g.version=(SELECT max(version) FROM read_grants WHERE session_id=?1 AND login_id=?2)
        LEFT JOIN optional_reads o ON o.request_id=g.prompt
        WHERE s.session_id=?1
          AND NOT EXISTS(SELECT 1 FROM archived_sessions t WHERE t.session_id=s.session_id)")
        .bind(id).bind(login).bind(policy.revision()).fetch_optional(db).await?.ok_or(Error::Forbidden)?;
    let (provider, namespace) =
        super::coding::binding(row.try_get("profile_id")?).ok_or(Error::Forbidden)?;
    if namespace != row.try_get::<&str, _>("namespace")? || !provider.optional_reads() {
        return Err(Error::Forbidden);
    }
    let enabled = policy.optional_reads() && row.try_get::<bool, _>("private_scope")?;
    let valid = enabled && row.try_get::<Option<bool>, _>("valid")? == Some(true);
    let mode = row.try_get::<Option<&str>, _>("mode")?;
    Ok(Access {
        binding: row.try_get("binding_id")?,
        revision: row.try_get("revision")?,
        version: row.try_get::<Option<i64>, _>("version")?.unwrap_or(0),
        acl: row.try_get("acl")?,
        project: row.try_get("project")?,
        policy: policy.revision(),
        enabled,
        file: if valid && mode == Some("file") {
            Some(row.try_get("path")?)
        } else {
            None
        },
        workspace: valid && mode == Some("workspace"),
        pending: row.try_get("pending")?,
    })
}

impl ReadGrantStore for Store {
    async fn read_grants(
        &mut self,
        actor: &PasswordSession,
        session: SessionId,
        change: Option<Change>,
        clock: &Clock,
    ) -> ProjectResult<Access> {
        let exposure = self.exposure();
        let mut tx = self
            .0
            .begin_with(if change.is_some() {
                "BEGIN IMMEDIATE"
            } else {
                "BEGIN"
            })
            .await?;
        let server = writers::authorize(&mut tx, actor, session, clock, exposure, self.3).await?;
        let id = session.encode();
        let before = access(&mut tx, &id, &actor.login_id).await?;
        let Some(change) = change else {
            tx.rollback().await?;
            return Ok(before);
        };
        if change.binding != before.binding
            || change.revision != before.revision
            || change.policy != before.policy
            || change.acl != before.acl
            || change.project != before.project
            || change.version != before.version
        {
            return Err(Error::Conflict);
        }
        let now = clock()?;
        let (mode, prompt) = match &change.scope {
            Scope::Ask => ("ask", None),
            _ if !before.enabled => return Err(Error::Forbidden),
            Scope::Workspace => ("workspace", None),
            Scope::File(submission) => {
                let Intent::Respond {
                    id: prompt,
                    approval: true,
                } = &submission.intent
                else {
                    return Err(Error::Invalid);
                };
                if before.pending.as_ref() != Some(prompt)
                    || submission.session != session
                    || submission.expected_revision != before.revision
                {
                    return Err(Error::Conflict);
                }
                decisions::respond(
                    &mut tx,
                    actor,
                    &server,
                    session,
                    &submission.request,
                    Some(submission),
                    now,
                )
                .await?;
                ("file", Some(prompt))
            }
        };
        one(sqlx::query("INSERT INTO read_grants(session_id,login_id,user_id,device_id,acl_revision,version,binding_id,project_revision,policy_revision,session_revision,mode,prompt,recorded_at)
            VALUES(?,?,?,?,?,?,?,?,?,?,?,?,?)").bind(&id).bind(&actor.login_id).bind(&actor.user).bind(actor.binding.device.as_slice()).bind(before.acl).bind(before.version+1).bind(&before.binding)
            .bind(before.project).bind(before.policy).bind(before.revision).bind(mode).bind(prompt).bind(now)
            .execute(&mut *tx).await?.rows_affected())?;
        let after = access(&mut tx, &id, &actor.login_id).await?;
        tx.commit().await.map_err(super::commit_failure)?;
        Ok(after)
    }
}

pub(super) struct Attempt<'a> {
    pub session: SessionId,
    pub login: &'a [u8],
    pub command: &'a str,
    pub ordinal: u64,
    pub path: &'a str,
    pub now: i64,
}

// Called under the dispatch lock after target, holder, turn and device checks.
pub(super) async fn attempt(db: &mut SqliteConnection, op: Attempt<'_>) -> ProjectResult<bool> {
    let id = op.session.encode();
    let grant = match access(db, &id, op.login).await {
        Ok(value) => value,
        Err(Error::Forbidden) => return Ok(false),
        Err(error) => return Err(error),
    };
    if !grant.workspace && grant.file.as_deref() != Some(op.path) {
        return Ok(false);
    }
    let ordinal = i64::try_from(op.ordinal).map_err(|_| Failure::InvalidState)?;
    one(sqlx::query("INSERT INTO read_attempts(command_id,ordinal,session_id,login_id,version,recorded_at)
        SELECT command_id,?,session_id,login_id,?,? FROM commands WHERE command_id=? AND session_id=? AND login_id=? AND binding_id=?")
        .bind(ordinal).bind(grant.version).bind(op.now).bind(op.command).bind(&id).bind(op.login).bind(grant.binding)
        .execute(db).await?.rows_affected())?;
    Ok(true)
}

#[cfg(test)]
mod tests {
    use super::{Attempt, attempt};
    use crate::domain::authorization::SessionId;
    use sqlx::{Connection, Executor, SqliteConnection};

    #[tokio::test]
    async fn file_grants_do_not_follow_other_logins_or_changed_authority()
    -> Result<(), Box<dyn std::error::Error>> {
        let mut db = SqliteConnection::connect("sqlite::memory:").await?;
        db.execute("CREATE TABLE sessions(session_id,owner_id,workspace_id,revision);
          CREATE TABLE active_bindings(session_id,binding_id,namespace,profile_id);
          CREATE TABLE session_access_versions(session_id,revision);
          CREATE TABLE workspaces(workspace_id,project_id);
          CREATE TABLE projects(project_id,revision);
          CREATE TABLE current_responders(session_id,target_id,approve);
          CREATE TABLE current_session_views(session_id);
          CREATE TABLE session_transitions(session_id,action,revision);
          CREATE TABLE archived_sessions(session_id);
          CREATE TABLE live_requests(session_id,request_id,command_id);
          CREATE TABLE commands(command_id TEXT PRIMARY KEY,session_id,login_id,binding_id);
          CREATE TABLE settings_revisions(revision,overrides);
          CREATE TABLE optional_reads(request_id,path);
          CREATE TABLE read_grants(session_id,login_id,version,binding_id,project_revision,policy_revision,acl_revision,session_revision,mode,prompt);
          CREATE TABLE read_attempts(command_id,ordinal,session_id,login_id,version,recorded_at,PRIMARY KEY(command_id,ordinal));
          INSERT INTO sessions VALUES(printf('%032d',1),'owner','work',7);
          INSERT INTO active_bindings SELECT session_id,'b','pi-native','pi' FROM sessions;
          INSERT INTO session_access_versions SELECT session_id,1 FROM sessions;
          INSERT INTO workspaces VALUES('work','project');
          INSERT INTO projects VALUES('project',1);
          INSERT INTO current_responders SELECT session_id,'owner',1 FROM sessions;
          INSERT INTO commands SELECT 'turn',session_id,x'01','b' FROM sessions;
          INSERT INTO optional_reads VALUES('read','src/main.rs');
          INSERT INTO read_grants SELECT session_id,x'01',1,'b',1,1,1,7,'file','read' FROM sessions;").await?;
        let op = || Attempt {
            session: SessionId::decode("00000000000000000000000000000001").unwrap(),
            command: "turn",
            ordinal: 1,
            login: &[1],
            path: "src/main.rs",
            now: 100,
        };
        assert!(
            !attempt(
                &mut db,
                Attempt {
                    login: &[2],
                    ..op()
                }
            )
            .await?
        );
        assert!(
            !attempt(
                &mut db,
                Attempt {
                    path: "main.rs",
                    ..op()
                }
            )
            .await?
        );
        for change in [
            "UPDATE current_responders SET approve=0",
            "UPDATE active_bindings SET binding_id='other'",
            "UPDATE projects SET revision=2",
            "UPDATE session_access_versions SET revision=2",
            "INSERT INTO session_transitions SELECT session_id,'archive',8 FROM sessions",
            "INSERT INTO current_session_views SELECT session_id FROM sessions",
            "INSERT INTO settings_revisions VALUES(2,'{}')",
            "INSERT INTO read_grants SELECT session_id,x'01',2,'b',1,1,1,7,'ask',NULL FROM sessions",
        ] {
            let mut tx = db.begin().await?;
            tx.execute(change).await?;
            assert!(!attempt(&mut tx, op()).await?);
            tx.rollback().await?;
        }
        assert!(attempt(&mut db, op()).await?);
        assert!(attempt(&mut db, op()).await.is_err());
        let count: i64 = sqlx::query_scalar("SELECT count(*) FROM read_attempts")
            .fetch_one(&mut db)
            .await?;
        assert_eq!(count, 1);
        Ok(())
    }
}
