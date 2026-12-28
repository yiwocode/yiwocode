//! Compete for one main turn on two SQLite connections. No real provider.

use super::*;
use crate::{
    application::login::{commands::CommandStore, projects::Error},
    authorization::SessionId,
};
use sqlx::Connection;
use yiwocode_protocol::command::Route;

pub(super) async fn actor(service: &mut PasswordService, device: u8) -> PasswordSession {
    let binding = Binding {
        device: [device; 16],
        ..CLI
    };
    let login = service
        .flow
        .login(NAME, PEER, binding, |_| async { Ok(true) })
        .await
        .unwrap();
    let pair = service.issue_credentials(&login, binding).await.unwrap();
    service.check_access(&pair.access, binding).await.unwrap()
}

pub(super) fn input(key: &str) -> crate::application::login::commands::Submission {
    let value = serde_json::json!({"kind":"command","version":1,"id":key,"sessionId":SessionId::from(3).encode(),"expectedRevision":1,
        "type":"turn.start","payload":{"content":[{"type":"text","text":"synthetic"}]}});
    crate::interfaces::commands::decode(
        Route::WebSocket {
            negotiated_version: 1,
        },
        value.to_string().as_bytes(),
    )
    .unwrap()
}

pub(super) async fn seed(service: &mut PasswordService) -> sqlx::Result<()> {
    service.seed("$argon2id$fixture").await?;
    projects::seed_session(service.db()).await?;
    service
        .db()
        .execute(
            "INSERT INTO users VALUES('other','other','Admin','$argon2id$fixture',1);
        UPDATE projects SET owner_id='other';
        INSERT INTO project_members VALUES(printf('%032x',1),'fixture-id','execute')",
        )
        .await?;
    Ok(())
}

