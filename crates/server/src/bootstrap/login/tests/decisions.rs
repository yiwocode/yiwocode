//! Hold back the coordinator between each durable boundary.
mod inputs;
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

async fn policy(service: &mut PasswordService, deny: bool) -> sqlx::Result<()> {
    use crate::application::login::settings::{Decision, Save};
    use crate::domain::settings::Value;
    service
        .db()
        .execute("INSERT OR IGNORE INTO password_policy(user_id) VALUES ('other')")
        .await?;
    let login = service
        .flow
        .login("other", PEER, CLI, |_| async { Ok(true) })
        .await
        .unwrap();
    let pair = service.issue_credentials(&login, CLI).await.unwrap();
    let admin = service.check_access(&pair.access, CLI).await.unwrap();
    let proof = service
        .flow
        .reauthenticate(
            &admin,
            CLI,
            PEER,
            crate::Purpose::Settings,
            None,
            |_| async { Ok(true) },
        )
        .await
        .unwrap();
    let Decision::Read(current) = service.flow.settings(&admin, None).await.unwrap() else {
        panic!("missing settings")
    };
    let save = Save {
        revision: current.revision(),
        key: format!("set-{}", current.revision()),
        proof: Some(proof),
        changes: [
            ("idleMinutes", Some(Value::Number(1))),
            (
                "approval",
                Some(Value::Choice(if deny { "deny" } else { "wait" })),
            ),
            ("approvalTimeoutMinutes", Some(Value::Number(2))),
        ]
        .into(),
    };
    assert!(matches!(
        service.flow.settings(&admin, Some(save)).await.unwrap(),
        Decision::Read(_)
    ));
    Ok(())
}

#[tokio::test(flavor = "current_thread")]
async fn expiry_keeps_pending_work_and_never_allows_late_decisions() -> sqlx::Result<()> {
    for mode in ["wait", "pending", "accepted", "rollback"] {
        let root = Root::new(mode);
        let mut service = root.open().await;
        seed(&mut service).await?;
        let user = actor(&mut service, 1).await;
        policy(&mut service, mode != "wait").await?;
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
        // Changing policy can neither shorten nor extend an issued prompt.
        policy(&mut service, mode == "wait").await?;
        service.at(1119);
        service.flow.tick(&mut pool, OPEN).await.unwrap();
        assert_eq!((pool.running(), pool.residents()), (1, 1));
        let reply = super::budgets::input(
            command.session,
            "late",
            ack.revision,
            "approval.respond",
            json!({"approvalId":id,"decision":"allow"}),
        );
        if mode == "accepted" {
            service.flow.submit(&user, &reply).await.unwrap();
            service
                .flow
                .store
                .assert_expiry_during_inspection(&id, 1120)
                .await?;
        }
        service.at(1120);
        if mode == "wait" {
            service.flow.tick(&mut pool, OPEN).await.unwrap();
            assert_eq!(pool.running(), 1);
            assert_eq!(
                sqlx::query_scalar::<_, i64>("SELECT count(*) FROM live_requests")
                    .fetch_one(service.db())
                    .await?,
                2
            );
            service.flow.submit(&user, &reply).await.unwrap();
        } else if mode == "rollback" {
            service.db().execute("CREATE TEMP TRIGGER stop_expiry BEFORE INSERT ON events WHEN NEW.kind='approval.expired'
                BEGIN SELECT RAISE(ABORT,'expiry rollback'); END").await?;
            assert!(service.flow.tick(&mut pool, OPEN).await.is_err());
            assert_eq!(
                sqlx::query_scalar::<_, i64>("SELECT count(*) FROM live_requests")
                    .fetch_one(service.db())
                    .await?,
                2
            );
        } else {
            if mode == "pending" {
                assert!(matches!(
                    service.flow.submit(&user, &reply).await,
                    Err(Error::Conflict)
                ));
            }
            service.flow.tick(&mut pool, OPEN).await.unwrap();
            assert_eq!((pool.running(), pool.residents()), (0, 1));
            let counts:(i64,i64,i64,i64,i64)=sqlx::query_as("SELECT
                sum(kind='approval.expired'),sum(kind='input.invalidated'),sum(kind='turn.interrupted'),
                sum(kind='tool.started'),(SELECT count(*) FROM interaction_requests WHERE state='cancelled' AND attempted_at IS NULL)
                FROM events").fetch_one(service.db()).await?;
            assert_eq!(counts, (1, 1, 1, 0, 2));
            service.at(1180);
            service.flow.tick(&mut pool, OPEN).await.unwrap();
            assert_eq!(pool.residents(), 0);
        }
        service.close().await.unwrap();
    }
    Ok(())
}
