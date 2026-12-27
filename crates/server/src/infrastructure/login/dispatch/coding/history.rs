//! Match only actual deliveries. Refused launches never enter native history.
use super::{ProjectResult, SessionId, SqliteConnection};
use crate::infrastructure::rpi::live::Exchange;
use futures_util::TryStreamExt;
use zeroize::Zeroizing;

pub(super) async fn expected(
    db: &mut SqliteConnection,
    session: SessionId,
) -> ProjectResult<Option<Vec<Exchange>>> {
    // Stream bounded rows. A larger transcript cannot fit the RPi history frame.
    let mut remaining = Exchange::MAX_BYTES;
    let mut history = Vec::new();
    if let Some(digest)=sqlx::query_scalar("SELECT f.digest FROM pi_branches f JOIN active_bindings b USING(session_id) WHERE b.session_id=? AND b.since_revision=1 AND b.namespace='rpi-native'")
        .bind(session.encode()).fetch_optional(&mut *db).await?{
        history.push(Exchange::Sealed(digest));
    }
    if let Some((prompt,answer))=sqlx::query_as::<_,(Vec<u8>,Vec<u8>)>("SELECT a.transfer_hash,n.answer_hash FROM native_transfers n
        JOIN handoff_attempts a USING(attempt_id) JOIN active_bindings b ON b.binding_id=a.target_binding AND b.session_id=a.session_id
        WHERE b.session_id=?").bind(session.encode()).fetch_optional(&mut *db).await?{
        history.push(Exchange::Transfer{prompt,answer});
    }
    let imported = sqlx::query_as::<_, (String, String)>(
        "SELECT u.body,a.body FROM history_items u JOIN history_items a
       ON a.session_id=u.session_id AND a.position=u.position+1
       JOIN active_bindings b ON b.session_id=u.session_id AND b.since_revision=1 WHERE u.session_id=? AND u.role='user' AND a.role='assistant' ORDER BY u.position LIMIT 10",
    )
    .bind(session.encode())
    .fetch_all(&mut *db)
    .await?;
    for (prompt, answer) in imported {
        let Some(left) = remaining.checked_sub(32 + prompt.len() + answer.len()) else {
            return Ok(None);
        };
        remaining = left;
        history.push(Exchange::Turn {
            state: "completed".into(),
            prompt: Zeroizing::new(prompt),
            answer: Zeroizing::new(answer),
        });
    }
    let mut rows = sqlx::query_as::<_, (String, Option<String>, Option<String>, Option<String>)>(
        "SELECT t.state, u.body, r.body,h.digest FROM commands c LEFT JOIN pi_history h USING(command_id)
         JOIN dispatch_attempts a USING(command_id) JOIN active_bindings b ON b.binding_id=c.binding_id AND b.session_id=c.session_id
         JOIN turns t ON t.command_id=c.command_id
         LEFT JOIN items u ON u.session_id=c.session_id AND u.item_id=c.turn_id||'-user'
         LEFT JOIN items r ON r.session_id=c.session_id AND r.item_id=c.turn_id||'-assistant'
         WHERE c.session_id=? AND c.operation IN ('turn.start','queue.add','queue.update')
         ORDER BY u.position",
    )
    .bind(session.encode())
    .fetch(db);
    while let Some((state, prompt, answer, digest)) = rows.try_next().await? {
        if let Some(digest) = digest {
            history.push(Exchange::Sealed(digest));
            continue;
        }
        let Some(prompt) = prompt else {
            return Ok(None);
        };
        let answer = answer.unwrap_or_default();
        // Each pair also requires at least the two JSON role fields.
        let Some(left) = remaining.checked_sub(32 + prompt.len() + answer.len()) else {
            return Ok(None);
        };
        remaining = left;
        history.push(Exchange::Turn {
            state,
            prompt: Zeroizing::new(prompt),
            answer: Zeroizing::new(answer),
        });
    }
    Ok(Some(history))
}

use super::{Error, PathBuf, ProjectId, native_error};
use crate::infrastructure::history as offers;
use sqlx::Row;

pub(super) struct Handoff {
    project: ProjectId,
    workspace: String,
    owner: String,
    selector: String,
    digest: Vec<u8>,
}
impl Handoff {
    pub(super) fn acquire(
        self,
        root: PathBuf,
        cwd: PathBuf,
        native: &str,
    ) -> ProjectResult<offers::History> {
        offers::Scope {
            root,
            project: self.project,
            workspace: self.workspace,
            owner: self.owner,
            cwd,
        }
        .resume(native, &self.selector, &self.digest)
        .map_err(native_error)
    }
}

pub(super) async fn handoff(
    db: &mut SqliteConnection,
    session: SessionId,
) -> ProjectResult<Option<Handoff>> {
    let Some(row)=sqlx::query("SELECT h.project_id,s.workspace_id,h.user_id,h.selector,h.source_digest FROM history_imports h
        JOIN sessions s USING(session_id) JOIN active_bindings b USING(session_id) WHERE b.since_revision=1 AND h.session_id=?").bind(session.encode()).fetch_optional(db).await? else{return Ok(None)};
    Ok(Some(Handoff {
        project: ProjectId::decode(row.try_get("project_id")?).ok_or(Error::Conflict)?,
        workspace: row.try_get("workspace_id")?,
        owner: row.try_get("user_id")?,
        selector: row.try_get("selector")?,
        digest: row.try_get("source_digest")?,
    }))
}
