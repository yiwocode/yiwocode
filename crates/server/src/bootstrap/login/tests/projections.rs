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
    let mut rival = Store::new(db, None, None, None);
    let (a, b) = tokio::join!(
        service.flow.submit(&actor, &input),
        rival.receipt(
            &actor,
            id,
            "same",
            Some(&input),
            crate::MockLimits::default(),
            &|| Ok(1000)
        )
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

#[tokio::test(flavor = "current_thread")]
async fn recovery_pins_high_before_concurrent_append() -> sqlx::Result<()> {
    use crate::application::login::{
        replay::{Data, EPOCH, Page},
        sessions::{Operation, Output},
    };
    use crate::infrastructure::login::replay;
    let root = Root::new("snapshot");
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
    let command=crate::interfaces::commands::decode(Route::WebSocket{negotiated_version:1},
        br#"{"kind":"command","version":1,"id":"start","sessionId":"00000000000000000000000000000003","expectedRevision":1,"type":"turn.start","payload":{"content":[{"type":"text","text":"fixture"}]}}"#).unwrap();
    service.flow.submit(&actor, &command).await.unwrap();
    let page = |after, limit| Page {
        after,
        limit,
        epoch: EPOCH.into(),
    };
    let history = |after, limit| Operation::Recovery(id, Some(page(after, limit)));
    // Simulate a retained snapshot after earlier events have been pruned.
    service
        .db()
        .execute("UPDATE sessions SET last_seq=44, revision=5")
        .await?;
    service
        .db()
        .execute("UPDATE turns SET state='running'")
        .await?;
    service
        .db()
        .execute(
            "INSERT INTO items(session_id,item_id,turn_id,command_id,position,role,body,complete)
        SELECT session_id,'item',turn_id,command_id,44,'assistant','',0 FROM commands",
        )
        .await?;
    let Output::Recovery(snapshot) = service
        .flow
        .sessions(&actor, Operation::Recovery(id, None))
        .await
        .unwrap()
    else {
        panic!("expected snapshot")
    };
    assert_eq!(snapshot.high, 44);
    assert!(
        matches!(snapshot.data,Data::Snapshot{open,active:Some(_),..} if open.len()==1 && open[0].text.is_empty())
    );
    assert!(matches!(
        service.flow.sessions(&actor, history(43, 1)).await,
        Err(Error::Cursor)
    ));
    let mut writer = SqliteConnection::connect_with(
        &sqlx::sqlite::SqliteConnectOptions::new().filename(root.0.join("yiwocode.sqlite3")),
    )
    .await?;
    let mut tx = writer.begin_with("BEGIN IMMEDIATE").await?;
    for (seq, kind, payload) in [
        (45, "message.delta", r#"{"text":"sample"}"#),
        (46, "message.completed", "{}"),
        (47, "turn.completed", r#"{"revision":6}"#),
    ] {
        sqlx::query("INSERT INTO events(session_id,seq,command_id,turn_id,item_id,recorded_at,kind,revision,payload)
            SELECT session_id,?,command_id,turn_id,?,1000,?,?,? FROM commands")
            .bind(seq).bind((seq!=47).then_some("item")).bind(kind).bind(if seq==47{6}else{5}).bind(payload)
            .execute(&mut *tx).await?;
    }
    tx.execute("UPDATE sessions SET last_seq=47,revision=6")
        .await?;
    tx.execute("UPDATE turns SET state='completed'").await?;
    tx.execute("UPDATE items SET body='sample',complete=1")
        .await?;
    tx.commit().await?;
    let Output::Detail(session) = service
        .flow
        .sessions(&actor, Operation::Detail(id))
        .await
        .unwrap()
    else {
        panic!("expected metadata")
    };
    let mut reader = service.db().begin().await?;
    let high: i64 = sqlx::query_scalar("SELECT last_seq FROM sessions")
        .fetch_one(&mut *reader)
        .await?;
    assert_eq!(session.last_seq, high);
    let mut tx = writer.begin_with("BEGIN IMMEDIATE").await?;
    tx.execute(
        "INSERT INTO events(session_id,seq,command_id,turn_id,recorded_at,kind,revision,payload)
        SELECT session_id,48,command_id,turn_id,1000,'private.notice',6,'{}' FROM commands",
    )
    .await?;
    tx.execute("UPDATE sessions SET last_seq=48").await?;
    tx.commit().await?;
    let pinned = replay::read(
        &mut reader,
        snapshot.server,
        session,
        Some(page(44, 100)),
        &actor.user,
        Vec::new(),
        1000,
    )
    .await
    .unwrap();
    assert_eq!(pinned.high, 47);
    assert!(
        matches!(pinned.data,Data::Events{items,..} if items.iter().map(|i|i.seq).eq([45,46,47]))
    );
    reader.commit().await?;
    let Output::Recovery(view) = service.flow.sessions(&actor, history(47, 1)).await.unwrap()
    else {
        panic!("expected page")
    };
    assert!(
        matches!(view.data,Data::Events{items,..} if items.len()==1 && items[0].seq==48 && items[0].body.is_none())
    );
    let Output::Recovery(view) = service
        .flow
        .sessions(&actor, Operation::Recovery(id, None))
        .await
        .unwrap()
    else {
        panic!("expected snapshot")
    };
    assert!(
        matches!(view.data,Data::Snapshot{open,recent,active:None,..} if open.is_empty() && recent[0].text=="sample")
    );
    writer.close().await?;
    service.close().await.unwrap();
    Ok(())
}
