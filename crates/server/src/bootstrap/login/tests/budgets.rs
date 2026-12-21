//! Three Mock sessions share two independent admission limits. All action
//! transitions still go through the authoritative command and dispatch stores.
use super::{
    dispatch::{actor, seed},
    *,
};
use crate::{
    MockLimits,
    application::login::{
        commands::Submission,
        playback::{Open, Pool},
        projects::Error,
    },
    authorization::SessionId,
};
use serde_json::{Value, json};
use yiwocode_protocol::command::Route;
const OPEN: Open = |receiver| Some(Box::new(receiver.take_stream()?));

pub(super) fn input(
    id: SessionId,
    key: &str,
    revision: i64,
    kind: &str,
    payload: Value,
) -> Submission {
    let body = json!({"kind":"command","version":1,"id":key,"sessionId":id.encode(),"expectedRevision":revision,
        "type":kind,"payload":payload});
    crate::interfaces::commands::decode(
        Route::WebSocket {
            negotiated_version: 1,
        },
        body.to_string().as_bytes(),
    )
    .unwrap()
}

async fn sessions(service: &mut PasswordService) -> sqlx::Result<PasswordSession> {
    seed(service).await?;
    let user = actor(service, 1).await;
    for n in 3..=5 {
        let id = SessionId::from(n);
        if n > 3 {
            sqlx::query("INSERT INTO sessions(session_id,owner_id,workspace_id,title,profile_id,profile_revision,model,created_at,create_key)
                SELECT ?,owner_id,workspace_id,title,profile_id,profile_revision,model,created_at,randomblob(32) FROM sessions WHERE session_id=?")
                .bind(id.encode()).bind(SessionId::from(3).encode()).execute(service.db()).await?;
        }
    }
    Ok(user)
}

async fn prepare(service: &mut PasswordService) -> sqlx::Result<PasswordSession> {
    let user = sessions(service).await?;
    for n in 3..=5 {
        let id = SessionId::from(n);
        let binding: String =
            sqlx::query_scalar("SELECT binding_id FROM bindings WHERE session_id=?")
                .bind(id.encode())
                .fetch_one(service.db())
                .await?;
        for (key, revision) in [("first", 1), ("second", 2)] {
            let command = input(
                id,
                key,
                revision,
                "queue.add",
                json!({"bindingId":binding,"content":[{"type":"text","text":"fixture"}]}),
            );
            service.flow.submit(&user, &command).await.unwrap();
        }
    }
    Ok(user)
}

async fn drain(service: &mut PasswordService, pool: &mut Pool, running: usize, resident: usize) {
    for _ in 0..100 {
        let changed = service.flow.tick(pool, OPEN).await.unwrap();
        assert!(pool.running() <= running && pool.residents() <= resident);
        if !changed {
            assert_eq!(pool.running(), 0);
            return;
        }
    }
    panic!("Mock queue failed to drain");
}

#[tokio::test(flavor = "current_thread")]
async fn budgets_rotate_sessions_preserving_fifo() -> sqlx::Result<()> {
    let root = Root::new("budget-fair");
    let mut service = root.open().await;
    prepare(&mut service).await?;
    service.set_mock_limits(MockLimits::new(1, 2).unwrap());
    let mut pool = Pool::default();
    drain(&mut service, &mut pool, 1, 2).await;
    assert_eq!(pool.residents(), 2);
    let actual:Vec<(String,String)>=sqlx::query_as("SELECT c.session_id,c.request_id FROM dispatch_claims d JOIN commands c USING(command_id) ORDER BY d.rowid")
       .fetch_all(service.db()).await?;
    let expected: Vec<_> = ["first", "second"]
        .into_iter()
        .flat_map(|key| (3..=5).map(move |id| (SessionId::from(id).encode(), key.to_owned())))
        .collect();
    assert_eq!(actual, expected);
    service.close().await.unwrap();
    Ok(())
}

#[tokio::test(flavor = "current_thread")]
async fn budgets_downshift_keeps_running_until_terminal() -> sqlx::Result<()> {
    let root = Root::new("budget-change");
    let mut service = root.open().await;
    let user = prepare(&mut service).await?;
    service.set_mock_limits(MockLimits::new(3, 2).unwrap());
    let mut pool = Pool::default();
    for _ in 0..3 {
        assert!(service.flow.tick(&mut pool, OPEN).await.unwrap());
    }
    assert_eq!((pool.running(), pool.residents()), (2, 2));
    assert!(service.claim_mock(SessionId::from(5)).await.is_err());
    service.set_mock_limits(MockLimits::new(1, 1).unwrap());
    assert!(service.flow.tick(&mut pool, OPEN).await.unwrap());
    assert_eq!((pool.running(), pool.residents()), (2, 2));
    let id = SessionId::from(3);
    let (turn,rev):(String,i64)=sqlx::query_as("SELECT turn_id,revision FROM turns JOIN sessions USING(session_id) WHERE session_id=? AND state='running'")
        .bind(id.encode()).fetch_one(service.db()).await?;
    let stop = input(id, "stop", rev, "turn.interrupt", json!({"turnId":turn}));
    service.flow.submit(&user, &stop).await.unwrap();
    assert_eq!(pool.running(), 2);
    let again = input(
        id,
        "again",
        rev + 1,
        "turn.start",
        json!({"content":[{"type":"text","text":"fixture"}]}),
    );
    assert!(matches!(
        service.flow.submit(&user, &again).await,
        Err(Error::Busy)
    ));
    for _ in 0..5 {
        if pool.running() == 1 {
            break;
        }
        service.flow.tick(&mut pool, OPEN).await.unwrap();
    }
    assert_eq!((pool.running(), pool.residents()), (1, 1));
    assert_eq!(
        sqlx::query_scalar::<_, i64>("SELECT count(*) FROM dispatch_attempts")
            .fetch_one(service.db())
            .await?,
        2
    );
    drain(&mut service, &mut pool, 1, 1).await;
    let totals: (i64, i64, i64) = sqlx::query_as(
        "SELECT sum(state='interrupted'),sum(state='completed'),count(*) FROM turns",
    )
    .fetch_one(service.db())
    .await?;
    assert_eq!(totals, (1, 5, 6));
    service.close().await.unwrap();
    Ok(())
}

#[tokio::test(flavor = "current_thread")]
async fn budgets_default_admits_three_distinct_sessions() -> sqlx::Result<()> {
    let root = Root::new("budget-default");
    let mut service = root.open().await;
    prepare(&mut service).await?;
    let mut pool = Pool::default();
    assert_eq!(service.flow.limits.turns(), 4);
    assert_eq!(service.flow.limits.residents(), 8);
    for _ in 0..4 {
        assert!(service.flow.tick(&mut pool, OPEN).await.unwrap());
    }
    assert_eq!((pool.running(), pool.residents()), (3, 3));
    drain(&mut service, &mut pool, 3, 3).await;
    assert_eq!(pool.residents(), 3);
    assert_eq!(
        sqlx::query_scalar::<_, i64>("SELECT count(*) FROM turns WHERE state='completed'")
            .fetch_one(service.db())
            .await?,
        6
    );
    service.close().await.unwrap();
    Ok(())
}

#[tokio::test(flavor = "current_thread")]
async fn budgets_rotate_mixed_work_under_interrupt_pressure() -> sqlx::Result<()> {
    let root = Root::new("budget-mixed");
    let mut service = root.open().await;
    let user = sessions(&mut service).await?;
    service.set_mock_limits(MockLimits::new(3, 3).unwrap());
    let mut pool = Pool::default();
    let queued = SessionId::from(5);
    let binding: String = sqlx::query_scalar("SELECT binding_id FROM bindings WHERE session_id=?")
        .bind(queued.encode())
        .fetch_one(service.db())
        .await?;
    let add = input(
        queued,
        "queued",
        1,
        "queue.add",
        json!({"bindingId":binding,"content":[{"type":"text","text":"fixture"}]}),
    );
    service.flow.submit(&user, &add).await.unwrap();
    let immediate = |id, key, revision| {
        input(
            id,
            key,
            revision,
            "turn.start",
            json!({"content":[{"type":"text","text":"fixture"}]}),
        )
    };
    let a = SessionId::from(3);
    let b = SessionId::from(4);
    for id in [a, b] {
        service
            .flow
            .submit(&user, &immediate(id, "start", 1))
            .await
            .unwrap();
    }
    for id in [a, b] {
        assert!(service.flow.tick(&mut pool, OPEN).await.unwrap());
        let receipt = service.flow.lookup(&user, id, "start").await.unwrap();
        assert_eq!(receipt.state, "attempting");
        let stop = input(
            id,
            "stop",
            2,
            "turn.interrupt",
            json!({"turnId":receipt.turn_id}),
        );
        service.flow.submit(&user, &stop).await.unwrap();
    }
    // The first immediate producer is ready again before the third tick.
    // It must not leapfrog a different session's continuously eligible head.
    service
        .flow
        .submit(&user, &immediate(a, "again", 4))
        .await
        .unwrap();
    assert!(service.flow.tick(&mut pool, OPEN).await.unwrap());
    assert_eq!(
        service
            .flow
            .lookup(&user, queued, "queued")
            .await
            .unwrap()
            .state,
        "attempting"
    );
    drain(&mut service, &mut pool, 3, 3).await;
    assert_eq!(
        service.flow.lookup(&user, a, "again").await.unwrap().state,
        "completed"
    );
    service.close().await.unwrap();
    Ok(())
}

#[tokio::test(flavor = "current_thread")]
async fn budgets_saved_residence_trims_only_idle_and_blocks_claims() -> sqlx::Result<()> {
    use crate::application::login::settings::{Decision, Save};
    use crate::domain::settings::Value as Setting;
    let root = Root::new("budget-resident");
    let mut service = root.open().await;
    let user = sessions(&mut service).await?;
    service
        .db()
        .execute("INSERT INTO password_policy(user_id) VALUES ('other')")
        .await?;
    let login = service
        .flow
        .login("other", PEER, CLI, |_| async { Ok(true) })
        .await
        .unwrap();
    let pair = service.issue_credentials(&login, CLI).await.unwrap();
    let admin = service.check_access(&pair.access, CLI).await.unwrap();
    let mut pool = Pool::default();
    for n in 3..=5 {
        let id = SessionId::from(n);
        let start = input(
            id,
            "start",
            1,
            "turn.start",
            json!({"content":[{"type":"text","text":"fixture"}]}),
        );
        service.flow.submit(&user, &start).await.unwrap();
        if n == 3 {
            drain(&mut service, &mut pool, 1, 1).await;
        }
    }
    for _ in 0..3 {
        assert!(service.flow.tick(&mut pool, OPEN).await.unwrap());
    }
    assert_eq!((pool.running(), pool.residents()), (2, 3));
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
    let save = Save {
        revision: 1,
        key: "resident".into(),
        proof: Some(proof),
        changes: [("residentAgents", Some(Setting::Number(1)))].into(),
    };
    assert!(matches!(
        service.flow.settings(&admin, Some(save)).await.unwrap(),
        Decision::Read(_)
    ));
    assert!(service.flow.tick(&mut pool, OPEN).await.unwrap());
    assert_eq!((pool.running(), pool.residents()), (2, 2));

    let id = SessionId::from(3);
    let (revision,binding):(i64,String)=sqlx::query_as("SELECT revision,binding_id FROM sessions JOIN bindings USING(session_id) WHERE session_id=?")
        .bind(id.encode()).fetch_one(service.db()).await?;
    let queued = input(
        id,
        "queued",
        revision,
        "queue.add",
        json!({"bindingId":binding,"content":[{"type":"text","text":"fixture"}]}),
    );
    service.flow.submit(&user, &queued).await.unwrap();
    assert!(matches!(
        service.flow.claim_mock(id).await,
        Err(Error::Busy)
    ));
    for _ in 0..40 {
        service.flow.tick(&mut pool, OPEN).await.unwrap();
        if pool.running() < 2 {
            break;
        }
        assert_eq!(pool.residents(), 2);
    }
    assert_eq!((pool.running(), pool.residents()), (1, 1));
    assert_eq!(
        sqlx::query_scalar::<_, i64>("SELECT count(*) FROM dispatch_attempts")
            .fetch_one(service.db())
            .await?,
        3
    );
    drain(&mut service, &mut pool, 1, 1).await;
    assert_eq!(
        sqlx::query_scalar::<_, i64>("SELECT count(*) FROM turns WHERE state='completed'")
            .fetch_one(service.db())
            .await?,
        4
    );
    service.close().await.unwrap();
    Ok(())
}

#[tokio::test(flavor = "current_thread")]
async fn expiry_reclaims_recoverable_idle_at_the_default_threshold() -> sqlx::Result<()> {
    let root = Root::new("idle-default");
    let mut service = root.open().await;
    let user = sessions(&mut service).await?;
    service
        .flow
        .submit(&user, &super::dispatch::input("start"))
        .await
        .unwrap();
    let mut pool = Pool::default();
    drain(&mut service, &mut pool, 1, 1).await;
    for (now, expected) in [(999, 1), (1899, 1), (1900, 0)] {
        service.at(now);
        service.flow.tick(&mut pool, OPEN).await.unwrap();
        assert_eq!(pool.residents(), expected);
    }
    service.close().await.unwrap();
    Ok(())
}

#[tokio::test(flavor = "current_thread")]
async fn expiry_preserves_nonrecoverable_resident_and_waits_for_space() -> sqlx::Result<()> {
    use crate::application::login::playback::Output;
    struct Protected(crate::MockTurn);
    impl Iterator for Protected {
        type Item = crate::StreamEvent;
        fn next(&mut self) -> Option<Self::Item> {
            self.0.next()
        }
    }
    impl Output for Protected {
        fn cancel(&mut self) {
            self.0.cancel();
        }
    }
    let root = Root::new("protected");
    let mut service = root.open().await;
    let user = sessions(&mut service).await?;
    let mut pool = Pool::default();
    let start = |n| {
        input(
            SessionId::from(n),
            "start",
            1,
            "turn.start",
            json!({"content":[{"type":"text","text":"fixture"}]}),
        )
    };
    service.flow.submit(&user, &start(3)).await.unwrap();
    service
        .flow
        .tick(&mut pool, |receiver| {
            Some(Box::new(Protected(receiver.take_stream()?)))
        })
        .await
        .unwrap();
    drain(&mut service, &mut pool, 1, 1).await;
    // Revoke after claim but before delivery. A denied attempt cannot
    // destroy the protected receiver that was about to be reused.
    let id = SessionId::from(3);
    let rev = sqlx::query_scalar("SELECT revision FROM sessions WHERE session_id=?")
        .bind(id.encode())
        .fetch_one(service.db())
        .await?;
    let again = input(
        id,
        "again",
        rev,
        "turn.start",
        json!({"content":[{"type":"text","text":"fixture"}]}),
    );
    service.flow.submit(&user, &again).await.unwrap();
    service
        .db()
        .execute(
            "CREATE TEMP TRIGGER revoke_after_claim AFTER INSERT ON dispatch_claims
        BEGIN UPDATE password_policy SET disabled=1 WHERE user_id='fixture-id'; END",
        )
        .await?;
    service.flow.tick(&mut pool, OPEN).await.unwrap();
    assert_eq!((pool.running(), pool.residents()), (0, 1));
    service.db().execute("DROP TRIGGER revoke_after_claim; UPDATE password_policy SET disabled=0 WHERE user_id='fixture-id'").await?;
    service.flow.submit(&user, &start(4)).await.unwrap();
    drain(&mut service, &mut pool, 1, 2).await;
    assert_eq!(pool.residents(), 2);
    service.flow.submit(&user, &start(5)).await.unwrap();
    service.set_mock_limits(MockLimits::new(2, 1).unwrap());
    service.at(1900);
    service.flow.tick(&mut pool, OPEN).await.unwrap();
    assert_eq!((pool.running(), pool.residents()), (0, 1));
    assert_eq!(
        sqlx::query_scalar::<_, i64>("SELECT count(*) FROM dispatch_claims")
            .fetch_one(service.db())
            .await?,
        3
    );
    service.set_mock_limits(MockLimits::new(2, 2).unwrap());
    drain(&mut service, &mut pool, 1, 2).await;
    assert_eq!(pool.residents(), 2);
    service.close().await.unwrap();
    Ok(())
}

#[tokio::test(flavor = "current_thread")]
async fn disconnect_downgrade_before_admission_cannot_arm_a_new_turn() -> sqlx::Result<()> {
    use crate::application::login::sessions::{Operation, Share};
    let root = Root::new("disconnect-downgrade");
    let mut service = root.open().await;
    let owner = sessions(&mut service).await?;
    service
        .db()
        .execute("INSERT INTO password_policy(user_id) VALUES('other')")
        .await?;
    let id = SessionId::from(3);
    let share = |revision, control| {
        Operation::Share(Share {
            session: id,
            target: "other".into(),
            grant: true,
            control,
            revision,
            key: format!("change-{revision}"),
        })
    };
    service
        .flow
        .sessions(&owner, share(1, Some(false)))
        .await
        .unwrap();
    let mut pool = Pool::default();
    let stale = pool.attach(id);
    service
        .flow
        .submit(&owner, &super::dispatch::input("send"))
        .await
        .unwrap();
    service.flow.sessions(&owner, share(2, None)).await.unwrap();
    // The old cursor has not yet observed the downgrade.
    assert!(service.flow.tick(&mut pool, OPEN).await.unwrap());
    assert_eq!(pool.running(), 1);
    assert!(!pool.connected(id));
    drop(stale);
    let current = pool.attach(id);
    assert!(pool.connected(id));
    drop(current);
    assert!(!pool.connected(id));
    drain(&mut service, &mut pool, 1, 1).await;
    service.close().await.unwrap();
    Ok(())
}