#[tokio::test(flavor = "current_thread")]
async fn dispatch_race_and_revoke() -> sqlx::Result<()> {
    let root = Root::new("dispatch-race");
    let mut service = root.open().await;
    seed(&mut service).await?;
    let first = actor(&mut service, 1).await;
    let second = actor(&mut service, 2).await;
    let db = SqliteConnection::connect_with(
        &sqlx::sqlite::SqliteConnectOptions::new().filename(root.0.join("yiwocode.sqlite3")),
    )
    .await?;
    let mut rival = Store::new(db, None, None, None);
    let (one, two) = (input("one"), input("two"));
    let id = SessionId::from(3);
    let (a, b) = tokio::join!(
        service.flow.submit(&first, &one),
        rival.receipt(
            &second,
            id,
            "two",
            Some(&two),
            crate::MockLimits::default(),
            &|| Ok(1000)
        )
    );
    rival.0.close().await?;
    assert!(matches!(
        (a, b),
        (Ok(_), Err(Error::Busy)) | (Err(Error::Busy), Ok(_))
    ));
    let count: i64 = sqlx::query_scalar("SELECT count(*) FROM turns WHERE state='accepted'")
        .fetch_one(service.db())
        .await?;
    assert_eq!(count, 1);
    let claim = service.claim_mock(id).await.unwrap();
    assert!(service.claim_mock(id).await.is_err());
    service.db().execute("DELETE FROM project_members").await?;
    let mut receiver = crate::MockReceiver::default();
    assert!(service.deliver_mock(&claim, &mut receiver).await.is_err());
    assert_eq!(receiver.calls(), 0);
    let result:(String,String,i64,i64)=sqlx::query_as("SELECT o.state,t.state,(SELECT count(*) FROM dispatch_attempts),
        (SELECT count(*) FROM native_leases WHERE holder IS NOT NULL) FROM outbox o JOIN turns t USING(command_id)").fetch_one(service.db()).await?;
    assert_eq!(result, ("cancelled".into(), "interrupted".into(), 0, 0));
    service.close().await.unwrap();
    Ok(())
}

#[tokio::test(flavor = "current_thread")]
async fn dispatch_stale_worker_and_atomic_attempt() -> sqlx::Result<()> {
    let root = Root::new("dispatch-stale");
    let mut service = root.open().await;
    seed(&mut service).await?;
    let login = actor(&mut service, 1).await;
    service.flow.submit(&login, &input("start")).await.unwrap();
    let claim = service.claim_mock(SessionId::from(3)).await.unwrap();
    let mut receiver = crate::MockReceiver::default();
    service.db().execute("CREATE TEMP TRIGGER fault AFTER INSERT ON dispatch_attempts BEGIN SELECT RAISE(ABORT,'fixture'); END").await?;
    assert!(service.deliver_mock(&claim, &mut receiver).await.is_err());
    assert_eq!(receiver.calls(), 0);
    service
        .db()
        .execute("DROP TRIGGER fault; UPDATE native_leases SET generation=generation+1")
        .await?;
    assert!(service.deliver_mock(&claim, &mut receiver).await.is_err());
    assert_eq!(receiver.calls(), 0);
    assert_eq!(
        sqlx::query_scalar::<_, i64>("SELECT count(*) FROM dispatch_attempts")
            .fetch_one(service.db())
            .await?,
        0
    );
    service.close().await.unwrap();
    Ok(())
}

#[tokio::test(flavor = "current_thread")]
async fn dispatch_once_after_access_expiry() -> sqlx::Result<()> {
    let root = Root::new("dispatch-once");
    let mut service = root.open().await;
    seed(&mut service).await?;
    let login = actor(&mut service, 1).await;
    service.flow.submit(&login, &input("start")).await.unwrap();
    service.at(1901);
    let claim = service.claim_mock(SessionId::from(3)).await.unwrap();
    let mut receiver = crate::MockReceiver::default();
    service.deliver_mock(&claim, &mut receiver).await.unwrap();
    assert!(service.deliver_mock(&claim, &mut receiver).await.is_err());
    assert_eq!(receiver.calls(), 1);
    assert_eq!(
        sqlx::query_scalar::<_, i64>("SELECT count(*) FROM dispatch_attempts")
            .fetch_one(service.db())
            .await?,
        1
    );
    let next = actor(&mut service, 2).await;
    let id = SessionId::from(3);
    let receipt = service.flow.lookup(&next, id, "start").await.unwrap();
    let attempt = receipt.attempt.unwrap();
    assert_eq!(attempt.state, "attempting");
    use crate::application::login::{
        replay::Data,
        sessions::{Operation, Output},
    };
    let Output::Recovery(view) = service
        .flow
        .sessions(&next, Operation::Recovery(id, None))
        .await
        .unwrap()
    else {
        panic!("missing recovery")
    };
    assert!(
        matches!(view.data,Data::Snapshot{active:Some(t),..} if t.attempt.as_ref().is_some_and(|a|a.id==attempt.id))
    );
    service.close().await.unwrap();
    Ok(())
}

#[tokio::test(flavor = "current_thread")]
async fn dispatch_revoked_family_before_claim() -> sqlx::Result<()> {
    let root = Root::new("dispatch-logout");
    let mut service = root.open().await;
    seed(&mut service).await?;
    let login = actor(&mut service, 1).await;
    service.flow.submit(&login, &input("start")).await.unwrap();
    let _invalidation = service.flow.logout(&login).await.unwrap();
    assert!(service.claim_mock(SessionId::from(3)).await.is_err());
    let result: (String, i64) =
        sqlx::query_as("SELECT state,(SELECT count(*) FROM dispatch_claims) FROM outbox")
            .fetch_one(service.db())
            .await?;
    assert_eq!(result, ("cancelled".into(), 0));
    service.close().await.unwrap();
    Ok(())
}

#[tokio::test(flavor = "current_thread")]
async fn dispatch_cannot_reuse_a_restored_grant() -> sqlx::Result<()> {
    let root = Root::new("dispatch-regrant");
    let mut service = root.open().await;
    seed(&mut service).await?;
    let login = actor(&mut service, 1).await;
    service.flow.submit(&login, &input("start")).await.unwrap();
    let claim = service.claim_mock(SessionId::from(3)).await.unwrap();
    service
        .db()
        .execute(
            "INSERT INTO membership_audit SELECT printf('%032x',1),2,'other','fixture-id',
        randomblob(16),1000,server_id,randomblob(16),'owner_change',randomblob(16),randomblob(32),
        'project.revoke',NULL,'success' FROM server_meta;
        INSERT INTO membership_audit SELECT printf('%032x',1),3,'other','fixture-id',
        randomblob(16),1000,server_id,randomblob(16),'owner_change',randomblob(16),randomblob(32),
        'project.grant','execute','success' FROM server_meta;",
        )
        .await?;
    let mut receiver = crate::MockReceiver::default();
    assert!(service.deliver_mock(&claim, &mut receiver).await.is_err());
    assert_eq!(receiver.calls(), 0);
    let receipt = service
        .flow
        .lookup(&login, SessionId::from(3), "start")
        .await
        .unwrap();
    assert_eq!(receipt.state, "cancelled");
    assert!(receipt.attempt.is_none());
    service.close().await.unwrap();
    Ok(())
}

#[tokio::test(flavor = "current_thread")]
async fn mock_stream_requires_one_committed_attempt() -> sqlx::Result<()> {
    use crate::StreamEvent::*;
    let root = Root::new("stream");
    let mut service = root.open().await;
    seed(&mut service).await?;
    let login = actor(&mut service, 1).await;
    service.flow.submit(&login, &input("start")).await.unwrap();
    let claim = service.claim_mock(SessionId::from(3)).await.unwrap();
    let mut receiver = crate::MockReceiver::default();
    assert!(receiver.take_stream().is_none());
    service.deliver_mock(&claim, &mut receiver).await.unwrap();
    let stream = receiver.take_stream().unwrap();
    assert!(receiver.take_stream().is_none());
    assert!(service.deliver_mock(&claim, &mut receiver).await.is_err());
    assert!(receiver.take_stream().is_none());
    assert_eq!(
        stream.collect::<Vec<_>>(),
        vec![
            TurnStarted,
            MessageStarted,
            Text("Mock ".into()),
            Text("reply.".into()),
            MessageCompleted,
            ToolStarted("fixture".into()),
            ChildSpawned,
            ToolOutput("ok".into()),
            ChildCompleted,
            ToolCompleted(0),
            TurnCompleted
        ]
    );
    assert_eq!(receiver.calls(), 1);
    service.close().await.unwrap();
    Ok(())
}

#[tokio::test(flavor = "current_thread")]
async fn dispatch_playback_storage_failure_blocks_replay() -> sqlx::Result<()> {
    let root = Root::new("playback-rollback");
    let mut service = root.open().await;
    seed(&mut service).await?;
    let login = actor(&mut service, 1).await;
    service.flow.submit(&login, &input("start")).await.unwrap();
    let mut active = crate::application::login::playback::Pool::default();
    let open: crate::application::login::playback::Open =
        |receiver| Some(Box::new(receiver.take_stream()?));
    for _ in 0..3 {
        assert!(service.flow.tick(&mut active, open).await.unwrap());
    }
    service.db().execute("CREATE TEMP TRIGGER reject_output BEFORE INSERT ON events WHEN NEW.kind='message.delta' BEGIN SELECT RAISE(ABORT,'fixture'); END").await?;
    assert!(service.flow.tick(&mut active, open).await.is_err());
    assert_eq!(active.running(), 0);
    assert!(!service.flow.tick(&mut active, open).await.unwrap());
    let partial: (String, i64) =
        sqlx::query_as("SELECT body,complete FROM items WHERE role='assistant'")
            .fetch_one(service.db())
            .await?;
    assert_eq!(partial, (String::new(), 0));
    service.close().await.unwrap();
    let mut service = root.open().await;
    let login = actor(&mut service, 2).await;
    let receipt = service
        .flow
        .lookup(&login, SessionId::from(3), "start")
        .await
        .unwrap();
    assert_eq!(receipt.state, "unknown");
    assert!(!service.flow.tick(&mut active, open).await.unwrap());
    service.close().await.unwrap();
    Ok(())
}

#[tokio::test(flavor = "current_thread")]
async fn dispatch_playback_queued_interrupt_consumes_no_attempt() -> sqlx::Result<()> {
    let root = Root::new("playback-queued");
    let mut service = root.open().await;
    seed(&mut service).await?;
    let login = actor(&mut service, 1).await;
    let start = service.flow.submit(&login, &input("start")).await.unwrap();
    let value = serde_json::json!({"kind":"command","version":1,"id":"stop","sessionId":SessionId::from(3).encode(),"expectedRevision":start.revision,
        "type":"turn.interrupt","payload":{"turnId":start.turn_id}});
    let cancel = crate::interfaces::commands::decode(
        Route::WebSocket {
            negotiated_version: 1,
        },
        value.to_string().as_bytes(),
    )
    .unwrap();
    for _ in 0..2 {
        assert_eq!(
            service.flow.submit(&login, &cancel).await.unwrap().state,
            "interrupted"
        );
    }
    assert!(service.claim_mock(SessionId::from(3)).await.is_err());
    let facts:(i64,i64,String)=sqlx::query_as("SELECT (SELECT count(*) FROM dispatch_attempts),(SELECT count(*) FROM commands),state FROM outbox").fetch_one(service.db()).await?;
    assert_eq!(facts, (0, 2, "cancelled".into()));
    service.close().await.unwrap();
    Ok(())
}

#[tokio::test(flavor = "current_thread")]
async fn native_queued_stop_replays_the_unattempted_start_identity() -> sqlx::Result<()> {
    use crate::application::login::{
        replay::{Activity, Data, EPOCH, Page},
        sessions::{Operation, Output},
    };
    let root = Root::new("native-stop");
    let mut service = root.open().await;
    seed(&mut service).await?;
    seed_coding(&mut service).await?;
    let id = SessionId::from(4);
    let first = actor(&mut service, 1).await;
    let second = actor(&mut service, 2).await;
    let command = coding_command;
    let submit = command(
        "start",
        1,
        "turn.start",
        serde_json::json!({"content":[{"type":"text","text":"example"}]}),
    );
    let start = service.flow.submit(&first, &submit).await.unwrap();
    let stop = command(
        "stop",
        start.revision,
        "turn.interrupt",
        serde_json::json!({"turnId":start.turn_id}),
    );
    service.flow.submit(&second, &stop).await.unwrap();
    let history = Operation::Recovery(
        id,
        Some(Page {
            after: 0,
            limit: 10,
            epoch: EPOCH.into(),
        }),
    );
    let Output::Recovery(view) = service.flow.sessions(&first, history).await.unwrap() else {
        panic!("expected recovery")
    };
    let Data::Events { items, .. } = view.data else {
        panic!("expected replay")
    };
    let end = items.last().unwrap().body.as_ref().unwrap();
    assert_eq!(end.kind, "turn.interrupted");
    assert_eq!(end.turn, start.turn_id);
    assert_eq!(end.request, "stop");
    assert!(
        matches!(&end.activity,Some(Activity::NotDispatched { start_request }) if start_request=="start")
    );
    service.close().await.unwrap();
    Ok(())
}

pub(super) async fn seed_coding(service: &mut PasswordService) -> sqlx::Result<()> {
    service.db().execute(
        "INSERT INTO coding_opens VALUES(printf('%032x',4),'fixture-id',zeroblob(16),randomblob(32),printf('%032x',2),'codex',1,'example','low',1,0);
         INSERT INTO sessions(session_id,owner_id,workspace_id,title,profile_id,profile_revision,model,created_at,create_key)
           VALUES(printf('%032x',4),'fixture-id',printf('%032x',2),'First','codex',1,'example',0,randomblob(32));
         INSERT INTO bindings(binding_id,session_id,profile_id,profile_revision,model,namespace,native_id)
           VALUES(printf('%032x',5),printf('%032x',4),'codex',1,'example','codex-native','original')"
    ).await?;
    Ok(())
}

fn coding_command(
    key: &str,
    revision: i64,
    kind: &str,
    payload: serde_json::Value,
) -> crate::application::login::commands::Submission {
    let id = SessionId::from(4);
    let value = serde_json::json!({"kind":"command","version":1,"id":key,"sessionId":id.encode(),
            "expectedRevision":revision,"type":kind,"payload":payload});
    let mut command = crate::interfaces::commands::decode(
        Route::WebSocket {
            negotiated_version: 1,
        },
        value.to_string().as_bytes(),
    )
    .unwrap();
    // This fixture exercises the store after an isolated host check.
    command.checked_binding = Some(format!("{:032x}", 5));
    command
}

async fn queue_service(root: &Root) -> sqlx::Result<PasswordService> {
    let mut service = root.open().await;
    seed(&mut service).await?;
    seed_coding(&mut service).await?;
    let directory = root.0.with_file_name("allowed");
    fs::create_dir_all(directory.join("root")).unwrap();
    let parent = crate::infrastructure::roots::Parent::open(&directory, &root.0).unwrap();
    sqlx::query("UPDATE projects SET parent_identity=?, root_identity=?")
        .bind(&parent.identity)
        .bind(parent.identify("root").unwrap())
        .execute(service.db())
        .await?;
    service.flow.store.2 = Some(parent);
    Ok(service)
}

#[tokio::test(flavor = "current_thread")]
async fn codex_queue_waits_for_a_definite_session_model() -> sqlx::Result<()> {
    use crate::application::login::{
        replay::Data,
        sessions::{Operation, Output},
    };
    use serde_json::json;
    let root = Root::new("codex-selection-queue");
    let mut service = queue_service(&root).await?;
    let first = actor(&mut service, 1).await;
    let second = actor(&mut service, 2).await;
    let id = SessionId::from(4);
    let add = |key, rev, text: &str| {
        coding_command(
            key,
            rev,
            "queue.add",
            json!({"bindingId":format!("{:032x}",5),"content":[{"type":"text","text":text}]}),
        )
    };
    let update = coding_command(
        "model",
        1,
        "turn.start",
        json!({"content":[{"type":"native_command","name":"codex","argument":"session-model local-next high"}]}),
    );
    let start = service.flow.submit(&first, &update).await.unwrap();
    assert!(matches!(
        service
            .flow
            .submit(&second, &add("pending", start.revision, "later"))
            .await,
        Err(Error::Conflict)
    ));
    let Output::Recovery(view) = service
        .flow
        .sessions(&first, Operation::Recovery(id, None))
        .await
        .unwrap()
    else {
        panic!("expected recovery")
    };
    let Data::Snapshot { queue, active, .. } = view.data else {
        panic!("expected snapshot")
    };
    assert!(queue.is_empty());
    assert!(!active.unwrap().queue_allowed);
    service.close().await.unwrap();
    Ok(())
}

#[tokio::test(flavor = "current_thread")]
async fn native_queue_requires_an_active_turn_and_original_authority() -> sqlx::Result<()> {
    use crate::application::login::{
        replay::Data,
        sessions::{Operation, Output},
    };
    use serde_json::json;
    let root = Root::new("native-queue");
    let mut service = queue_service(&root).await?;
    let first = actor(&mut service, 1).await;
    let second = actor(&mut service, 2).await;
    let id = SessionId::from(4);
    let add = |key, rev, text: &str| {
        coding_command(
            key,
            rev,
            "queue.add",
            json!({"bindingId":format!("{:032x}",5),"content":[{"type":"text","text":text}]}),
        )
    };
    let submit = coding_command(
        "start",
        1,
        "turn.start",
        json!({"content":[{"type":"text","text":"example"}]}),
    );
    assert!(matches!(
        service.flow.submit(&first, &add("idle", 1, "later")).await,
        Err(Error::Conflict)
    ));
    let start = service.flow.submit(&first, &submit).await.unwrap();
    for text in [
        "   ",
        " /compact ",
        "/unknown",
        "/subagent task",
        &"字".repeat(1366),
    ] {
        assert!(matches!(
            service.flow.submit(&first, &add("invalid", 2, text)).await,
            Err(Error::Invalid)
        ));
    }
    let mut unchecked = add("next", 2, "later");
    unchecked.checked_binding = None;
    assert!(matches!(
        service.flow.submit(&first, &unchecked).await,
        Err(Error::Expired)
    ));
    let next = add("next", 2, "later");
    let entry = service.flow.submit(&first, &next).await.unwrap();
    assert!(service.flow.submit(&first, &next).await.unwrap().turn_id == entry.turn_id);
    assert!(matches!(
        service
            .flow
            .submit(&second, &add("stale", 2, "racing"))
            .await,
        Err(Error::Conflict)
    ));
    let Output::Recovery(view) = service
        .flow
        .sessions(&second, Operation::Recovery(id, None))
        .await
        .unwrap()
    else {
        panic!("expected snapshot")
    };
    let Data::Snapshot { queue, active, .. } = view.data else {
        panic!("expected snapshot")
    };
    assert!(active.unwrap().queue_allowed);
    assert_eq!(queue.len(), 1);
    assert_eq!(queue[0].origin.turn_model.as_deref(), Some("example"));
    assert!(queue[0].text.as_deref().map(String::as_str) == Some("later"));
    let stop = coding_command("stop", 3, "turn.interrupt", json!({"turnId":start.turn_id}));
    service.flow.submit(&second, &stop).await.unwrap();
    assert!(matches!(
        service
            .flow
            .submit(&first, &add("late", 4, "too late"))
            .await,
        Err(Error::Conflict)
    ));
    let ready: i64 =
        sqlx::query_scalar("SELECT count(*) FROM ready_dispatch WHERE namespace='codex-native'")
            .fetch_one(service.db())
            .await?;
    assert_eq!(ready, 1);
    let edit = |key, rev| {
        coding_command(
            key,
            rev,
            "queue.update",
            json!({"entryId":entry.turn_id,"content":[{"type":"text","text":"replace"}]}),
        )
    };
    let directory = root.0.with_file_name("allowed");
    fs::rename(directory.join("root"), directory.join("original")).unwrap();
    fs::create_dir(directory.join("root")).unwrap();
    assert!(matches!(
        service.flow.submit(&second, &edit("moved", 4)).await,
        Err(Error::Forbidden)
    ));
    fs::remove_dir(directory.join("root")).unwrap();
    fs::rename(directory.join("original"), directory.join("root")).unwrap();
    let replacement = service
        .flow
        .submit(&second, &edit("edit", 4))
        .await
        .unwrap();
    assert_eq!(entry.turn_id, replacement.turn_id);
    sqlx::query("UPDATE device_families SET revoked_at=created_at WHERE login_id=?")
        .bind(&second.login_id)
        .execute(service.db())
        .await?;
    assert!(matches!(
        service.flow.submit(&first, &edit("revoked", 5)).await,
        Err(Error::Forbidden)
    ));
    let cancel = coding_command(
        "cancel",
        5,
        "queue.cancel",
        json!({"entryId":entry.turn_id}),
    );
    service.flow.submit(&first, &cancel).await.unwrap();
    let count: i64 = sqlx::query_scalar(
        "SELECT (SELECT count(*) FROM ready_dispatch)+(SELECT count(*) FROM dispatch_attempts)",
    )
    .fetch_one(service.db())
    .await?;
    assert_eq!(count, 0);
    service.close().await.unwrap();
    Ok(())
}
