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

pub(super) async fn prepare(
    store: &mut Store,
    target: &Target,
    draft: Option<Zeroizing<String>>,
) -> ProjectResult<Task> {
    let subagent = target.subagent;
    let compact = target.compact;
    use yiwocode_protocol::native::{local::Local, tree::Navigation, turn::Choice};
    let extension = matches!(&target.output, Some(Choice::Local(Local::Extension(_))));
    let shell = matches!(&target.output, Some(Choice::Local(Local::Bash(_))));
    let report = matches!(&target.output, Some(Choice::Local(Local::BugSummary(_))));
    let (rename, navigate) = match &target.output {
        None | Some(Choice::Local(Local::Extension(_) | Local::Bash(_) | Local::BugSummary(_))) => {
            (false, None)
        }
        Some(Choice::Local(Local::Rename(_))) => (true, None),
        Some(Choice::Local(Local::Navigate(arg))) => {
            (false, Some(Navigation::parse(arg).ok_or(Error::Invalid)?))
        }
        _ => return Err(Error::Invalid),
    };
    let directory = store
        .2
        .as_ref()
        .ok_or(Error::Missing)?
        .pi_sessions(target.storage);
    let resource = target.resource.clone();
    if resource.is_some() != draft.is_some() {
        return Err(Error::Invalid);
    }
    let service = target.profile_revision;
    let bound = target.model.clone();
    let (cwd, model, effort, id) = (
        target.directory.clone(),
        target.turn_model.as_ref().unwrap_or(&bound).clone(),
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
    // Only the very first generation can resume the seal captured at
    // private branch creation. A missing later receipt remains uncertain.
    let initial = if prior.is_none() {
        sqlx::query_scalar::<_, String>(
            "SELECT f.digest FROM pi_branches f JOIN active_bindings b USING(session_id)
             WHERE b.namespace='pi-native' AND b.native_id=? AND b.since_revision=1",
        )
        .bind(&id)
        .fetch_optional(&mut store.0)
        .await?
    } else {
        None
    };
    Ok(Box::pin(async move {
        let (generation, history) = match prior {
            None => (1, initial),
            Some((n, Some(hash))) => (n.checked_add(1).ok_or(Error::Conflict)?, Some(hash)),
            _ => return Err(Error::Conflict),
        };
        let live = Pi::open(
            &cwd,
            &model,
            &effort,
            Prior {
                service,
                resource: resource.as_ref().zip(draft.as_ref().map(|s| s.as_str())),
                bound: &bound,
                shell,
                extension,
                report,
                rename,
                navigate,
                compact,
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
    namespace: &str,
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
    let text = super::super::super::commands::ordinary(namespace, &text).ok_or(Error::Invalid)?;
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
    history: Option<&String>,
    removed: &[(Key, LiveAction)],
    success: bool,
    now: i64,
) -> ProjectResult<()> {
    if let Some(digest) = history {
        sqlx::query("INSERT INTO pi_history(command_id,digest) VALUES(?,?)")
            .bind(parent)
            .bind(digest)
            .execute(&mut *db)
            .await?;
    }
    for (key, mode) in removed {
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
         JOIN outbox o ON o.command_id=c.command_id WHERE t.command_id=? AND c.operation='turn.follow_up' AND o.state='dispatched' ORDER BY c.revision")
        .bind(parent).fetch_all(&mut *db).await?;
    for id in dispatched {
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

#[cfg(test)]
fn test_target() -> Target {
    Target {
        grok_parent: super::forks::Parent::None,
        session_choice: false,
        compact: false,
        output: None,
        subagent: true,
        profile_revision: 1,
        storage: 1.into(),
        thread: "one".into(),
        namespace: "pi-native".into(),
        resource: None,
        turn_model: None,
        model: "model".into(),
        effort: "low".into(),
        directory: "repo".into(),
        turn: "turn".into(),
    }
}

#[test]
fn only_a_matching_rename_command_can_edit_a_pi_title() {
    use yiwocode_protocol::native::{local::Local, turn::Choice};
    for (op, allowed) in [
        (Local::Rename("Atlas 蓝".into()), true),
        (Local::Archive, false),
        (Local::Title("Atlas".into()), false),
    ] {
        let raw =
            serde_json::to_vec(&serde_json::json!({"type":"turn.start","payload":op.payload()}))
                .unwrap();
        let target = Target {
            output: Some(Choice::Local(op)),
            subagent: false,
            ..test_target()
        };
        assert_eq!(super::admitted(&target, &raw).unwrap(), (false, allowed));
        assert!(!super::admitted(&target,br#"{"type":"turn.start","payload":{"content":[{"type":"text","text":"/rename Atlas"}]}}"#).unwrap().1);
    }
}

#[test]
fn persisted_delegation_requires_a_bounded_nonblank_task() {
    let target = test_target();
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

#[test]
fn session_decisions_follow_the_effective_recipient() {
    let mut target = test_target();
    let operation = [4; 32];
    assert!(target.action_fingerprint(&operation).is_none());
    target.subagent = false;
    let bound = target.action_fingerprint(&operation).unwrap();
    target.turn_model = Some("another".into());
    let temporary = target.action_fingerprint(&operation).unwrap();
    assert_ne!(bound, temporary);
    target.model = "another".into();
    target.turn_model = None;
    assert_eq!(target.action_fingerprint(&operation), Some(temporary));
    assert_ne!(target.action_fingerprint(&[5; 32]), Some(temporary));
}
