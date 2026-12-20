//! Read only under the session recovery or dispatch transaction.
use super::*;
use crate::application::login::replay::display::{MOCK_OUTPUT, Totals};
use crate::domain::display::MAX;

/// Each switch creates a fresh immutable binding. A different latest
/// binding starts a new accumulation. Never sum over duplicate deliveries.
async fn latest(db: &mut SqliteConnection, session: &str) -> ProjectResult<Option<SqliteRow>> {
    Ok(sqlx::query(
        "SELECT e.turn_id,c.binding_id,json_extract(e.payload,'$.mockOutput') AS output,
         json_extract(e.payload,'$.mockCumulative') AS cumulative
         FROM events e JOIN commands c ON c.command_id=e.command_id AND c.session_id=e.session_id
         WHERE e.session_id=? AND e.kind='turn.completed' ORDER BY e.seq DESC LIMIT 1",
    )
    .bind(session)
    .fetch_optional(db)
    .await?)
}

pub(crate) async fn completion(
    db: &mut SqliteConnection,
    session: &str,
    command: &str,
) -> ProjectResult<serde_json::Value> {
    let binding: String =
        sqlx::query_scalar("SELECT binding_id FROM commands WHERE session_id=? AND command_id=?")
            .bind(session)
            .bind(command)
            .fetch_one(&mut *db)
            .await?;
    let previous = match latest(db, session).await? {
        Some(row) if row.try_get::<&str, _>("binding_id")? == binding => {
            row.try_get::<Option<i64>, _>("cumulative")?
        }
        _ => Some(0),
    };
    let cumulative = previous
        .and_then(|v| u64::try_from(v).ok())
        .and_then(|v| v.checked_add(MOCK_OUTPUT))
        .filter(|v| *v <= MAX);
    Ok(serde_json::json!({"mockOutput":MOCK_OUTPUT,"mockCumulative":cumulative}))
}

pub(super) fn totals(row: &SqliteRow) -> ProjectResult<Option<Totals>> {
    let Some(output) = row.try_get::<Option<i64>, _>("output")? else {
        return Ok(None);
    };
    let cumulative = row.try_get::<Option<i64>, _>("cumulative")?;
    Ok(Some(Totals {
        turn: row.try_get("turn_id")?,
        output: u64::try_from(output).map_err(|_| Failure::InvalidState)?,
        cumulative: cumulative
            .map(u64::try_from)
            .transpose()
            .map_err(|_| Failure::InvalidState)?,
    }))
}

pub(super) async fn prepare(
    db: &mut SqliteConnection,
    r: &mut Recovery,
    user: &str,
    now: i64,
) -> ProjectResult<()> {
    let Data::Snapshot {
        binding,
        active,
        archived,
        shared,
        ..
    } = &r.data
    else {
        return Ok(());
    };
    let id = r.session.encode();
    let totals = if !archived
        && !shared
        && r.kinds.contains(&crate::display::Kind::Metric)
        && let Some(row) = latest(db, &id).await?
        && row.try_get::<&str, _>("binding_id")? == binding.binding
    {
        totals(&row)?
    } else {
        None
    };
    let initiator = if !archived
        && !shared
        && let Some(active) = active
    {
        sqlx::query_scalar(
            "SELECT c.command_id FROM turns t JOIN commands c ON c.command_id=t.command_id AND c.session_id=t.session_id
             JOIN dispatch_grants g ON g.command_id=c.command_id JOIN device_families f ON f.login_id=c.login_id
             JOIN users u ON u.user_id=c.user_id AND u.credential_version=f.credential_version
             WHERE t.session_id=? AND t.turn_id=? AND c.user_id=? AND c.binding_id=? AND g.acl_revision>=?
             AND f.user_id=c.user_id AND f.revoked_at IS NULL AND f.expires_at>?"
        ).bind(&id).bind(&active.turn).bind(user).bind(&binding.binding).bind(r.owner_access_loss)
         .bind(now).fetch_optional(db).await?
    } else {
        None
    };
    r.display = Some(
        r.mock_frame(totals, initiator)
            .ok_or(Failure::InvalidState)?,
    );
    Ok(())
}
