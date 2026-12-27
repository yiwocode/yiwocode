//! Bind the SDK history to the final writer transaction. A missing digest
//! after an attempt is an uncertain result, never permission to start over.
use super::super::follow_up;
use super::{Error, Live, ProjectResult, Store, Target, Task, native_error, playback};
use crate::{
    application::login::follow_up::{Key, LiveAction},
    infrastructure::pi::live::{Live as Pi, Prior},
};
use sqlx::SqliteConnection;
use zeroize::Zeroizing;

pub(super) async fn prepare(store: &mut Store, target: &Target) -> ProjectResult<Task> {
    let subagent = target.subagent;
    let directory = store
        .2
        .as_ref()
        .ok_or(Error::Missing)?
        .pi_sessions(target.storage);
    let (cwd, model, effort, id) = (
        target.directory.clone(),
        target.model.clone(),
        target.effort.clone(),
        target.thread.clone(),
    );
    let prior=sqlx::query_as::<_,(i64,Option<String>)>(
        "SELECT n.generation,h.digest FROM native_leases n
         LEFT JOIN bindings b ON b.namespace=n.namespace AND b.native_id=n.native_id
         LEFT JOIN commands c ON b.binding_id=c.binding_id AND c.operation IN ('turn.start','queue.add','queue.update')
         LEFT JOIN dispatch_attempts a ON c.command_id=a.command_id AND a.generation=n.generation
         LEFT JOIN pi_history h ON h.command_id=a.command_id
         WHERE n.namespace='pi-native' AND n.native_id=? ORDER BY a.generation DESC LIMIT 1")
        .bind(&id).fetch_optional(&mut store.0).await?;
    Ok(Box::pin(async move {
        let (generation, history) = match prior {
            None => (1, None),
            Some((n, Some(hash))) => (n.checked_add(1).ok_or(Error::Conflict)?, Some(hash)),
            _ => return Err(Error::Conflict),
        };
        let live = Pi::open(
            &cwd,
            &model,
            &effort,
            Prior {
                subagent,
                directory: &directory,
                id: &id,
                history: history.as_deref(),
                generation,
            },
        )
        .await
        .map_err(native_error)?;
        Ok((Live::Pi(Box::new(live)), None))
    }))
}

pub(super) async fn consume(
    db: &mut SqliteConnection,
    parent: &str,
    key: &Key,
    mode: LiveAction,
    now: i64,
) -> ProjectResult<Option<(String, Zeroizing<String>)>> {
    let row=sqlx::query_as::<_,(String,Vec<u8>)>(
        "SELECT c.command_id,c.canonical FROM turns t JOIN commands c USING(session_id,turn_id)
         JOIN dispatch_attempts a ON a.command_id=c.command_id JOIN outbox o ON o.command_id=c.command_id
         WHERE t.command_id=? AND t.turn_id=? AND a.generation=? AND a.attempt_id=? AND c.operation=? AND o.state='attempting'")
        .bind(parent).bind(&key.turn).bind(key.generation).bind(&key.attempt).bind(mode.operation()).fetch_optional(&mut *db).await?;
    let Some((id, bytes)) = row else {
        return Ok(None);
    };
    let text = playback::command_text(&Zeroizing::new(bytes))?;
    let text = super::super::super::commands::ordinary("pi-native", &text).ok_or(Error::Invalid)?;
    let text = Zeroizing::new(text.into_owned());
    let stage = match mode {
        LiveAction::Steer => "completed",
        LiveAction::FollowUp => "dispatched",
    };
    follow_up::transition(db, &id, "attempting", stage, now).await?;
    Ok(Some((id, text)))
}

pub(super) async fn finish(
    db: &mut SqliteConnection,
    parent: &str,
    peer: &Pi,
    success: bool,
    now: i64,
) -> ProjectResult<()> {
    if let Some(digest) = &peer.history {
        sqlx::query("INSERT INTO pi_history(command_id,digest) VALUES(?,?)")
            .bind(parent)
            .bind(digest)
            .execute(&mut *db)
            .await?;
    }
    if let Some((key, mode)) = peer.removed() {
        let id: String = sqlx::query_scalar(
            "SELECT c.command_id FROM turns t JOIN commands c USING(session_id,turn_id)
             JOIN dispatch_attempts a ON a.command_id=c.command_id
             WHERE t.command_id=? AND t.turn_id=? AND a.generation=? AND a.attempt_id=? AND c.operation=?")
            .bind(parent).bind(&key.turn).bind(key.generation).bind(&key.attempt).bind(mode.operation())
            .fetch_one(&mut *db).await?;
        follow_up::transition(db, &id, "attempting", "cancelled", now).await?;
    }
    let dispatched=sqlx::query_scalar::<_,String>(
        "SELECT c.command_id FROM turns t JOIN commands c USING(session_id,turn_id)
         JOIN outbox o ON o.command_id=c.command_id WHERE t.command_id=? AND c.operation='turn.follow_up' AND o.state='dispatched'")
        .bind(parent).fetch_optional(&mut *db).await?;
    if let Some(id) = dispatched {
        follow_up::transition(
            db,
            &id,
            "dispatched",
            if success { "completed" } else { "failed" },
            now,
        )
        .await?;
    }
    follow_up::recover(db, parent, now).await
}

#[test]
fn persisted_delegation_requires_a_bounded_nonblank_task() {
    let target = Target {
        compact: false,
        output: None,
        subagent: true,
        profile_revision: 1,
        storage: 1.into(),
        thread: "one".into(),
        namespace: "pi-native".into(),
        model: "model".into(),
        effort: "low".into(),
        directory: "repo".into(),
        turn: "turn".into(),
    };
    for (task, allowed) in [
        ("\u{feff}\u{85} ", false),
        ("x\0", false),
        (&"x".repeat(65536), false),
        ("  读文档 🌟", true),
    ] {
        let raw = serde_json::to_vec(&serde_json::json!({"payload":{"content":[{"type":"text","text":format!("/subagent {task}")}],"overrides":{"subagent":true}}})).unwrap();
        assert_eq!(super::admitted(&target, &raw).unwrap(), (false, allowed));
    }
}
