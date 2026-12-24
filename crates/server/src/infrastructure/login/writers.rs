//! Writer ownership is keyed by the native namespace and history identifier.
//! Every update checks both the acquisition generation and the opaque holder.

use super::{Store, authorization::current_authority, membership};
use crate::application::login::{
    Clock, Failure, PasswordSession,
    projects::{Error, ProjectResult},
    writers::{WriterLease, WriterStore},
};
use crate::domain::{
    authorization::{ProjectId, SessionId},
    login::Exposure,
    profiles::{Fixture, Profile},
};
use sqlx::{Connection, Row, SqliteConnection};

pub(super) async fn authorize(
    db: &mut SqliteConnection,
    actor: &PasswordSession,
    id: SessionId,
    clock: &Clock,
    exposure: Exposure,
    fixture: Option<Fixture>,
) -> ProjectResult<String> {
    let (server, role) = current_authority(db, actor, clock()?, exposure).await?;
    let row = sqlx::query(
        "SELECT w.project_id,w.workspace_id,b.profile_id,b.profile_revision,b.model,
          EXISTS(SELECT 1 FROM history_imports h WHERE h.session_id=s.session_id) AS imported
         FROM sessions s JOIN workspaces w ON w.workspace_id=s.workspace_id
         JOIN active_bindings b ON b.session_id=s.session_id
         WHERE s.session_id=? AND s.owner_id=?",
    )
    .bind(id.encode())
    .bind(&actor.user)
    .fetch_optional(&mut *db)
    .await?
    .ok_or(Error::Missing)?;
    let project = ProjectId::decode(row.try_get("project_id")?).ok_or(Failure::InvalidState)?;
    let workspace =
        super::locations::selected(db, &actor.user, role, project, row.try_get("workspace_id")?)
            .await?;
    if workspace.id != row.try_get::<&str, _>("workspace_id")? {
        return Err(Error::Forbidden);
    }
    let catalog = workspace.catalog(role, fixture)?;
    if let Some(namespace) = super::coding::namespace(row.try_get("profile_id")?) {
        if workspace.overlap
            || !workspace.execute
            || (row.try_get::<bool, _>("imported")? && (!workspace.owner || !role.is_admin()))
        {
            return Err(Error::Forbidden);
        }
        let bound:bool=sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM active_coding o JOIN active_bindings b USING(session_id,profile_id,profile_revision,model)
           WHERE o.session_id=? AND o.owner_id=? AND o.workspace_id=? AND b.namespace=?)")
           .bind(id.encode()).bind(&actor.user).bind(&workspace.id).bind(namespace).fetch_one(&mut *db).await?;
        return if bound {
            Ok(server)
        } else {
            Err(Error::Forbidden)
        };
    }
    if super::profiles::pinned(db, project, &row).await?.is_some() {
        return Ok(server);
    }
    if row.try_get::<i64, _>("profile_revision")? != Profile::REVISION {
        return Err(Error::Forbidden);
    }
    catalog
        .find(row.try_get("profile_id")?, row.try_get("model")?)
        .ok_or(Error::Missing)?
        .ready()
        .map_err(|_| Error::Conflict)?;
    Ok(server)
}

impl WriterStore for Store {
    async fn claim(
        &mut self,
        actor: &PasswordSession,
        id: SessionId,
        clock: &Clock,
    ) -> ProjectResult<WriterLease> {
        let exposure = self.exposure();
        let mut tx = self.0.begin_with("BEGIN IMMEDIATE").await?;
        authorize(&mut tx, actor, id, clock, exposure, self.3).await?;
        let lease = reserve(&mut tx, id, actor.login_id.clone()).await?;
        tx.commit()
            .await
            .map_err(|e| Failure::Commit(Box::new(e)))?;
        Ok(lease)
    }

    async fn advance(
        &mut self,
        actor: &PasswordSession,
        lease: &WriterLease,
        position: i64,
        clock: &Clock,
    ) -> ProjectResult<()> {
        let exposure = self.exposure();
        let mut tx = self.0.begin_with("BEGIN IMMEDIATE").await?;
        authorize(&mut tx, actor, lease.session, clock, exposure, self.3).await?;
        let changed = sqlx::query(
            "UPDATE native_leases SET position=? WHERE position<? AND generation=? AND holder=?
             AND (namespace,native_id,binding_id) IN
             (SELECT namespace,native_id,binding_id FROM active_bindings AS binding WHERE session_id=?)",
        )
        .bind(position)
        .bind(position)
        .bind(lease.generation)
        .bind(lease.holder.as_slice())
        .bind(lease.session.encode())
        .execute(&mut *tx)
        .await?;
        if changed.rows_affected() != 1 {
            return Err(Error::Conflict);
        }
        tx.commit()
            .await
            .map_err(|e| Failure::Commit(Box::new(e)))?;
        Ok(())
    }

