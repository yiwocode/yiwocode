//! Durable queue boundaries with two independent SQLite writers.
use super::{
    dispatch::{actor, seed},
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
use serde_json::{Value, json};
use sqlx::Connection;
use yiwocode_protocol::command::Route;

pub(super) fn request(key: &str, revision: i64, operation: &str, payload: Value) -> Submission {
    let input = json!({"kind":"command","version":1,"id":key,"sessionId":SessionId::from(3).encode(),
        "expectedRevision":revision,"type":operation,"payload":payload});
    crate::interfaces::commands::decode(
        Route::WebSocket {
            negotiated_version: 1,
        },
        input.to_string().as_bytes(),
    )
    .unwrap()
}
pub(super) fn add(key: &str, revision: i64, binding: &str) -> Submission {
    request(
        key,
        revision,
        "queue.add",
        json!({"bindingId":binding,"content":[{"type":"text","text":"fixture"}]}),
    )
}

#[tokio::test(flavor = "current_thread")]
async fn queue_race_restart_cancel_and_revoke() -> sqlx::Result<()> {
    let root = Root::new("editable-queue");
    let mut service = root.open().await;
    seed(&mut service).await?;
    let id = SessionId::from(3);
    let first = actor(&mut service, 1).await;
    let second = actor(&mut service, 2).await;
    let binding: String = sqlx::query_scalar("SELECT binding_id FROM bindings")
        .fetch_one(service.db())
        .await?;
    let a = service
        .flow
        .submit(&first, &add("first", 1, &binding))
        .await
        .unwrap();
    let b = service
        .flow
        .submit(&first, &add("second", 2, &binding))
        .await
        .unwrap();
    let edit = request(
        "edit",
        3,
        "queue.update",
        json!({"entryId":a.turn_id,"content":[{"type":"text","text":"edited"}]}),
    );
    let cancel = request("cancel", 3, "queue.cancel", json!({"entryId":a.turn_id}));
    let db = SqliteConnection::connect_with(
        &sqlx::sqlite::SqliteConnectOptions::new().filename(root.0.join("yiwocode.sqlite3")),
    )
    .await?;
    let mut rival = Store::new(db, None, None, None);
    let (edited, cancelled) = tokio::join!(
        service.flow.submit(&second, &edit),
        rival.receipt(
            &first,
            id,
            "cancel",
            Some(&cancel),
            crate::MockLimits::default(),
            &|| Ok(1000)
        )
    );
    rival.0.close().await?;
    let target = match (edited, cancelled) {
        (Ok(e), Err(Error::Conflict)) => {
            assert_eq!(e.turn_id, a.turn_id);
            a.turn_id
        }
        (Err(Error::Conflict), Ok(_)) => b.turn_id,
        (a, b) => panic!(
            "expected exactly one queue mutation {:?} {:?}",
            a.err(),
            b.err()
        ),
    };
    service
        .flow
        .submit(&first, &add("third", 4, &binding))
        .await
        .unwrap();
    let old = service.claim_mock(id).await.unwrap();
    service.close().await.unwrap();
    let mut service = root.open().await;
    let login = actor(&mut service, 3).await;
    let current = service.claim_mock(id).await.unwrap();
    let mut receiver = MockReceiver::default();
    assert!(service.deliver_mock(&old, &mut receiver).await.is_err());
    let revision = sqlx::query_scalar("SELECT revision FROM sessions")
        .fetch_one(service.db())
        .await?;
    let withdraw = request(
        "withdraw",
        revision,
        "queue.cancel",
        json!({"entryId":target}),
    );
    service.flow.submit(&login, &withdraw).await.unwrap();
    assert!(service.deliver_mock(&current, &mut receiver).await.is_err());
    let other = service.claim_mock(id).await.unwrap();
    service.db().execute("DELETE FROM project_members").await?;
    assert!(service.deliver_mock(&other, &mut receiver).await.is_err());
    assert_eq!(receiver.calls(), 0);
    let totals:(i64,i64)=sqlx::query_as("SELECT (SELECT count(*) FROM dispatch_attempts),count(*) FROM native_leases WHERE holder IS NOT NULL").fetch_one(service.db()).await?;
    assert_eq!(totals, (0, 0));
    service.close().await.unwrap();
    Ok(())
}

#[tokio::test(flavor = "current_thread")]
async fn queue_edit_keeps_position_and_uses_editing_device() -> sqlx::Result<()> {
    let root = Root::new("queue-order");
    let mut service = root.open().await;
    seed(&mut service).await?;
    let author = actor(&mut service, 1).await;
    let editor = actor(&mut service, 2).await;
    let binding: String = sqlx::query_scalar("SELECT binding_id FROM bindings")
        .fetch_one(service.db())
        .await?;
    let first = service
        .flow
        .submit(&author, &add("first", 1, &binding))
        .await
        .unwrap();
    service
        .flow
        .submit(&author, &add("next", 2, &binding))
        .await
        .unwrap();
    let edit = request(
        "edit",
        3,
        "queue.update",
        json!({"entryId":first.turn_id,"content":[{"type":"text","text":"edited"}]}),
    );
    service.flow.submit(&editor, &edit).await.unwrap();
    service.close().await.unwrap();
    let mut service = root.open().await;
    let mut active = crate::application::login::playback::Pool::default();
    let open: crate::application::login::playback::Open =
        |receiver| Some(Box::new(receiver.take_stream()?));
    for _ in 0..50 {
        if !service.flow.tick(&mut active, open).await.unwrap() {
            break;
        }
    }
    let rows: Vec<(String, Vec<u8>, String, String)> = sqlx::query_as(
        "SELECT c.request_id,c.device_id,c.binding_id,i.body
        FROM items i JOIN commands c USING(command_id) WHERE i.role='user' ORDER BY i.position",
    )
    .fetch_all(service.db())
    .await?;
    assert_eq!(
        rows,
        vec![
            ("edit".into(), vec![2; 16], binding.clone(), "edited".into()),
            ("next".into(), vec![1; 16], binding, "fixture".into())
        ]
    );
    assert_eq!(
        sqlx::query_scalar::<_, i64>(
            "SELECT count(*) FROM queue_events WHERE kind='queue.dispatched'"
        )
        .fetch_one(service.db())
        .await?,
        2
    );
    service.close().await.unwrap();
    Ok(())
}

#[tokio::test(flavor = "current_thread")]
async fn queue_attempt_freezes_later_entries_after_restart() -> sqlx::Result<()> {
    let root = Root::new("queue-uncertain");
    let mut service = root.open().await;
    seed(&mut service).await?;
    let author = actor(&mut service, 1).await;
    let id = SessionId::from(3);
    let binding: String = sqlx::query_scalar("SELECT binding_id FROM bindings")
        .fetch_one(service.db())
        .await?;
    let first = service
        .flow
        .submit(&author, &add("first", 1, &binding))
        .await
        .unwrap();
    let next = service
        .flow
        .submit(&author, &add("next", 2, &binding))
        .await
        .unwrap();
    let claim = service.claim_mock(id).await.unwrap();
    let mut receiver = MockReceiver::default();
    service.deliver_mock(&claim, &mut receiver).await.unwrap();
    assert_eq!(receiver.calls(), 1);
    let cancel = request("late", 5, "queue.cancel", json!({"entryId":first.turn_id}));
    assert!(matches!(
        service.flow.submit(&author, &cancel).await,
        Err(Error::Conflict)
    ));
    service.close().await.unwrap();
    let mut service = root.open().await;
    let login = actor(&mut service, 2).await;
    let receipt = service.flow.lookup(&login, id, "first").await.unwrap();
    assert_eq!(receipt.state, "unknown");
    assert_eq!(
        service.flow.lookup(&login, id, "next").await.unwrap().state,
        "blocked"
    );
    let resolve = request(
        "close",
        7,
        "dispatch.resolve",
        json!({"attemptId":receipt.attempt.unwrap().id,"decision":"closeWithoutRetry","acknowledgeRisk":true}),
    );
    let closed = service.flow.submit(&login, &resolve).await.unwrap();
    assert_eq!(closed.attempt.unwrap().operation, "queue.add");
    assert!(service.claim_mock(id).await.is_err());
    let cancel = request(
        "withdraw",
        8,
        "queue.cancel",
        json!({"entryId":next.turn_id}),
    );
    service.flow.submit(&login, &cancel).await.unwrap();
    assert_eq!(
        sqlx::query_scalar::<_, i64>("SELECT count(*) FROM dispatch_attempts")
            .fetch_one(service.db())
            .await?,
        1
    );
    service.close().await.unwrap();
    Ok(())
}

#[tokio::test(flavor = "current_thread")]
async fn queue_revoked_device_cannot_be_replaced_or_dispatched() -> sqlx::Result<()> {
    let root = Root::new("queue-device");
    let mut service = root.open().await;
    seed(&mut service).await?;
    let author = actor(&mut service, 1).await;
    let editor = actor(&mut service, 2).await;
    let id = SessionId::from(3);
    let binding: String = sqlx::query_scalar("SELECT binding_id FROM bindings")
        .fetch_one(service.db())
        .await?;
    let first = service
        .flow
        .submit(&author, &add("first", 1, &binding))
        .await
        .unwrap();
    sqlx::query("UPDATE device_families SET revoked_at=1000 WHERE login_id=?")
        .bind(&author.login_id)
        .execute(service.db())
        .await?;
    let edit = request(
        "edit",
        2,
        "queue.update",
        json!({"entryId":first.turn_id,"content":[{"type":"text","text":"edited"}]}),
    );
    assert!(matches!(
        service.flow.submit(&editor, &edit).await,
        Err(Error::Forbidden)
    ));
    assert!(service.claim_mock(id).await.is_err());
    assert_eq!(
        service
            .flow
            .lookup(&editor, id, "first")
            .await
            .unwrap()
            .state,
        "cancelled"
    );
    service.close().await.unwrap();
    Ok(())
}

#[tokio::test(flavor = "current_thread")]
async fn restored_claim_cannot_deliver_or_repeat_an_uncertain_attempt() -> sqlx::Result<()> {
    use database::{backup, restore};
    for (sent, revoke) in [(false, true), (true, true), (false, false)] {
        let root = Root::new("restore-claim");
        let mut service = root.open().await;
        seed(&mut service).await?;
        let now = sqlx::query_scalar("SELECT unixepoch()")
            .fetch_one(service.db())
            .await?;
        service.at(now);
        let owner = actor(&mut service, 1).await;
        let id = SessionId::from(3);
        let binding: String = sqlx::query_scalar("SELECT binding_id FROM bindings")
            .fetch_one(service.db())
            .await?;
        service
            .flow
            .submit(&owner, &add("item", 1, &binding))
            .await
            .unwrap();
        let claim = service.claim_mock(id).await.unwrap();
        let archive = backup::create(&root.0).await.unwrap();
        let mut receiver = MockReceiver::default();
        if sent {
            service.deliver_mock(&claim, &mut receiver).await.unwrap();
        }
        assert_eq!(receiver.calls(), u64::from(sent));
        if revoke {
            let _ = service.flow.logout(&owner).await.unwrap();
        }
        let _fresh = actor(&mut service, 2).await;
        service.close().await.unwrap();
        let final_copy = backup::create(&root.0).await.unwrap();
        let path = |receipt: &Value| {
            root.0
                .join("backups")
                .join(format!("{}.sqlite3", receipt["id"].as_str().unwrap()))
        };
        for mode in [restore::Mode::Recover, restore::Mode::Clone] {
            let restored = restore::create(
                &path(&archive),
                archive["sha256"].as_str().unwrap(),
                &root.0.join("backups"),
                mode,
                None,
                Some((&path(&final_copy), final_copy["sha256"].as_str().unwrap())),
            )
            .await
            .unwrap();
            let directory = root
                .0
                .join("backups")
                .join(format!("restore-{}", restored["epoch"].as_str().unwrap()));
            assert!(PasswordService::open(&directory).await.is_err());
            // Exercise the store barrier separately, with no network or login.
            let db = SqliteConnection::connect_with(
                &sqlx::sqlite::SqliteConnectOptions::new()
                    .filename(directory.join("yiwocode.sqlite3")),
            )
            .await?;
            let mut local = flow(db);
            local.recover_mock().await.unwrap();
            assert!(local.claim_mock(id).await.is_err());
            let mut late = MockReceiver::default();
            assert!(local.deliver_mock(&claim, &mut late).await.is_err());
            assert_eq!(receiver.calls() + late.calls(), u64::from(sent));
            let decision: (String, bool, bool) = sqlx::query_as(
                "SELECT decision,verified_attempt IS NOT NULL,newer_login FROM restore_decisions",
            )
            .fetch_one(&mut local.store.0)
            .await?;
            assert_eq!(
                decision,
                (
                    if sent {
                        "unknown"
                    } else if revoke {
                        "revoked"
                    } else {
                        "blocked"
                    }
                    .into(),
                    sent,
                    true
                )
            );
            super::restored::exercise(&mut local.store.0).await?;
            local.store.0.close().await?;
        }
    }
    Ok(())
}

#[tokio::test(flavor = "current_thread")]
async fn grok_rejects_nul_before_accepting_or_replacing_work() -> sqlx::Result<()> {
    let root = Root::new("grok-text");
    let mut service = root.open().await;
    service.seed("$argon2id$fixture").await?;
    service.db().execute("INSERT INTO projects(project_id,owner_id,name,parent_identity,root,root_identity,create_key)
        VALUES(printf('%032x',1),'fixture-id','example','parent','root','root','seed');
        INSERT INTO workspaces VALUES(printf('%032x',2),printf('%032x',1),1);
        INSERT INTO coding_opens VALUES(printf('%032x',3),'fixture-id',zeroblob(16),randomblob(32),printf('%032x',2),'grok',1,'grok-4.7','default',1,1000);
        INSERT INTO sessions(session_id,owner_id,workspace_id,title,profile_id,profile_revision,model,created_at,create_key)
        SELECT session_id,owner_id,workspace_id,'First',profile_id,profile_revision,model,1000,create_key FROM coding_opens;
        INSERT INTO bindings(binding_id,session_id,profile_id,profile_revision,model,namespace,native_id)
        SELECT printf('%032x',4),session_id,profile_id,profile_revision,model,'grok-native','fixture' FROM sessions").await?;
    let directory = root.0.with_file_name("allowed");
    fs::create_dir_all(directory.join("root")).unwrap();
    let parent = crate::infrastructure::roots::Parent::open(&directory, &root.0).unwrap();
    sqlx::query("UPDATE projects SET parent_identity=?, root_identity=?")
        .bind(&parent.identity)
        .bind(parent.identify("root").unwrap())
        .execute(service.db())
        .await?;
    service.flow.store.2 = Some(parent);
    let user = actor(&mut service, 1).await;
    let bad = json!([{"type":"text","text":"a\u{0}b"}]);
    let binding = format!("{:032x}", 4);
    let start = request("bad-start", 1, "turn.start", json!({"content":bad}));
    assert!(matches!(
        service.flow.submit(&user, &start).await,
        Err(Error::Invalid)
    ));
    let mut valid = super::dispatch::input("valid");
    // No host process in this store-only fixture.
    valid.checked_binding = Some(binding.clone());
    service.flow.submit(&user, &valid).await.unwrap();
    let invalid = request(
        "bad-add",
        2,
        "queue.add",
        json!({"bindingId":binding,"content":bad}),
    );
    assert!(matches!(
        service.flow.submit(&user, &invalid).await,
        Err(Error::Invalid)
    ));
    let mut later = add("later", 2, &binding);
    later.checked_binding = Some(binding.clone());
    let pending = service.flow.submit(&user, &later).await.unwrap();
    let edit = request(
        "bad-edit",
        3,
        "queue.update",
        json!({"entryId":pending.turn_id,"content":bad}),
    );
    assert!(matches!(
        service.flow.submit(&user, &edit).await,
        Err(Error::Invalid)
    ));
    let counts:(i64,i64,i64,i64)=sqlx::query_as("SELECT revision,(SELECT count(*) FROM commands),
        (SELECT count(*) FROM queue_entries),(SELECT count(*) FROM dispatch_attempts) FROM sessions")
        .fetch_one(service.db()).await?;
    assert_eq!(counts, (3, 2, 1, 0));
    let mut replacement = request(
        "replace",
        3,
        "queue.update",
        json!({"entryId":pending.turn_id,"content":[{"type":"text","text":"replace"}]}),
    );
    replacement.checked_binding = Some(binding);
    service.flow.submit(&user, &replacement).await.unwrap();
    let scopes: Vec<String> = sqlx::query_scalar(
        "SELECT operation FROM commands JOIN grok_tool_scopes USING(command_id)
         WHERE scope='workspace-v1' ORDER BY revision",
    )
    .fetch_all(service.db())
    .await?;
    if cfg!(any(target_os = "linux", windows)) {
        assert_eq!(scopes, ["turn.start", "queue.add", "queue.update"]);
        assert!(
            service
                .db()
                .execute("DELETE FROM grok_tool_scopes")
                .await
                .is_err()
        );
        assert!(
            service
                .db()
                .execute("INSERT OR REPLACE INTO grok_tool_scopes SELECT * FROM grok_tool_scopes")
                .await
                .is_err()
        );
    } else {
        assert!(scopes.is_empty());
    }
    service.close().await.unwrap();
    Ok(())
}
