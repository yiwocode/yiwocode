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
    let rows=sqlx::query(
        "SELECT e.seq, json_extract(e.payload,'$.fileEvidence') AS observations,
         b.binding_id,b.profile_id,b.profile_revision
         FROM events e JOIN commands c ON c.command_id=e.command_id AND c.session_id=e.session_id
         JOIN bindings b ON b.binding_id=c.binding_id AND b.session_id=e.session_id
         WHERE e.session_id=? AND e.seq>? AND e.seq<=? AND e.kind='tool.completed'
         AND json_extract(e.payload,'$.exitCode')=0 AND json_type(e.payload,'$.fileEvidence')='array'
         ORDER BY e.seq",
    ).bind(session.id.encode()).bind(after).bind(end).fetch_all(db).await?;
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
