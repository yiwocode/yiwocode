//! Rebuild the same authorized plan before and after local I/O.
use super::super::locations;
use super::{
    Clock, Error, Failure, PasswordSession, ProjectId, ProjectResult, Store, attachments,
    current_authority, membership, parameters, writers,
};
use crate::application::login::preflight::{Plan, Query, Source, Target, WorkspaceReader};
use sha2::{Digest, Sha256};
use sqlx::{Connection, Row};
use std::sync::Arc;

pub(super) async fn plan(
    store: &mut Store,
    actor: &PasswordSession,
    query: &Query,
    clock: &Clock,
) -> ProjectResult<Plan> {
    let context = Context::new(store);
    let mut tx = store.0.begin().await?;
    let (plan, _) = load(&mut tx, actor, query, clock, &context, false).await?;
    tx.commit()
        .await
        .map_err(|e| Failure::Commit(Box::new(e)))?;
    Ok(plan)
}

pub(in crate::infrastructure::login) struct Context {
    exposure: crate::domain::login::Exposure,
    fixture: Option<crate::domain::profiles::Fixture>,
    parent: Option<Arc<crate::infrastructure::roots::Parent>>,
}

impl Context {
    pub(in crate::infrastructure::login) fn new(store: &Store) -> Self {
        Self {
            exposure: store.exposure(),
            fixture: store.3,
            parent: store.2.clone(),
        }
    }
}

// The caller owns the transaction, including any additional projection.
pub(super) async fn load(
    tx: &mut sqlx::SqliteConnection,
    actor: &PasswordSession,
    query: &Query,
    clock: &Clock,
    context: &Context,
    native_handoff: bool,
) -> ProjectResult<(Plan, ProjectId)> {
    let exposure = context.exposure;
    let (server, role) = current_authority(&mut *tx, actor, clock()?, exposure).await?;
    writers::authorize(
        &mut *tx,
        actor,
        query.session,
        clock,
        exposure,
        context.fixture,
    )
    .await?;
    let session = query.session.encode();
    let row=sqlx::query("SELECT s.workspace_id,s.revision,b.binding_id,b.profile_id,b.profile_revision,
        p.project_id,p.parent_identity,p.root,p.root_identity,p.revision AS project_revision,
        coalesce((SELECT max(acl_revision) FROM membership_audit WHERE project_id=p.project_id),1) AS acl
        FROM sessions s JOIN active_bindings b USING(session_id)
        JOIN workspaces w ON w.workspace_id=s.workspace_id JOIN projects p ON p.project_id=w.project_id
        WHERE s.session_id=? AND NOT EXISTS(SELECT 1 FROM archived_sessions WHERE session_id=s.session_id)")
        .bind(&session).fetch_optional(&mut *tx).await?.ok_or(Error::Conflict)?;
    let project = ProjectId::decode(row.try_get("project_id")?).ok_or(Failure::InvalidState)?;
    let launch = if native_handoff {
        let parent = context.parent.as_ref().ok_or(Error::Forbidden)?;
        let location = locations::resolve(&mut *tx, parent, row.try_get("workspace_id")?).await?;
        location.verify_checkout().map_err(Error::Worktree)?;
        parent
            .coding_path(&location.root, &location.identity)
            .map_err(Error::Worktree)?;
        // No Mock overrides apply. The native model and effort are pinned separately by the transfer manifest.
        crate::domain::profiles::Launch::default()
    } else {
        parameters::resolve(&mut *tx, &session, query.settings)
            .await?
            .0
    };
    let mut scope = Sha256::new();
    scope.update(server.as_bytes());
    scope.update(session.as_bytes());
    scope.update(actor.binding.device);
    scope.update(actor.version.to_be_bytes());
    for key in [
        "project_id",
        "workspace_id",
        "parent_identity",
        "root_identity",
        "root",
    ] {
        let value: &str = row.try_get(key)?;
        scope.update((value.len() as u64).to_be_bytes());
        scope.update(value.as_bytes());
    }
    for key in ["project_revision", "acl"] {
        scope.update(row.try_get::<i64, _>(key)?.to_be_bytes());
    }
    let target = Target {
        binding: row.try_get("binding_id")?,
        profile: row.try_get("profile_id")?,
        profile_revision: row.try_get("profile_revision")?,
        revision: row.try_get("revision")?,
        launch,
        scope: scope.finalize().into(),
    };
    let mut uploads = Vec::new();
    let mut total = 0;
    let mut reader: Option<Arc<dyn WorkspaceReader>> = None;
    for source in &query.sources {
        match source {
            Source::Upload(id, _) => {
                let upload = attachments::load(&mut *tx, query.session, *id).await?;
                total += upload.content().len();
                if total > crate::application::login::preflight::TOTAL {
                    return Err(Error::Invalid);
                }
                uploads.push(upload);
            }
            Source::Project(_) if reader.is_none() => {
                let parent = context.parent.clone().ok_or(Error::Forbidden)?;
                let workspace = membership::workspace(&mut *tx, &actor.user, role, project).await?;
                if parent.identity != row.try_get::<&str, _>("parent_identity")?
                    || workspace.overlap
                {
                    return Err(Error::Forbidden);
                }
                reader = Some(Arc::new(
                    locations::resolve(&mut *tx, &parent, row.try_get("workspace_id")?).await?,
                ));
            }
            Source::Project(_) => {}
        }
    }
    Ok((
        Plan {
            target,
            uploads,
            reader,
        },
        project,
    ))
}
