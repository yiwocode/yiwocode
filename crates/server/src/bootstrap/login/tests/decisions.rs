//! Hold back the coordinator between each durable boundary.
use super::{
    dispatch::{actor, input, seed},
    *,
};
use crate::application::login::{
    playback::{Open, Pool},
    projects::Error,
};
use serde_json::json;
use yiwocode_protocol::command::Route;

const OPEN: Open = |receiver| Some(Box::new(receiver.take_interactive_stream()?));

#[tokio::test(flavor = "current_thread")]
async fn decisions_are_fenced_and_never_retried() -> sqlx::Result<()> {
    for scenario in ["decision-revoke", "decision-crash", "decision-reject"] {
        let root = Root::new(scenario);
        let mut service = root.open().await;
        seed(&mut service).await?;
        let user = actor(&mut service, 1).await;
        let device = actor(&mut service, 2).await;
        let command = input("begin");
        let ack = service.flow.submit(&user, &command).await.unwrap();
        let mut pool = Pool::default();
        for _ in 0..2 {
            service.flow.tick(&mut pool, OPEN).await.unwrap();
        }
        let id: String =
            sqlx::query_scalar("SELECT request_id FROM live_requests WHERE kind='approval'")
                .fetch_one(service.db())
                .await?;
        let body = json!({"kind":"command","version":1,"id":"reply","sessionId":command.session.encode(),
            "expectedRevision":ack.revision,"type":"approval.respond","payload":{"approvalId":id,"decision":"deny"}});
        let reply = crate::interfaces::commands::decode(
            Route::WebSocket {
                negotiated_version: 1,
            },
            body.to_string().as_bytes(),
        )
        .unwrap();
        service
            .db()
            .execute("UPDATE native_leases SET generation=generation+1")
            .await?;
        assert!(matches!(
            service.flow.submit(&device, &reply).await,
            Err(Error::Conflict)
        ));
        service
            .db()
            .execute(
                "UPDATE native_leases SET generation=generation-1;
            CREATE TEMP TRIGGER fail_reply BEFORE INSERT ON events WHEN NEW.kind='approval.resolved'
            BEGIN SELECT RAISE(ABORT,'decision rollback'); END",
            )
            .await?;
        assert!(service.flow.submit(&device, &reply).await.is_err());
        let count: i64 = sqlx::query_scalar("SELECT count(*) FROM live_requests")
            .fetch_one(service.db())
            .await?;
        assert_eq!(count, 2);
        service.db().execute("DROP TRIGGER fail_reply").await?;
        service.flow.submit(&device, &reply).await.unwrap();
        if scenario == "decision-revoke" {
            let _logout = service.flow.logout(&device).await.unwrap();
        }
        service.flow.tick(&mut pool, OPEN).await.unwrap();
        if scenario == "decision-crash" {
            drop(pool);
            service.flow.recover_mock().await.unwrap();
            service.flow.recover_mock().await.unwrap();
        } else {
            service.flow.tick(&mut pool, OPEN).await.unwrap();
            assert_eq!(pool.running(), 0);
        }
        let (state,attempted,invalidations,tools):(String,bool,i64,i64)=sqlx::query_as(
            "SELECT state,attempted_at IS NOT NULL,(SELECT count(*) FROM events WHERE kind='input.invalidated'),
            (SELECT count(*) FROM events WHERE kind='tool.started') FROM interaction_requests WHERE kind='approval'")
            .fetch_one(service.db()).await?;
        assert_eq!((invalidations, tools), (1, 0));
        assert_eq!(attempted, scenario != "decision-revoke");
        assert_eq!(
            state,
            match scenario {
                "decision-crash" => "unknown",
                "decision-revoke" => "cancelled",
                _ => "completed",
            }
        );
        service.close().await.unwrap();
    }
    Ok(())
}
