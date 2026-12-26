//! A bounded event interval, including empty intervals, never a scan of an
//! unbounded conversation. Use the historical command binding for each report.
use super::{Error, Failure, Output, ProjectResult, Row, Session, SqliteConnection};
use crate::{
    application::login::sessions::ObservedChange,
    domain::changes::{Change, Evidence, Source},
};
use serde::Deserialize;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Recorded {
    path: String,
    evidence: Vec<String>,
}

pub(super) async fn read(
    db: &mut SqliteConnection,
    session: &Session,
    after: i64,
) -> ProjectResult<Output> {
    if session.shared_revision.is_some() || session.execution.is_none() {
        return Err(Error::Forbidden);
    }
    if !(0..=session.last_seq).contains(&after) {
        return Err(Error::Invalid);
    }
    let end = (after + 32).min(session.last_seq);
    let rows = sqlx::query(
        "SELECT e.seq, json_extract(e.payload,'$.fileEvidence') AS observations,
         b.binding_id,b.profile_id,b.profile_revision
         FROM events e JOIN commands c ON c.command_id=e.command_id AND c.session_id=e.session_id
         JOIN bindings b ON b.binding_id=c.binding_id AND b.session_id=e.session_id
         WHERE e.session_id=? AND e.seq>? AND e.seq<=? AND e.kind='tool.completed'
         AND (json_extract(e.payload,'$.exitCode')=0 OR
              (b.namespace IN ('agy-native','grok-native') AND json_type(e.payload,'$.exitCode') IS NULL))
         AND json_type(e.payload,'$.fileEvidence')='array'
         ORDER BY e.seq",
    )
    .bind(session.id.encode())
    .bind(after)
    .bind(end)
    .fetch_all(db)
    .await?;
    let mut items = Vec::new();
    for row in rows {
        let Some(execution) = super::super::replay::execution(session, &row)? else {
            continue;
        };
        let raw: &str = row.try_get("observations")?;
        let stored: Vec<Recorded> =
            serde_json::from_str(raw).map_err(|e| Failure::Storage(Box::new(e)))?;
        let mut entries = Vec::new();
        for item in stored {
            if item.evidence.is_empty() {
                return Err(Failure::InvalidState.into());
            }
            for raw in item.evidence {
                entries.push((
                    item.path.clone(),
                    Evidence::decode(&raw).ok_or(Failure::InvalidState)?,
                ));
            }
        }
        for change in Change::collect(entries).ok_or(Failure::InvalidState)? {
            let binding =
                (change.source() == Source::ToolReported).then(|| execution.binding.clone());
            items.push(ObservedChange {
                fixture: execution.provider == "mock",
                seq: row.try_get("seq")?,
                change,
                binding,
            });
        }
    }
    Ok(Output::Changes(
        items,
        (end < session.last_seq).then_some(end),
    ))
}