    async fn release_writer(&mut self, lease: &WriterLease) -> ProjectResult<()> {
        // Cleanup must remain possible after revocation, but only for this exact holder.
        let mut tx = self.0.begin_with("BEGIN IMMEDIATE").await?;
        let changed = sqlx::query(
            "UPDATE native_leases SET holder=NULL,binding_id=NULL WHERE generation=? AND holder=?
             AND (namespace,native_id,binding_id) IN
             (SELECT namespace,native_id,binding_id FROM active_bindings AS binding WHERE session_id=?)",
        )
        .bind(lease.generation)
        .bind(lease.holder.as_slice())
        .bind(lease.session.encode())
        .execute(&mut *tx)
        .await?;
        if changed.rows_affected() != 1 {
            return Err(Error::Conflict);
        }
        tx.commit()
            .await
            .map_err(|e| Failure::Commit(Box::new(e)))?;
        Ok(())
    }
}

pub(super) async fn reserve(
    db: &mut SqliteConnection,
    id: SessionId,
    login: Vec<u8>,
) -> ProjectResult<WriterLease> {
    super::holds::require_free(db, &id.encode()).await?;
    let row = sqlx::query(
        "INSERT INTO native_leases(namespace,native_id,binding_id,generation,holder)
             SELECT namespace,native_id,binding_id,1,randomblob(16) FROM active_bindings AS binding WHERE session_id=?
             AND NOT EXISTS (SELECT 1 FROM archived_sessions a WHERE a.session_id=binding.session_id)
             AND NOT EXISTS (SELECT 1 FROM turns t JOIN bindings other ON other.session_id=t.session_id
                 WHERE other.namespace=binding.namespace AND other.native_id=binding.native_id
                 AND t.state='unknown')
             ON CONFLICT(namespace,native_id) DO UPDATE SET binding_id=excluded.binding_id,
                generation=native_leases.generation+1,holder=excluded.holder
             WHERE native_leases.holder IS NULL AND native_leases.generation<9223372036854775807
             RETURNING generation,holder",
    )
    .bind(id.encode())
    .fetch_optional(db)
    .await?
    .ok_or(Error::Conflict)?;
    let lease = WriterLease {
        session: id,
        login,
        generation: row.try_get("generation")?,
        holder: row
            .try_get::<&[u8], _>("holder")?
            .try_into()
            .map_err(|_| Failure::InvalidState)?,
    };
    Ok(lease)
}

async fn authorize_rpi(
    db: &mut SqliteConnection,
    actor: &PasswordSession,
    selection: &crate::application::login::rpi::Selection<'_>,
    clock: &Clock,
    exposure: Exposure,
) -> ProjectResult<()> {
    let profile = selection.profile;
    let (_, role) = current_authority(db, actor, clock()?, exposure).await?;
    let workspace = membership::workspace(db, &actor.user, role, profile.project).await?;
    if !role.is_admin() || !workspace.owner || !workspace.execute || workspace.overlap {
        return Err(Error::Forbidden);
    }
    let matched: bool = sqlx::query_scalar(
        "SELECT EXISTS(SELECT 1 FROM sessions s JOIN bindings b USING(session_id)
             WHERE s.session_id=? AND s.owner_id=? AND s.workspace_id=?
             AND b.profile_id=? AND b.profile_revision=? AND b.model=?
             AND b.namespace=? AND b.native_id=?)",
    )
    .bind(selection.session.encode())
    .bind(&actor.user)
    .bind(workspace.id)
    .bind(&selection.key)
    .bind(profile.revision)
    .bind(profile.target.model)
    .bind(profile.target.namespace)
    .bind(selection.history)
    .fetch_one(db)
    .await?;
    if !matched {
        return Err(Error::Forbidden);
    }
    Ok(())
}

impl crate::application::login::rpi::RpiStore for Store {
    async fn verify_rpi(
        &mut self,
        actor: &PasswordSession,
        selection: crate::application::login::rpi::Selection<'_>,
        lease: &WriterLease,
        clock: &Clock,
    ) -> ProjectResult<()> {
        let exposure = self.exposure();
        let mut tx = self.0.begin().await?;
        authorize_rpi(&mut tx, actor, &selection, clock, exposure).await?;
        let current: bool = sqlx::query_scalar(
            "SELECT EXISTS(SELECT 1 FROM native_leases n
            JOIN bindings b USING(binding_id,namespace,native_id)
            WHERE b.session_id=? AND n.holder=? AND n.generation=?)",
        )
        .bind(selection.session.encode())
        .bind(lease.holder.as_slice())
        .bind(lease.generation)
        .fetch_one(&mut *tx)
        .await?;
        if !current {
            return Err(Error::Conflict);
        }
        tx.commit().await?;
        Ok(())
    }

    async fn reserve_rpi(
        &mut self,
        actor: &PasswordSession,
        selection: crate::application::login::rpi::Selection<'_>,
        clock: &Clock,
    ) -> ProjectResult<WriterLease> {
        let exposure = self.exposure();
        let mut tx = self.0.begin_with("BEGIN IMMEDIATE").await?;
        authorize_rpi(&mut tx, actor, &selection, clock, exposure).await?;
        let lease = reserve(&mut tx, selection.session, actor.login_id.clone()).await?;
        tx.commit()
            .await
            .map_err(|e| Failure::Commit(Box::new(e)))?;
        Ok(lease)
    }
}
