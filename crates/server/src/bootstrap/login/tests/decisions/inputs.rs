//! Exercise the real command store against an isolated, already waiting
//! Codex lease. No external receiver is launched by this test.
use super::*;
use crate::application::login::{
    replay::Data,
    sessions::{Operation, Output},
};
use crate::authorization::SessionId;

#[tokio::test(flavor = "current_thread")]
async fn native_question_requires_current_access_lease_and_one_reply() -> sqlx::Result<()> {
    for mode in ["answer", "expire", "withdraw"] {
        let root = Root::new(&format!("question-{mode}"));
        let mut service = root.open().await;
        seed(&mut service).await?;
        let first = actor(&mut service, 1).await;
        let second = actor(&mut service, 2).await;
        let id = SessionId::from(4);
        super::super::dispatch::seed_coding(&mut service).await?;
        let mut start = super::super::budgets::input(
            id,
            "begin",
            1,
            "turn.start",
            json!({"content":[{"type":"text","text":"example"}]}),
        );
        assert!(matches!(
            service.flow.submit(&first, &start).await,
            Err(Error::Expired)
        ));
        start.checked_binding = Some("other".into());
        assert!(matches!(
            service.flow.submit(&first, &start).await,
            Err(Error::Conflict)
        ));
        // The isolated command-store fixture supplies the result of the host check.
        start.checked_binding = Some(format!("{:032x}", 5));
        let ack = service.flow.submit(&first, &start).await.unwrap();
        start.checked_binding = None;
        assert_eq!(
            service.flow.submit(&first, &start).await.unwrap().turn_id,
            ack.turn_id
        );
        service
            .db()
            .execute(
                "INSERT INTO native_leases(namespace,native_id,binding_id,generation,holder)
             VALUES('codex-native','original',printf('%032x',5),1,zeroblob(16));
             INSERT INTO dispatch_claims SELECT command_id,1,zeroblob(16),1000 FROM turns;
             INSERT INTO dispatch_attempts SELECT command_id,1,printf('%032x',6),1000 FROM turns;
             UPDATE outbox SET state='attempting';
             UPDATE turns SET state='waiting_input';
             INSERT INTO coding_turns SELECT command_id,'native-turn' FROM turns;
             INSERT INTO interaction_requests(request_id,command_id,generation,kind,state)
             SELECT printf('%032x',7),command_id,1,'input','pending' FROM turns;
             INSERT INTO coding_inputs(request_id,detail,question_count,expires_at)
             VALUES(printf('%032x',7),'Which fruit and drink?',2,1100)",
            )
            .await?;
        let prompt = format!("{:032x}", 7);
        let answer = |key: &str, value: &str| {
            super::super::budgets::input(
                id,
                key,
                ack.revision,
                "input.respond",
                json!({"inputId":prompt,"value":value}),
            )
        };
        let reply = answer("reply", "Other\nTea");
        let Output::Recovery(view) = service
            .flow
            .sessions(&second, Operation::Recovery(id, None))
            .await
            .unwrap()
        else {
            panic!("expected snapshot")
        };
        let Data::Snapshot { prompts, .. } = view.data else {
            panic!("missing snapshot")
        };
        assert_eq!(prompts.len(), 1);
        assert_eq!(prompts[0].id, prompt);
        assert_eq!(prompts[0].question_count, Some(2));
        assert!(!prompts[0].approval);
        assert_eq!(prompts[0].detail.as_deref(), Some("Which fruit and drink?"));
        assert!(matches!(
            service
                .flow
                .submit(&second, &answer("reply", "Only one"))
                .await,
            Err(Error::Invalid)
        ));
        let wrong = super::super::budgets::input(
            id,
            "allow",
            ack.revision,
            "approval.respond",
            json!({"approvalId":prompt,"decision":"allow"}),
        );
        assert!(matches!(
            service.flow.submit(&second, &wrong).await,
            Err(Error::Conflict)
        ));
        service
            .db()
            .execute("UPDATE native_leases SET generation=2")
            .await?;
        assert!(matches!(
            service.flow.submit(&second, &reply).await,
            Err(Error::Conflict)
        ));
        service
            .db()
            .execute("UPDATE native_leases SET generation=1")
            .await?;
        match mode {
            "answer" => {
                for _ in 0..2 {
                    assert_eq!(
                        service.flow.submit(&second, &reply).await.unwrap().state,
                        "accepted"
                    );
                }
                assert!(matches!(
                    service
                        .flow
                        .submit(&first, &answer("rival", "Other\nCoffee"))
                        .await,
                    Err(Error::Conflict)
                ));
                // A restart after acceptance cannot reconstruct the native
                // ticket. Record that the accepted answer was never sent.
                service.flow.recover_mock().await.unwrap();
                assert_eq!(
                    service.flow.submit(&second, &reply).await.unwrap().state,
                    "cancelled"
                );
                let withdrawn: i64 = sqlx::query_scalar(
                    "SELECT count(*) FROM events WHERE kind='input.invalidated'
                     AND json_extract(payload,'$.promptId')=?",
                )
                .bind(&prompt)
                .fetch_one(service.db())
                .await?;
                assert_eq!(withdrawn, 1);
                service.db().execute("DELETE FROM project_members").await?;
                assert!(matches!(
                    service.flow.submit(&second, &reply).await,
                    Err(Error::Forbidden)
                ));
            }
            "expire" => {
                service.at(1100);
                let Output::Recovery(view) = service
                    .flow
                    .sessions(&second, Operation::Recovery(id, None))
                    .await
                    .unwrap()
                else {
                    panic!("expected snapshot")
                };
                assert!(matches!(view.data, Data::Snapshot { prompts, .. } if prompts.is_empty()));
                assert!(matches!(
                    service.flow.submit(&second, &reply).await,
                    Err(Error::Conflict)
                ));
            }
            _ => {
                service.flow.recover_mock().await.unwrap();
                assert!(matches!(
                    service.flow.submit(&second, &reply).await,
                    Err(Error::Conflict)
                ));
            }
        }
        let effects: (i64, i64) = sqlx::query_as(
            "SELECT (SELECT count(*) FROM commands WHERE operation='input.respond'),
             (SELECT count(*) FROM events WHERE kind='input.resolved')",
        )
        .fetch_one(service.db())
        .await?;
        let expected = i64::from(mode == "answer");
        assert_eq!(effects, (expected, expected));
        service.close().await.unwrap();
    }
    Ok(())
}

