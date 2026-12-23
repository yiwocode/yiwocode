//! The resolver never edits the original attempt or creates more work.

use super::{
    dispatch::{actor, input, seed},
    *,
};
use crate::{
    MockReceiver,
    application::login::{
        commands::{CommandStore, Submission},
        projects::Error,
    },
    authorization::SessionId,
};
use sqlx::Connection;
use yiwocode_protocol::command::Route;

pub(super) fn resolve(key: &str, attempt: &str, revision: i64) -> Submission {
    let value = serde_json::json!({"version":1,"kind":"command","id":key,"sessionId":SessionId::from(3).encode(),
        "type":"dispatch.resolve","expectedRevision":revision,
        "payload":{"attemptId":attempt,"decision":"closeWithoutRetry","acknowledgeRisk":true}});
    crate::interfaces::commands::decode(
        Route::WebSocket {
            negotiated_version: 1,
        },
        value.to_string().as_bytes(),
    )
    .unwrap()
}

#[tokio::test(flavor = "current_thread")]
async fn resolution_requires_fencing_confirmation_and_one_winner() -> sqlx::Result<()> {
    let root = Root::new("resolution");
    let mut service = root.open().await;
    seed(&mut service).await?;
    let id = SessionId::from(3);
    let login = actor(&mut service, 1).await;
    service.flow.submit(&login, &input("start")).await.unwrap();
    let claim = service.claim_mock(id).await.unwrap();
    let mut receiver = MockReceiver::default();
    service.deliver_mock(&claim, &mut receiver).await.unwrap();
    let attempt = service
        .flow
        .lookup(&login, id, "start")
        .await
        .unwrap()
        .attempt
        .unwrap()
        .id;
    assert!(matches!(
        service
            .flow
            .submit(&login, &resolve("live", &attempt, 2))
            .await,
        Err(Error::Conflict)
    ));
    service.close().await.unwrap();
    let mut service = root.open().await;
    let a = actor(&mut service, 1).await;
    let b = actor(&mut service, 2).await;
    for invalid in [resolve("stale", &attempt, 2), resolve("wrong", "wrong", 3)] {
        assert!(matches!(
            service.flow.submit(&a, &invalid).await,
            Err(Error::Conflict)
        ));
    }
    service.db().execute("UPDATE native_leases SET holder=randomblob(16),binding_id=(SELECT binding_id FROM bindings)").await?;
    assert!(matches!(
        service.flow.submit(&a, &resolve("held", &attempt, 3)).await,
        Err(Error::Conflict)
    ));
    service.db().execute("UPDATE native_leases SET holder=NULL,binding_id=NULL;
        CREATE TEMP TRIGGER fail_resolution AFTER INSERT ON events BEGIN SELECT RAISE(ABORT,'fixture'); END").await?;
    let (first, second) = (resolve("one", &attempt, 3), resolve("two", &attempt, 3));
    assert!(matches!(
        service.flow.submit(&a, &first).await,
        Err(Error::Login(Failure::Storage(_)))
    ));
    service.db().execute("DROP TRIGGER fail_resolution").await?;
    assert_eq!(
        service.flow.lookup(&b, id, "start").await.unwrap().state,
        "unknown"
    );
    let db = SqliteConnection::connect_with(
        &sqlx::sqlite::SqliteConnectOptions::new().filename(root.0.join("yiwocode.sqlite3")),
    )
    .await?;
    let mut rival = Store::new(db, None, None, None);
    let (left, right) = tokio::join!(
        service.flow.submit(&a, &first),
        rival.receipt(
            &b,
            id,
            "two",
            Some(&second),
            crate::MockLimits::default(),
            &|| Ok(1000)
        )
    );
    rival.0.close().await?;
    let (winner, command) = match (left, right) {
        (Ok(ack), Err(Error::Conflict)) => (ack, first),
        (Err(Error::Conflict), Ok(ack)) => (ack, second),
        _ => panic!("expected one closure"),
    };
    assert_eq!(winner.revision, 4);
    assert_eq!(service.flow.submit(&b, &command).await.unwrap().revision, 4);
    assert!(matches!(
        service
            .flow
            .submit(&a, &resolve("again", &attempt, 4))
            .await,
        Err(Error::Conflict)
    ));
    assert!(service.deliver_mock(&claim, &mut receiver).await.is_err());
    assert_eq!(receiver.calls(), 1);
    let original = service.flow.lookup(&b, id, "start").await.unwrap();
    assert_eq!(original.state, "closed");
    assert_eq!(original.attempt.unwrap().id, attempt);
    let facts:(i64,i64,i64,i64,i64,String)=sqlx::query_as("SELECT (SELECT count(*) FROM commands),
        (SELECT count(*) FROM dispatch_attempts),(SELECT count(*) FROM events WHERE kind='dispatch.resolved'),
        (SELECT count(*) FROM dispatch_audit WHERE state='unknown'),(SELECT count(*) FROM outbox),
        (SELECT state FROM outbox)").fetch_one(service.db()).await?;
    assert_eq!(facts, (2, 1, 1, 1, 1, "unknown".into()));
    service.close().await.unwrap();
    Ok(())
}
