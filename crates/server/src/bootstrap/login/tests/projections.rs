//! Two independent store connections share a disposable, locked root.

use super::*;
use crate::application::login::{commands::CommandStore, projects::Error};
use crate::domain::authorization::SessionId;
use sqlx::Connection;
use yiwocode_protocol::command::Route;

async fn totals(db: &mut SqliteConnection) -> sqlx::Result<(i64, i64, i64, i64, i64, i64)> {
    sqlx::query_as(
        "SELECT revision,last_seq,(SELECT count(*) FROM commands),
        (SELECT count(*) FROM turns),(SELECT count(*) FROM events),
        (SELECT count(*) FROM outbox) FROM sessions",
    )
    .fetch_one(db)
    .await
}

#[tokio::test(flavor = "current_thread")]
async fn atomic_projection_failure_and_duplicate_race() -> sqlx::Result<()> {
    let root = Root::new("atomic-events");
    let mut service = root.open().await;
    service.seed("$argon2id$fixture").await?;
    projects::seed_session(service.db()).await?;
    let login = service
        .flow
        .login(NAME, PEER, CLI, |_| async { Ok(true) })
        .await
        .unwrap();
    let pair = service.issue_credentials(&login, CLI).await.unwrap();
    let actor = service.check_access(&pair.access, CLI).await.unwrap();
    let id = SessionId::from(3);
    let input=crate::interfaces::commands::decode(Route::WebSocket{negotiated_version:1},
        br#"{"kind":"command","version":1,"id":"same","sessionId":"00000000000000000000000000000003","expectedRevision":1,"type":"turn.start","payload":{"content":[{"type":"text","text":"hello"}]}}"#).unwrap();
    for statement in [
        "CREATE TEMP TRIGGER fault AFTER UPDATE OF revision ON sessions BEGIN SELECT RAISE(ABORT,'fixture'); END",
        "CREATE TEMP TRIGGER fault AFTER INSERT ON commands BEGIN SELECT RAISE(ABORT,'fixture'); END",
        "CREATE TEMP TRIGGER fault AFTER INSERT ON turns BEGIN SELECT RAISE(ABORT,'fixture'); END",
        "CREATE TEMP TRIGGER fault AFTER UPDATE OF last_seq ON sessions BEGIN SELECT RAISE(ABORT,'fixture'); END",
        "CREATE TEMP TRIGGER fault AFTER INSERT ON events BEGIN SELECT RAISE(ABORT,'fixture'); END",
        "CREATE TEMP TRIGGER fault AFTER INSERT ON outbox BEGIN SELECT RAISE(ABORT,'fixture'); END",
    ] {
        service.db().execute(statement).await?;
        assert!(matches!(
            service.flow.submit(&actor, &input).await,
            Err(Error::Login(Failure::Storage(_)))
        ));
        service.db().execute("DROP TRIGGER fault").await?;
        assert_eq!(totals(service.db()).await?, (1, 0, 0, 0, 0, 0));
    }
    let db = SqliteConnection::connect_with(
        &sqlx::sqlite::SqliteConnectOptions::new().filename(root.0.join("yiwocode.sqlite3")),
    )
    .await?;
    let mut rival = Store(db, None, None, None);
    let (a, b) = tokio::join!(
        service.flow.submit(&actor, &input),
        rival.receipt(&actor, id, "same", Some(&input), &|| Ok(1000))
    );
    rival.0.close().await?;
    let (a, b) = (a.unwrap(), b.unwrap());
    assert_eq!(a.turn_id, b.turn_id);
    assert_eq!(a.revision, b.revision);
    assert_eq!(a.state, "queued");
    assert_eq!(b.state, "queued");
    assert_eq!(totals(service.db()).await?, (2, 1, 1, 1, 1, 1));
    let count: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM events e JOIN turns t USING(turn_id,session_id)
        JOIN commands c ON c.command_id=t.command_id AND c.command_id=e.command_id
        JOIN outbox o ON o.command_id=c.command_id
        WHERE e.seq=1 AND e.kind='turn.accepted' AND c.revision=2 AND e.revision=2
        AND t.state='accepted' AND o.state='queued'",
    )
    .fetch_one(service.db())
    .await?;
    assert_eq!(count, 1);
    service.close().await.unwrap();
    Ok(())
}
