//! A branch is private to the same owner and checkout. Pin the last
//! successful native generation. No message or native path comes from the client.
use super::{Error, PasswordSession, ProjectResult, Selection, SqliteConnection, Target};
use crate::domain::{authorization::SessionId, native::Probe};
use crate::infrastructure::claude::live::{Fork, probe_session};
use sha2::{Digest, Sha256};
use sqlx::Row;

#[derive(PartialEq, Eq)]
pub(super) struct Source {
    pub command: String,
    pub revision: i64,
    pub clear: bool,
    pub native: Fork,
}

impl Source {
    pub(super) async fn inspect(&self, target: &Target) -> ProjectResult<Probe> {
        let (probe, info) = probe_session(
            target.path.clone(),
            self.native.binding.clone(),
            target.effort.clone(),
            false,
            Some(self.native.clone()),
            Default::default(),
            None,
        )
        .await;
        if !info.is_some_and(|v| v.fork_pending) {
            return Err(Error::Conflict);
        }
        Ok(probe)
    }
}

pub(super) async fn resolve(
    db: &mut SqliteConnection,
    actor: &PasswordSession,
    selection: &Selection,
) -> ProjectResult<Option<Source>> {
    let input = &selection.input;
    let prior = sqlx::query(
        "SELECT c.session_id,c.binding_id,f.source_revision,f.cleared FROM sessions s
        LEFT JOIN claude_forks f ON f.session_id=s.session_id
        LEFT JOIN commands c ON c.command_id=f.command_id WHERE s.owner_id=? AND s.create_key=?",
    )
    .bind(&actor.user)
    .bind(Sha256::digest(input.key.as_bytes()).as_slice())
    .fetch_optional(&mut *db)
    .await?;
    if let Some(row) = prior {
        let previous: Option<&str> = row.try_get("session_id")?;
        match (&selection.origin, previous) {
            (None, None) => (),
            (Some(origin), Some(session))
                if origin.clear == row.try_get::<bool, _>("cleared")?
                    && session == origin.session.encode()
                    && origin.binding == row.try_get::<&str, _>("binding_id")?
                    && origin.revision == row.try_get::<i64, _>("source_revision")? => {}
            _ => return Err(Error::Key),
        }
        // Only an idempotent lookup can use this result. A racing insert
        // causes begin/bind to differ from the original plan.
        return Ok(None);
    }
    let Some(origin) = &selection.origin else {
        return Ok(None);
    };
    let row = sqlx::query(
        "SELECT native_id,command_id,message_uuid FROM claude_fork_sources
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
    Ok(Some(Source {
        clear: origin.clear,
        revision: origin.revision,
        command: row.try_get("command_id")?,
        native: Fork {
            binding: row.try_get("native_id")?,
            cutoff: row.try_get("message_uuid")?,
        },
    }))
}

pub(in crate::infrastructure::login) async fn pending(
    db: &mut SqliteConnection,
    session: SessionId,
    resume: bool,
) -> ProjectResult<Option<Fork>> {
    if resume {
        return Ok(None);
    }
    let row = sqlx::query(
        "SELECT b.native_id,h.message_uuid FROM claude_forks f
        JOIN commands c ON c.command_id=f.command_id
        JOIN claude_checkpoints h ON h.command_id=c.command_id
        JOIN bindings b ON b.binding_id=c.binding_id
        WHERE f.cleared=0 AND f.session_id=?",
    )
    .bind(session.encode())
    .fetch_optional(db)
    .await?;
    row.map(|r| {
        Ok(Fork {
            binding: r.try_get("native_id")?,
            cutoff: r.try_get("message_uuid")?,
        })
    })
    .transpose()
}

/// Only the latest dispatched coding turn in this binding may be undone.
/// A rejected preview has no side effects and can be reviewed again.
pub(in crate::infrastructure::login) async fn restore(
    db: &mut SqliteConnection,
    session: SessionId,
) -> ProjectResult<Option<String>> {
    Ok(sqlx::query_scalar(
    "SELECT h.file_restore FROM active_bindings b
     JOIN native_leases n ON n.native_id=b.native_id AND n.namespace=b.namespace
     JOIN commands c ON c.binding_id=b.binding_id AND c.session_id=b.session_id
     JOIN dispatch_attempts a ON a.command_id=c.command_id
     JOIN claude_checkpoints h ON h.command_id=c.command_id
     JOIN turns t ON t.command_id=c.command_id AND t.state='completed'
     WHERE b.namespace='claude-native' AND b.session_id=? AND h.file_restore IS NOT NULL
       AND n.generation-a.generation=(
           SELECT count(DISTINCT d.generation) FROM commands later
           JOIN dispatch_attempts d USING(command_id)
           WHERE later.binding_id=b.binding_id AND later.session_id=b.session_id
             AND later.revision>c.revision AND d.generation>a.generation AND d.generation<=n.generation)
       AND NOT EXISTS (SELECT 1 FROM commands later JOIN turns r USING(command_id)
         JOIN dispatch_attempts d USING(command_id)
         WHERE later.session_id=b.session_id AND later.revision>c.revision
           AND NOT (later.binding_id=b.binding_id AND json_extract(CAST(later.canonical AS TEXT),'$.payload.overrides.rewindFiles') IS 'latest'
             AND (r.state='failed' OR (r.state='interrupted' AND NOT EXISTS(
                 SELECT 1 FROM interaction_requests q WHERE q.command_id=r.command_id AND q.attempted_at IS NOT NULL)))))
     ORDER BY c.revision DESC LIMIT 1"
    ).bind(session.encode()).fetch_optional(db).await?)
}

/// The same lease and last completed generation must own the read. A fork
/// never inherits its parent's permission to reuse a read.
pub(in crate::infrastructure::login) async fn verified_read(
    db: &mut SqliteConnection,
    session: SessionId,
) -> ProjectResult<Option<String>> {
    Ok(sqlx::query_scalar(
        "SELECT h.verified_read FROM active_bindings b
     JOIN native_leases n ON n.native_id=b.native_id AND n.namespace=b.namespace
     JOIN commands c ON c.binding_id=b.binding_id AND c.session_id=b.session_id
     JOIN dispatch_attempts a ON a.command_id=c.command_id AND a.generation=n.generation
     JOIN claude_checkpoints h ON h.command_id=c.command_id
     JOIN turns t ON t.command_id=c.command_id AND t.state='completed'
     WHERE b.namespace='claude-native' AND b.session_id=? AND h.verified_read IS NOT NULL
       AND NOT EXISTS (SELECT 1 FROM commands later JOIN dispatch_attempts d USING(command_id)
         WHERE later.session_id=b.session_id AND later.revision>c.revision)",
    )
    .bind(session.encode())
    .fetch_optional(db)
    .await?)
}

#[derive(PartialEq, Eq)]
pub(super) struct CodexSource {
    pub setting: Option<String>,
    pub command: String,
    pub revision: i64,
    pub thread: String,
    pub turn: String,
}

pub(super) async fn codex_source(
    db: &mut SqliteConnection,
    actor: &PasswordSession,
    selection: &Selection,
) -> ProjectResult<Option<CodexSource>> {
    let input = &selection.input;
    let prior = sqlx::query(
        "SELECT c.session_id,c.binding_id,f.source_revision FROM sessions s
        LEFT JOIN codex_forks f ON f.session_id=s.session_id
        LEFT JOIN commands c ON c.command_id=f.command_id WHERE s.owner_id=? AND s.create_key=?",
    )
    .bind(&actor.user)
    .bind(Sha256::digest(input.key.as_bytes()).as_slice())
    .fetch_optional(&mut *db)
    .await?;
    if let Some(row) = prior {
        let previous: Option<&str> = row.try_get("session_id")?;
        match (&selection.origin, previous) {
            (None, None) => (),
            (Some(origin), Some(session))
                if session == origin.session.encode()
                    && origin.binding == row.try_get::<&str, _>("binding_id")?
                    && origin.revision == row.try_get::<i64, _>("source_revision")? => {}
            _ => return Err(Error::Key),
        }
        // Only an idempotent lookup can use this result. A racing insert
        // causes begin/bind to differ from the original plan.
        return Ok(None);
    }
    let Some(origin) = &selection.origin else {
        return Ok(None);
    };
    let row = sqlx::query(
        "SELECT native_id,command_id,native_turn,setting_command FROM codex_fork_sources
        WHERE session_id=? AND binding_id=? AND revision=? AND owner_id=? AND workspace_id=?
        AND profile_id=? AND profile_revision=? AND model=? AND effort=?",
    )
    .bind(origin.session.encode())
    .bind(&origin.binding)
    .bind(origin.revision)
    .bind(&actor.user)
    .bind(input.workspace.encode())
    .bind(&input.profile)
    .bind(input.profile_revision)
    .bind(&input.model)
    .bind(&selection.effort)
    .fetch_optional(db)
    .await?
    .ok_or(Error::Conflict)?;
    Ok(Some(CodexSource {
        setting: row.try_get("setting_command")?,
        revision: origin.revision,
        command: row.try_get("command_id")?,
        thread: row.try_get("native_id")?,
        turn: row.try_get("native_turn")?,
    }))
}