// Hold a scripted receiver after acceptance but before delivery. The
// coordinator must recheck the immutable question deadline on that tick.
#[tokio::test(flavor = "current_thread")]
async fn accepted_question_can_expire_before_the_first_attempt() -> sqlx::Result<()> {
    let root = Root::new("input-attempt-expiry");
    let mut service = root.open().await;
    seed(&mut service).await?;
    let sender = actor(&mut service, 1).await;
    let responder = actor(&mut service, 2).await;
    let command = input("begin");
    let ack = service.flow.submit(&sender, &command).await.unwrap();
    let mut pool = Pool::default();
    for _ in 0..2 {
        service.flow.tick(&mut pool, OPEN).await.unwrap();
    }
    let id: String = sqlx::query_scalar(
        "INSERT INTO coding_inputs(request_id,detail,question_count,expires_at)
         SELECT request_id,'Which fruit?',1,1100 FROM live_requests WHERE kind='input'
         RETURNING request_id",
    )
    .fetch_one(service.db())
    .await?;
    let reply = super::super::budgets::input(
        command.session,
        "reply",
        ack.revision,
        "input.respond",
        json!({"inputId":id,"value":"Pear"}),
    );
    service.at(1099);
    service.flow.submit(&responder, &reply).await.unwrap();
    service.at(1100);
    service.flow.tick(&mut pool, OPEN).await.unwrap();
    let row: (String, bool, i64) = sqlx::query_as(
        "SELECT state,attempted_at IS NULL,(SELECT count(*) FROM events WHERE kind='input.expired')
         FROM interaction_requests WHERE request_id=?",
    )
    .bind(id)
    .fetch_one(service.db())
    .await?;
    assert_eq!(row, ("cancelled".into(), true, 1));
    assert_eq!(pool.running(), 0);
    service.close().await.unwrap();
    Ok(())
}
