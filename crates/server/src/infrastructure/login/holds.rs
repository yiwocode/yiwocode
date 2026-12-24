//! A hold and its audit entry share the write transaction. A release
//! restores scheduling eligibility only, never ownership or a dispatch grant.
use super::{
    Store,
    sessions::{handoff::load, preflight::Context},
    step_up::one,
};
use crate::{
    application::login::{
        Clock, Failure, PasswordSession,
        holds::{HoldStore, LIMIT, Reservation, TTL, Token},
        projects::{Error, ProjectResult},
    },
    domain::handoff::Mode,
};
use sqlx::{Connection, Row, SqliteConnection};

pub(super) async fn require_free(db: &mut SqliteConnection, id: &str) -> ProjectResult<()> {
    if sqlx::query_scalar::<_, bool>(
        "SELECT EXISTS(SELECT 1 FROM handoff_holds WHERE session_id=?1) OR EXISTS(SELECT 1 FROM unresolved_handoffs WHERE session_id=?1)",
    )
    .bind(id)
    .fetch_one(&mut *db)
    .await?
    {
        return Err(Error::Busy);
    }
    Ok(())
}

async fn record(db: &mut SqliteConnection, id: &str, action: &str, now: i64) -> ProjectResult<()> {
    one(sqlx::query("INSERT INTO handoff_log(session_id,revision,user_id,device_id,action,recorded_at)
        SELECT h.session_id,s.revision,h.user_id,h.device_id,?,? FROM handoff_holds h JOIN sessions s USING(session_id) WHERE h.session_id=?")
        .bind(action).bind(now).bind(id).execute(&mut *db).await?.rows_affected())?;
    Ok(())
}

pub(super) async fn release(
    db: &mut SqliteConnection,
    id: &str,
    action: &str,
    now: i64,
) -> ProjectResult<i64> {
    let revision = sqlx::query_scalar(
        "UPDATE sessions SET revision=revision+1 WHERE session_id=? RETURNING revision",
    )
    .bind(id)
    .fetch_one(&mut *db)
    .await?;
    record(db, id, action, now).await?;
    one(sqlx::query("DELETE FROM handoff_holds WHERE session_id=?")
        .bind(id)
        .execute(&mut *db)
        .await?
        .rows_affected())?;
    Ok(revision)
}

pub(super) async fn restart(db: &mut SqliteConnection, clock: &Clock) -> ProjectResult<()> {
    let mut tx = db.begin_with("BEGIN IMMEDIATE").await?;
    let ids: Vec<String> = sqlx::query_scalar("SELECT session_id FROM handoff_holds")
        .fetch_all(&mut *tx)
        .await?;
    for id in ids {
        release(&mut tx, &id, "restart", clock()?).await?;
    }
    tx.commit()
        .await
        .map_err(|e| Failure::Commit(Box::new(e)))?;
    Ok(())
}

impl HoldStore for Store {
    async fn reserve_preview(
        &mut self,
        actor: &PasswordSession,
        request: Reservation<'_>,
        clock: &Clock,
    ) -> ProjectResult<i64> {
        let context = Context::new(self);
        let mut tx = self.0.begin_with("BEGIN IMMEDIATE").await?;
        let id = request.query.inputs.session.encode();
        require_free(&mut tx, &id).await?;
        let fresh = load(&mut tx, actor, request.query, clock, &context).await?;
        if fresh.inputs.target != request.current.inputs.target
            || fresh.history != request.current.history
        {
            return Err(Error::Conflict);
        }
        if sqlx::query_scalar::<_, i64>("SELECT count(*) FROM handoff_holds")
            .fetch_one(&mut *tx)
            .await?
            >= LIMIT as i64
        {
            return Err(Error::Busy);
        }
        let now = clock()?;
        let end = now.saturating_add(TTL).min(actor.expires_at());
        if end <= now {
            return Err(Error::Expired);
        }
        let mode = match request.query.mode {
            Mode::Summary(_) => "Summary",
            Mode::Empty => "Empty",
            Mode::Full(_) => "Full",
        };
        let target = &fresh.history.destination;
        one(sqlx::query("UPDATE sessions SET revision=revision+1 WHERE session_id=? AND revision=? AND revision<9007199254740990")
            .bind(&id).bind(fresh.inputs.target.revision).execute(&mut *tx).await?.rows_affected())?;
        one(sqlx::query("INSERT INTO handoff_holds(session_id,revision,token_hash,digest,user_id,device_id,login_id,
            source_binding,project_id,project_revision,acl_revision,share_revision,target_profile,target_revision,mode,created_at,expires_at)
            SELECT s.session_id,s.revision,?,?,s.owner_id,?,?,b.binding_id,p.project_id,p.revision,
            coalesce((SELECT max(acl_revision) FROM membership_audit WHERE project_id=p.project_id),1),?,?,?,?,?,?
            FROM sessions s JOIN active_bindings b USING(session_id) JOIN workspaces w ON w.workspace_id=s.workspace_id
            JOIN projects p ON p.project_id=w.project_id WHERE s.session_id=? AND s.owner_id=?")
            .bind(request.token.as_slice()).bind(request.digest.as_slice()).bind(actor.binding.device.as_slice()).bind(&actor.login_id)
            .bind(fresh.history.share_revision).bind(&target.profile).bind(target.revision).bind(mode).bind(now).bind(end).bind(&id).bind(&actor.user)
            .execute(&mut *tx).await?.rows_affected())?;
        record(&mut tx, &id, "previewed", now).await?;
        tx.commit()
            .await
            .map_err(|e| Failure::Commit(Box::new(e)))?;
        Ok(end)
    }

    async fn release_preview(
        &mut self,
        actor: &PasswordSession,
        session: &str,
        token: Token,
        revision: i64,
        cancel: bool,
        clock: &Clock,
    ) -> ProjectResult<i64> {
        let mut tx = self.0.begin_with("BEGIN IMMEDIATE").await?;
        let expires:i64=sqlx::query_scalar("SELECT expires_at FROM handoff_holds WHERE session_id=? AND token_hash=? AND revision=?
            AND user_id=? AND login_id=? AND device_id=?")
            .bind(session).bind(token.as_slice()).bind(revision).bind(&actor.user).bind(&actor.login_id).bind(actor.binding.device.as_slice())
            .fetch_optional(&mut *tx).await?.ok_or(Error::Expired)?;
        let now = clock()?;
        if cancel && super::current_account(&mut tx, actor, now).await?.is_none() {
            return Err(Error::Forbidden);
        }
        let action = if now >= expires {
            "expired"
        } else if cancel {
            "cancelled"
        } else {
            "invalidated"
        };
        let next = release(&mut tx, session, action, now).await?;
        tx.commit()
            .await
            .map_err(|e| Failure::Commit(Box::new(e)))?;
        if now >= expires {
            return Err(Error::Expired);
        }
        Ok(next)
    }

    async fn sweep_previews(
        &mut self,
        expected: &[(Token, Token)],
        clock: &Clock,
    ) -> ProjectResult<Vec<Token>> {
        let mut tx = self.0.begin_with("BEGIN IMMEDIATE").await?;
        let now = clock()?;
        let rows=sqlx::query("SELECT h.session_id,h.token_hash,h.digest,h.created_at,h.expires_at,
            (s.revision=h.revision AND s.owner_id=h.user_id AND b.binding_id=h.source_binding
            AND p.revision=h.project_revision AND p.removed=0
            AND h.acl_revision=coalesce((SELECT max(acl_revision) FROM membership_audit WHERE project_id=p.project_id),1)
            AND h.share_revision=(SELECT revision FROM session_access_versions WHERE session_id=h.session_id)
            AND (h.target_profile IN ('mock','rpi','claude') OR EXISTS(SELECT 1 FROM current_profiles c WHERE c.project_id=h.project_id
                AND c.profile_id=h.target_profile AND c.revision=h.target_revision))
            AND EXISTS(SELECT 1 FROM device_families f JOIN users u USING(user_id)
                WHERE f.user_id=h.user_id AND f.login_id=h.login_id AND f.device_id=h.device_id
                AND f.revoked_at IS NULL AND f.expires_at>? AND f.credential_version=u.credential_version)) AS valid
            FROM handoff_holds h JOIN sessions s USING(session_id) JOIN active_bindings b USING(session_id)
            JOIN projects p ON p.project_id=h.project_id")
            .bind(now).fetch_all(&mut *tx).await?;
        let mut live = Vec::new();
        for row in rows {
            let token: Token = row
                .try_get::<Vec<u8>, _>("token_hash")?
                .try_into()
                .map_err(|_| Failure::InvalidState)?;
            let digest: Token = row
                .try_get::<Vec<u8>, _>("digest")?
                .try_into()
                .map_err(|_| Failure::InvalidState)?;
            let action = if now < row.try_get("created_at")? || now >= row.try_get("expires_at")? {
                "expired"
            } else if !row.try_get::<bool, _>("valid")? || !expected.contains(&(token, digest)) {
                "invalidated"
            } else {
                live.push(token);
                continue;
            };
            release(&mut tx, row.try_get("session_id")?, action, now).await?;
        }
        tx.commit()
            .await
            .map_err(|e| Failure::Commit(Box::new(e)))?;
        Ok(live)
    }
}
