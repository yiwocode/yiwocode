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
        "SELECT native_id,command_id,directory,digest,model FROM pi_branch_sources
        WHERE session_id=? AND binding_id=? AND revision=? AND owner_id=? AND workspace_id=?
        AND profile_revision=? AND model=? AND effort=?",
    )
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
            directory: parent.pi_sessions(storage),
            id: row.try_get("native_id")?,
            history: row.try_get("digest")?,
            model: row.try_get("model")?,
            effort: selection.effort.clone(),
        },
    }))
}
