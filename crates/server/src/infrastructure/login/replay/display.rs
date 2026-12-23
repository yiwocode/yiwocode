//! Read only under the session recovery or dispatch transaction.
use super::*;
use crate::application::login::replay::display::{MOCK_OUTPUT, MockTotals, Totals};
use crate::domain::display::MAX;

/// Each switch creates a fresh immutable binding. A different latest
/// binding starts a new accumulation. Never sum over duplicate deliveries.
async fn latest(db: &mut SqliteConnection, session: &str) -> ProjectResult<Option<SqliteRow>> {
    Ok(sqlx::query(
        "SELECT e.turn_id,c.binding_id,json_extract(e.payload,'$.mockOutput') AS output,
         json_extract(e.payload,'$.nativeUsage') AS native_usage,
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

pub(super) fn totals(row: &SqliteRow, provider: &str) -> ProjectResult<Option<Totals>> {
    if provider != "mock" {
        let turn: &str = row.try_get("turn_id")?;
        return Ok(row
            .try_get::<Option<&str>, _>("native_usage")?
            .and_then(|s| {
                serde_json::from_str::<crate::infrastructure::coding::NativeTotals>(s).ok()
            })
            .and_then(|report| report.metrics(provider, turn))
            .map(Totals::Native));
    }
    let Some(output) = row.try_get::<Option<i64>, _>("output")? else {
        return Ok(None);
    };
    let cumulative = row.try_get::<Option<i64>, _>("cumulative")?;
    Ok(Some(Totals::Mock(MockTotals {
        turn: row.try_get("turn_id")?,
        output: u64::try_from(output).map_err(|_| Failure::InvalidState)?,
        cumulative: cumulative
            .map(u64::try_from)
            .transpose()
            .map_err(|_| Failure::InvalidState)?,
    })))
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
        totals(&row, binding.provider)?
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
        r.display_frame(totals, initiator)
            .ok_or(Failure::InvalidState)?,
    );
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::domain::display::{Content, Scope};
    use sqlx::Connection;

    #[tokio::test]
    async fn native_totals_require_the_current_authorized_binding_and_negotiation()
    -> sqlx::Result<()> {
        let mut db = SqliteConnection::connect("sqlite::memory:").await?;
        for (profile, active, raw, expected) in [
            ("rpi", true, r#"{"rpi":{"output":0}}"#, true),
            ("rpi", true, r#"{"rpi":{"input":9007199254740992}}"#, false),
            ("rpi", true, r#"{"rpi":{}}"#, false),
            ("rpi", false, r#"{"rpi":{"output":0}}"#, false),
            ("codex", true, r#"{"rpi":{"output":0}}"#, false),
            (
                "codex",
                true,
                r#"{"codex":{"output":0,"input":4,"total":4,"reasoning":0,"cache_read":1}}"#,
                true,
            ),
        ] {
            let row = sqlx::query(
                "SELECT 'turn.completed' AS kind, 'turn' AS turn_id, 'binding' AS binding_id,
                ? AS profile_id, ? AS current_binding, ? AS native_usage, 1 AS profile_revision,
                'request' AS request_id, 'web' AS client, 'owner' AS user_id, 'Test' AS title,
                '0123456789abcdef0123456789abcdef' AS session_id, '0123456789abcdef0123456789abcdef' AS workspace_id,
                1 AS revision, 1 AS last_seq, 0 AS archived, NULL AS shared_revision, 'model' AS model",
            ).bind(profile).bind(active).bind(raw).fetch_one(&mut db).await?;
            let mut session = super::super::super::sessions::project_row(&row, true).unwrap();
            let read = |s: &Session, opt_in| body(s, &row, None, opt_in).unwrap().unwrap().usage;
            assert!(read(&session, false).is_none());
            let usage = read(&session, true);
            assert_eq!(usage.is_some(), expected, "{profile} {raw}");
            if let Some(totals) = usage {
                let items = totals.metrics().unwrap();
                let wanted = if profile == "rpi" {
                    Scope::Turn("turn".into())
                } else {
                    Scope::Binding
                };
                assert!(items.iter().any(|i| i.key=="usage.output" && matches!(&i.content,Content::Metric{value,scope,..} if *value==0. && *scope==wanted)));
                assert_eq!(items.len(), if profile == "rpi" { 1 } else { 5 });
            }
            session.shared_revision = Some(2);
            assert!(read(&session, true).is_none());
            session.shared_revision = None;
            session.execution = None;
            assert!(read(&session, true).is_none());
        }
        db.close().await
    }
}
