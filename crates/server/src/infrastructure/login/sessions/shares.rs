//! Only the current owner can list or change grants. The latest immutable
//! action for a target determines its grant, subject to live membership.
use super::*;
use crate::application::login::sessions::Share;

const MAX_VIEWS: i64 = 100;

impl Access<'_> {
    async fn owner_revision(&self, db: &mut SqliteConnection, id: SessionId) -> ProjectResult<i64> {
        let session = self
            .read(db, Some(id), None, None, 1)
            .await?
            .pop()
            .ok_or(Error::Missing)?;
        if session.shared_revision.is_some() {
            return Err(Error::Missing);
        }
        if self.role == Role::Viewer || session.execution.is_none() {
            return Err(Error::Forbidden);
        }
        Ok(
            sqlx::query_scalar("SELECT revision FROM session_access_versions WHERE session_id=?")
                .bind(id.encode())
                .fetch_one(db)
                .await?,
        )
    }

    pub(super) async fn members(
        &self,
        db: &mut SqliteConnection,
        id: SessionId,
    ) -> ProjectResult<Output> {
        let revision = self.owner_revision(db, id).await?;
        let targets = sqlx::query_as(
            "SELECT target_id,approve FROM current_session_views LEFT JOIN current_responders USING(session_id,target_id,acl_revision)
            WHERE session_id=? ORDER BY target_id LIMIT ?",
        )
        .bind(id.encode())
        .bind(MAX_VIEWS)
        .fetch_all(&mut *db)
        .await?;
        let imported=self.role.is_admin() && sqlx::query_scalar::<_,bool>("SELECT EXISTS(SELECT 1 FROM history_imports h JOIN sessions s USING(session_id) JOIN active_bindings b USING(session_id) WHERE s.profile_id='rpi' AND h.session_id=? AND b.namespace IN ('rpi-native','claude-native'))").bind(id.encode()).fetch_one(db).await?;
        Ok(Output::Members(revision, targets, imported))
    }

    pub(super) async fn share(
        &self,
        db: &mut SqliteConnection,
        server: &str,
        now: i64,
        input: Share,
    ) -> ProjectResult<Output> {
        let current = self.owner_revision(db, input.session).await?;
        if input.target == self.actor.user {
            return Err(Error::Forbidden);
        }
        let id = input.session.encode();
        let next = input
            .revision
            .checked_add(1)
            .filter(|v| *v <= 9_007_199_254_740_991)
            .ok_or(Error::Conflict)?;
        let key = Sha256::digest(input.key);
        let action = if input.grant {
            "share.view"
        } else {
            "share.revoke"
        };
        let output = if input.grant {
            Output::Granted(next)
        } else {
            Output::Revoked
        };
        let existing:Option<Option<bool>>=sqlx::query_scalar("SELECT approve FROM current_session_views
        LEFT JOIN current_responders USING(session_id,target_id,acl_revision) WHERE session_id=? AND target_id=?")
        .bind(&id).bind(&input.target).fetch_optional(&mut *db).await?;
        let desired = input.grant.then_some(input.control);
        if let Some(previous) = sqlx::query(
            "SELECT target_id,acl_revision,action,approve FROM session_shares LEFT JOIN session_controls USING(session_id,acl_revision)
             WHERE session_id=? AND user_id=? AND request_key=?",
        )
        .bind(&id)
        .bind(&self.actor.user)
        .bind(key.as_slice())
        .fetch_optional(&mut *db)
        .await?
        {
            if previous.try_get::<&str, _>("target_id")? != input.target
                || previous.try_get::<i64, _>("acl_revision")? != next
                || previous.try_get::<Option<bool>,_>("approve")? != input.control
                || previous.try_get::<&str, _>("action")? != action
            {
                return Err(Error::Key);
            }
            if current != next || existing != desired {
                return Err(Error::Conflict);
            }
            return Ok(output);
        }
        if current != input.revision || existing == desired {
            return Err(Error::Conflict);
        }
        if input.grant && existing.is_none() {
            let count: i64 =
                sqlx::query_scalar("SELECT count(*) FROM current_session_views WHERE session_id=?")
                    .bind(&id)
                    .fetch_one(&mut *db)
                    .await?;
            if count >= MAX_VIEWS {
                return Err(Error::Busy);
            }
        }
        // Derive both subjects and project membership in the writer transaction.
        let change = sqlx::query(
            "INSERT INTO session_shares(session_id,acl_revision,project_revision,user_id,target_id,owner_version,
             target_version,action,event_id,request_id,request_key,outcome,server_id,device_id,recorded_at)
             SELECT s.session_id,?,coalesce((SELECT max(acl_revision) FROM membership_audit WHERE project_id=p.project_id),1),
             owner.user_id,target.user_id,owner.credential_version,target.credential_version,?,
             randomblob(16),randomblob(16),?,'success',?,?,?
             FROM sessions s JOIN workspaces w USING(workspace_id) JOIN projects p USING(project_id)
             JOIN users owner ON owner.user_id=s.owner_id
             JOIN users target ON target.user_id=?
             JOIN password_policy tp ON tp.user_id=target.user_id AND tp.disabled=0
             WHERE s.session_id=? AND s.owner_id=? AND p.removed=0
             AND (s.profile_id IN ('mock','codex','codex-1','codex-2') OR s.profile_id GLOB 'mock-*' OR s.profile_id='rpi-history' OR (s.profile_id='rpi' AND ? AND EXISTS(SELECT 1 FROM history_imports h WHERE h.session_id=s.session_id)))
             AND (p.owner_id=target.user_id OR EXISTS(SELECT 1 FROM project_members m
                   WHERE m.project_id=p.project_id AND m.user_id=target.user_id))",
        ).bind(next).bind(action).bind(key.as_slice()).bind(server)
            .bind(self.actor.binding.device.as_slice()).bind(now).bind(input.target)
            .bind(&id).bind(&self.actor.user).bind(input.control.is_none() && self.role.is_admin()).execute(&mut *db).await?;
        if change.rows_affected() != 1 {
            return Err(Error::Missing);
        }
        if let Some(approve) = input.control {
            sqlx::query(
                "INSERT INTO session_controls(session_id,acl_revision,approve) VALUES(?,?,?)",
            )
            .bind(&id)
            .bind(next)
            .bind(approve)
            .execute(&mut *db)
            .await?;
            check_control(db, &id, next).await?;
        }
        Ok(output)
    }
}

async fn check_control(db: &mut SqliteConnection, id: &str, revision: i64) -> ProjectResult<()> {
    if sqlx::query_scalar(
        "SELECT EXISTS(SELECT 1 FROM current_responders WHERE session_id=? AND acl_revision=?)",
    )
    .bind(id)
    .bind(revision)
    .fetch_one(db)
    .await?
    {
        Ok(())
    } else {
        Err(Error::Forbidden)
    }
}