/// A native diff is a complete replacement for that turn's earlier reports.
/// Do not carry a previous report forward when the new snapshot is empty.
pub(super) async fn turns(db: &mut SqliteConnection, session: &Session) -> ProjectResult<Output> {
    use crate::application::login::sessions::TurnPatch;
    if session.shared_revision.is_some() || session.execution.is_none() {
        return Err(Error::Forbidden);
    }
    let lower = (session.last_seq - 1024).max(0);
    let rows = sqlx::query(
        "WITH latest AS (
           SELECT turn_id, max(seq) last_event,
             max(CASE WHEN kind='tool.completed' AND item_id GLOB turn_id||'-diff-[0-9]*' THEN seq END) report
           FROM events WHERE session_id=?1 AND seq>?2 AND seq<=?3
           GROUP BY turn_id ORDER BY last_event DESC LIMIT 9
         )
         SELECT l.turn_id,l.report,b.binding_id,b.profile_id,b.profile_revision,
                json_extract(d.payload,'$.text') patch
         FROM latest l JOIN turns t ON t.session_id=?1 AND t.turn_id=l.turn_id
         JOIN commands c ON c.session_id=t.session_id AND c.command_id=t.command_id
         JOIN bindings b ON b.session_id=c.session_id AND b.binding_id=c.binding_id
         LEFT JOIN events e ON e.session_id=t.session_id AND e.seq=l.report AND e.command_id=c.command_id
         LEFT JOIN events d ON d.session_id=e.session_id AND d.seq=e.seq-1 AND d.item_id=e.item_id
           AND d.command_id=e.command_id AND d.turn_id=e.turn_id AND d.kind='tool.delta'
         ORDER BY l.last_event DESC",
    ).bind(session.id.encode()).bind(lower).bind(session.last_seq).fetch_all(db).await?;
    let mut partial = lower != 0 || rows.len() > 8;
    let mut items = Vec::new();
    let mut budget = 256 * 1024usize;
    for row in rows.into_iter().take(8) {
        let Some(execution) = super::super::replay::execution(session, &row)? else {
            continue;
        };
        if !matches!(
            execution.provider,
            "codex" | "pi" | "rpi" | "claude" | "agy" | "grok"
        ) {
            continue;
        }
        let Some(seq) = row.try_get::<Option<i64>, _>("report")? else {
            continue;
        };
        let patch = row.try_get::<Option<&str>, _>("patch")?.unwrap_or_default();
        let Some(left) = budget.checked_sub(patch.len()) else {
            partial = true;
            break;
        };
        budget = left;
        let files = files(patch, &mut partial);
        items.push(TurnPatch {
            turn: row.try_get("turn_id")?,
            seq,
            binding: execution.binding,
            files,
        });
    }
    Ok(Output::TurnChanges(items, partial))
}

/// Keep the native hunks verbatim. Only unambiguous, safe relative paths
/// can be navigated. Unrecognized sections remain visible in the timeline.
fn files(patch: &str, partial: &mut bool) -> Vec<(String, String)> {
    let mut sections = Vec::new();
    let mut offsets = patch
        .match_indices("diff --git ")
        .filter_map(|(i, _)| (i == 0 || patch.as_bytes()[i - 1] == b'\n').then_some(i))
        .peekable();
    if !patch.is_empty() && offsets.peek() != Some(&0) {
        *partial = true;
    }
    while let Some(i) = offsets.next() {
        let text = &patch[i..offsets.peek().copied().unwrap_or(patch.len())];
        let mut headers = text.lines().take_while(|s| !s.starts_with("@@ "));
        let old = headers.find_map(|s| s.strip_prefix("--- "));
        let new = headers.next().and_then(|s| s.strip_prefix("+++ "));
        let path = match new {
            Some("/dev/null") => old.and_then(|s| s.strip_prefix("a/")),
            Some(s) => s.strip_prefix("b/"),
            None => None,
        };
        let Some(path) = path.map(|p| p.trim_end_matches('\t')).filter(|p| {
            crate::domain::workspace::valid_path(p)
                && !p.split('/').any(|s| s.eq_ignore_ascii_case(".git"))
        }) else {
            *partial = true;
            continue;
        };
        if sections.len() == 64 {
            *partial = true;
            break;
        }
        sections.push((path.to_owned(), text.to_owned()));
    }
    sections
}

#[test]
fn reported_paths_remain_separate_and_unrecognized_sections_are_incomplete() {
    let mut partial = false;
    let patch = "diff --git a/x b/x\n--- a/x\n+++ b/x\n@@ -1 +1 @@\n-old\n+new\n";
    let changes = files(
        &format!(
            "{patch}diff --git a/d b/d\n--- a/d\n+++ /dev/null\ndiff --git bad\n--- a/u\n+++ b/../u\n"
        ),
        &mut partial,
    );
    assert_eq!(changes.len(), 2);
    assert_eq!(changes[0], ("x".to_owned(), patch.to_owned()));
    assert_eq!(changes[1].0, "d");
    assert!(partial);
}
