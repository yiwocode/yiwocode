//! Pin the source command and its seal on every side of the native write.
//! A replay checks the original coordinates even if the source has advanced.
use super::{
    Error, Failure, PasswordSession, ProjectResult, Selection, SessionId, SqliteConnection,
};
use crate::infrastructure::{pi::live::SealedBranch, roots::Parent};
use sha2::{Digest, Sha256};
use sqlx::Row;
use std::path::Path;

#[derive(PartialEq, Eq)]
pub(super) struct Source {
    pub command: String,
    pub revision: i64,
    pub position: Option<u32>,
    pub branch: SealedBranch,
}

pub(super) async fn resolve(
    db: &mut SqliteConnection,
    actor: &PasswordSession,
    selection: &Selection,
    parent: &Parent,
    cwd: &Path,
) -> ProjectResult<Option<Source>> {
    let input = &selection.input;
    let prior = sqlx::query(
        "SELECT c.session_id,c.binding_id,f.source_revision,f.position FROM sessions s
        LEFT JOIN pi_branches f ON f.session_id=s.session_id
        LEFT JOIN commands c ON c.command_id=f.command_id WHERE s.owner_id=? AND s.create_key=?",
    )
    .bind(&actor.user)
    .bind(Sha256::digest(input.key.as_bytes()).as_slice())
    .fetch_optional(&mut *db)
    .await?;
    if let Some(row) = prior {
        match (
            &selection.origin,
            row.try_get::<Option<&str>, _>("session_id")?,
        ) {
            (None, None) => (),
            (Some(origin), Some(session))
                if session == origin.session.encode()
                    && origin.binding == row.try_get::<&str, _>("binding_id")?
                    && origin.position == row.try_get::<Option<u32>, _>("position")?
                    && origin.revision == row.try_get::<i64, _>("source_revision")? => {}
            _ => return Err(Error::Key),
        }
        return Ok(None);
    }
    let Some(origin) = &selection.origin else {
        return Ok(None);
    };
    let row = sqlx::query(
        "WITH sources AS (
          SELECT *, 'pi' AS profile FROM pi_branch_sources
          UNION ALL
          SELECT s.owner_id,s.workspace_id,s.session_id,s.revision,b.binding_id,b.native_id,b.model,
              b.profile_revision,x.effort,x.directory,c.command_id,h.digest,'rpi'
          FROM sessions s JOIN active_bindings b USING(session_id)
          JOIN active_coding x USING(session_id,owner_id,workspace_id)
          JOIN native_leases n ON n.namespace=b.namespace AND n.native_id=b.native_id
          JOIN commands c ON b.binding_id=c.binding_id AND c.session_id=s.session_id
          JOIN dispatch_attempts a ON a.command_id=c.command_id AND a.generation=n.generation
          JOIN pi_history h ON h.command_id=c.command_id
          WHERE b.namespace='rpi-native' AND b.profile_id='rpi' AND x.profile_id=b.profile_id
            AND x.profile_revision=b.profile_revision AND x.model=b.model
            AND NOT EXISTS(SELECT 1 FROM history_imports i WHERE i.session_id=s.session_id AND b.since_revision=1)
            AND NOT EXISTS(SELECT 1 FROM turns t WHERE t.session_id=s.session_id AND t.state NOT IN ('completed','interrupted','failed','closed'))
            AND NOT EXISTS(SELECT 1 FROM archived_sessions r WHERE r.session_id=s.session_id)
            AND NOT EXISTS(SELECT 1 FROM handoff_holds r WHERE r.session_id=s.session_id)
            AND NOT EXISTS(SELECT 1 FROM unresolved_handoffs r WHERE r.session_id=s.session_id)
        ) SELECT native_id,command_id,directory,digest,model FROM sources
        WHERE profile=? AND session_id=? AND binding_id=? AND revision=? AND owner_id=? AND workspace_id=?
        AND profile_revision=? AND model=? AND effort=?",
    )
    .bind(&input.profile)
    .bind(origin.session.encode())
    .bind(&origin.binding)
    .bind(origin.revision)
    .bind(&actor.user)
    .bind(input.workspace.encode())
    .bind(input.profile_revision)
    .bind(&input.model)
    .bind(&selection.effort)
    .fetch_optional(db)
    .await?
    .ok_or(Error::Conflict)?;
    let storage = SessionId::decode(row.try_get("directory")?).ok_or(Failure::InvalidState)?;
    Ok(Some(Source {
        command: row.try_get("command_id")?,
        revision: origin.revision,
        position: origin.position,
        branch: SealedBranch {
            service: input.profile_revision.ok_or(Error::Conflict)?,
            cwd: cwd.to_owned(),
            directory: if input.profile == "rpi" {
                parent.rpi_sessions(storage)
            } else {
                parent.pi_sessions(storage)
            },
            id: row.try_get("native_id")?,
            history: row.try_get("digest")?,
            model: row.try_get("model")?,
            effort: selection.effort.clone(),
        },
    }))
}
