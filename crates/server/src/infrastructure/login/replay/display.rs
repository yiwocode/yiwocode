//! Read only under the session recovery or dispatch transaction.
use super::*;
use crate::application::login::replay::display::{MOCK_OUTPUT, MockTotals, Totals};
use crate::domain::display::MAX;

/// Each switch creates a fresh immutable binding. A different latest
/// binding starts a new accumulation. Never sum over duplicate deliveries.
async fn latest(db: &mut SqliteConnection, session: &str) -> ProjectResult<Option<SqliteRow>> {
    Ok(sqlx::query(
        "SELECT e.turn_id,c.binding_id,
         NOT EXISTS(SELECT 1 FROM events newer WHERE newer.session_id=e.session_id AND newer.seq>e.seq
           AND newer.kind IN ('turn.accepted','turn.started','turn.failed','turn.interrupted')) AS latest_turn,json_extract(e.payload,'$.mockOutput') AS output,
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
        let mut totals = totals(&row, binding.provider)?;
        if active.is_none()
            && binding.provider == "rpi"
            && row.try_get::<bool, _>("latest_turn")?
            && let Some(Totals::Native(items)) = &mut totals
            && let Some(report) = row
                .try_get::<Option<&str>, _>("native_usage")?
                .and_then(|s| {
                    serde_json::from_str::<crate::infrastructure::coding::NativeTotals>(s).ok()
                })
        {
            items.extend(report.window(binding.provider));
        }
        totals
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

// Queue changes advance last_seq without inserting into events. Seek
// once in the session/sequence index before applying authorization to
// that row. Never fall through to an earlier, readable turn.
const THINKING_TURN: &str = "SELECT t.command_id,t.turn_id FROM events e
         JOIN turns t ON t.session_id=e.session_id AND t.turn_id=e.turn_id
         JOIN commands c ON c.command_id=t.command_id AND c.session_id=t.session_id
         JOIN dispatch_grants g ON g.command_id=c.command_id JOIN device_families f ON f.login_id=c.login_id
         JOIN users u ON u.user_id=c.user_id AND u.credential_version=f.credential_version
         WHERE e.session_id=?1 AND e.seq=(
             SELECT max(seq) FROM events WHERE session_id=?1 AND seq<=?2
         ) AND e.revision>?3 AND c.user_id=?4 AND c.binding_id=?5
         AND g.acl_revision>=?6 AND f.user_id=c.user_id AND f.revoked_at IS NULL AND f.expires_at>?7";

// A client reconnect may read the latest turn while the service still holds
// it. Reauthorize the dispatching login, grant, binding and session epoch.
pub(in crate::infrastructure::login) async fn thinking(
    db: &mut SqliteConnection,
    r: &mut Recovery,
    user: &str,
    now: i64,
    pool: &super::super::coding::Pool,
) -> ProjectResult<()> {
    let Data::Snapshot {
        binding,
        active,
        archived: false,
        shared: false,
        coding: Some(_),
        ..
    } = &r.data
    else {
        return Ok(());
    };
    if !r.kinds.contains(&Kind::Thinking) {
        return Ok(());
    }
    let Some(frame) = &mut r.display else {
        return Ok(());
    };
    let row: Option<(String, String)> = sqlx::query_as(THINKING_TURN)
        .bind(r.session.encode())
        .bind(r.high)
        .bind(r.last_transition)
        .bind(user)
        .bind(&binding.binding)
        .bind(r.owner_access_loss)
        .bind(now)
        .fetch_optional(db)
        .await?;
    if let Some((command, turn)) = row {
        if active.as_ref().is_some_and(|t| t.turn != turn) {
            return Ok(());
        }
        let live = pool.active.iter().find_map(|run| run.thinking(&command));
        let running = live.is_some()
            && active
                .as_ref()
                .is_some_and(|t| t.turn == turn && t.state == "running");
        let cached = || {
            pool.recent_thinking
                .iter()
                .find(|(id, key, _)| *id == r.session && *key == command)
                .map(|(_, _, value)| value)
        };
        frame.thinking = live.or_else(cached).and_then(|t| t.read(&turn, running));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::domain::display::{Content, Scope};
    use sqlx::Connection;

    #[tokio::test]
    async fn thinking_skips_queue_gaps_but_never_a_newer_turn() -> sqlx::Result<()> {
        let mut db = SqliteConnection::connect("sqlite::memory:").await?;
        sqlx::raw_sql("
            CREATE TABLE events(session_id, seq, revision, turn_id, PRIMARY KEY(session_id,seq));
            CREATE TABLE turns(session_id, turn_id, command_id);
            CREATE TABLE commands(command_id, session_id, user_id, binding_id, login_id);
            CREATE TABLE dispatch_grants(command_id, acl_revision);
            CREATE TABLE device_families(login_id, user_id, credential_version, revoked_at, expires_at);
            CREATE TABLE users(user_id, credential_version);
            INSERT INTO events VALUES ('s',2,2,'one'),('other',4,4,'one'),('s',6,6,'two');
            INSERT INTO turns VALUES ('s','one','c'),('s','two','new');
            INSERT INTO commands VALUES ('c','s','owner','binding','login');
            INSERT INTO dispatch_grants VALUES ('c',1);
            INSERT INTO device_families VALUES ('login','owner',1,NULL,100);
            INSERT INTO users VALUES ('owner',1);
        ").execute(&mut db).await?;
        for (high, transition, now, visible) in [
            (2, 0, 1, true),
            (5, 0, 1, true),
            (5, 2, 1, false),
            (5, 0, 100, false),
            (6, 0, 1, false),
        ] {
            let row: Option<(String, String)> = sqlx::query_as(THINKING_TURN)
                .bind("s")
                .bind(high)
                .bind(transition)
                .bind("owner")
                .bind("binding")
                .bind(1)
                .bind(now)
                .fetch_optional(&mut db)
                .await?;
            assert_eq!(row.is_some(), visible);
        }
        Ok(())
    }

    #[tokio::test]
    async fn native_totals_require_the_current_authorized_binding_and_negotiation()
    -> sqlx::Result<()> {
        let mut db = SqliteConnection::connect("sqlite::memory:").await?;
        for (profile, active, raw, expected) in [
            (
                "agy",
                true,
                r#"{"agy":{"output":0,"input":4,"total":4,"reasoning":0,"cache_read":1}}"#,
                true,
            ),
            ("agy", false, r#"{"agy":{"output":0}}"#, false),
            ("agy", true, r#"{"grok":{"output":0}}"#, false),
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
                ? AS profile_id, ? AS current_binding, ? AS native_usage, 1 AS profile_revision, 1 AS permission_denied,
                'request' AS request_id, 'web' AS client, 'owner' AS user_id, 'Test' AS title,
                '0123456789abcdef0123456789abcdef' AS session_id, '0123456789abcdef0123456789abcdef' AS workspace_id,
                1 AS revision, 1 AS last_seq, 0 AS archived, NULL AS shared_revision, 'model' AS model, NULL AS turn_model",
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
