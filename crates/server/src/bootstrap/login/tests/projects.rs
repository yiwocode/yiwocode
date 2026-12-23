//! A failed final audit write must roll back every registration effect.

use super::*;
use crate::application::login::projects::{Error, Operation, Output};
use crate::infrastructure::roots::Parent;

#[tokio::test(flavor = "current_thread")]
async fn project_audit_failure_rolls_back_registration_and_removal() -> sqlx::Result<()> {
    let root = Root::new("registration");
    let parent = root.0.with_file_name("allowed");
    fs::create_dir_all(parent.join("demo")).unwrap();
    let mut service = root.open().await;
    service.flow.store.2 = Some(Parent::open(&parent, &root.0).unwrap());
    service.seed("$argon2id$fixture").await?;
    service
        .db()
        .execute("UPDATE users SET role='Admin'")
        .await?;
    let login = service
        .flow
        .login(NAME, PEER, CLI, |_| async { Ok(true) })
        .await
        .unwrap();
    let pair = service.issue_credentials(&login, CLI).await.unwrap();
    let actor = service.check_access(&pair.access, CLI).await.unwrap();
    let register = || Operation::Register {
        name: "Demo".into(),
        root: "demo".into(),
        key: "register".into(),
    };
    let fail = "CREATE TEMP TRIGGER fail_project BEFORE INSERT ON project_audit
        BEGIN SELECT RAISE(ABORT, 'audit unavailable'); END";
    service.db().execute(fail).await?;
    assert!(matches!(
        service.flow.project(&actor, register()).await,
        Err(Error::Login(Failure::Storage(_)))
    ));
    let empty: i64 = sqlx::query_scalar(
        "SELECT (SELECT count(*) FROM projects)
        + (SELECT count(*) FROM workspaces) + (SELECT count(*) FROM project_audit)",
    )
    .fetch_one(service.db())
    .await?;
    assert_eq!(empty, 0);
    service.db().execute("DROP TRIGGER fail_project").await?;
    let Output::Registered(project) = service.flow.project(&actor, register()).await.unwrap()
    else {
        panic!("registration should succeed after rollback")
    };
    let remove = || Operation::Remove {
        id: project.id,
        revision: 1,
        key: "remove".into(),
    };
    service.db().execute(fail).await?;
    assert!(matches!(
        service.flow.project(&actor, remove()).await,
        Err(Error::Login(Failure::Storage(_)))
    ));
    let state: (i64, i64, Option<String>) =
        sqlx::query_as("SELECT removed,revision,remove_key FROM projects")
            .fetch_one(service.db())
            .await?;
    assert_eq!(state, (0, 1, None));
    assert!(
        matches!(service.flow.project(&actor,Operation::Workspaces(project.id)).await,Ok(Output::Workspaces {primary:id,..}) if id.id==project.workspace)
    );
    service.db().execute("DROP TRIGGER fail_project").await?;
    assert!(matches!(
        service.flow.project(&actor, remove()).await,
        Ok(Output::Removed)
    ));
    let count: i64 = sqlx::query_scalar("SELECT count(*) FROM project_audit")
        .fetch_one(service.db())
        .await?;
    assert_eq!(count, 2);
    service.close().await.unwrap();
    Ok(())
}

#[tokio::test(flavor = "current_thread")]
async fn membership_rollback_and_viewer_limits() -> sqlx::Result<()> {
    use crate::application::login::projects::{Change, Scope};
    let root = Root::new("membership");
    let parent = root.0.with_file_name("allowed");
    fs::create_dir_all(parent.join("demo")).unwrap();
    let mut service = root.open().await;
    service.flow.store.2 = Some(Parent::open(&parent, &root.0).unwrap());
    service.seed("$argon2id$fixture").await?;
    service
        .db()
        .execute("UPDATE users SET role='Admin'")
        .await?;
    service
        .db()
        .execute("INSERT INTO users VALUES ('viewer','reader','Viewer','$argon2id$fixture',1)")
        .await?;
    service
        .db()
        .execute("INSERT INTO password_policy(user_id) VALUES ('viewer')")
        .await?;
    let mut actors = Vec::new();
    for name in [NAME, "reader"] {
        let login = service
            .flow
            .login(name, PEER, CLI, |_| async { Ok(true) })
            .await
            .unwrap();
        let pair = service.issue_credentials(&login, CLI).await.unwrap();
        actors.push(service.check_access(&pair.access, CLI).await.unwrap());
    }
    let owner = &actors[0];
    let reader = &actors[1];
    let Output::Registered(project) = service
        .flow
        .project(
            owner,
            Operation::Register {
                name: "Demo".into(),
                root: "demo".into(),
                key: "register".into(),
            },
        )
        .await
        .unwrap()
    else {
        panic!("expected project")
    };
    let grant = || {
        Operation::Membership(Change {
            id: project.id,
            target: "viewer".into(),
            scope: Some(Scope::ExecuteAndGitWrite),
            key: "grant".into(),
            revision: 1,
        })
    };
    let revoke = || {
        Operation::Membership(Change {
            id: project.id,
            target: "viewer".into(),
            scope: None,
            key: "revoke".into(),
            revision: 2,
        })
    };
    let fail = "CREATE TEMP TRIGGER fail_membership BEFORE INSERT ON membership_audit
        BEGIN SELECT RAISE(ABORT, 'audit unavailable'); END";
    service.db().execute(fail).await?;
    assert!(matches!(
        service.flow.project(owner, grant()).await,
        Err(Error::Login(Failure::Storage(_)))
    ));
    let read = || Operation::Workspaces(project.id);
    assert!(matches!(
        service.flow.project(reader, read()).await,
        Err(Error::Missing)
    ));
    service.db().execute("DROP TRIGGER fail_membership").await?;
    assert!(matches!(
        service.flow.project(owner, grant()).await,
        Ok(Output::Granted(2))
    ));
    service.db().execute(fail).await?;
    assert!(matches!(
        service.flow.project(owner, revoke()).await,
        Err(Error::Login(Failure::Storage(_)))
    ));
    assert!(
        matches!(service.flow.project(reader,read()).await,Ok(Output::Workspaces {primary:ws,..}) if !ws.execute && !ws.git_write)
    );
    assert!(matches!(
        service
            .flow
            .project(
                reader,
                Operation::GitWriteCheck(project.id, project.workspace)
            )
            .await,
        Err(Error::Forbidden)
    ));
    service.db().execute("DROP TRIGGER fail_membership").await?;
    assert!(matches!(
        service.flow.project(owner, revoke()).await,
        Ok(Output::Revoked)
    ));
    assert!(matches!(
        service.flow.project(reader, read()).await,
        Err(Error::Missing)
    ));
    service.close().await.unwrap();
    Ok(())
}

#[tokio::test(flavor = "current_thread")]
async fn private_session_requires_ready_profile_and_atomic_audit() -> sqlx::Result<()> {
    use crate::application::login::sessions::{
        Create, Operation as Sessions, Output as ResultPage,
    };
    use crate::domain::profiles::Fixture;
    let root = Root::new("private-session");
    let parent = root.0.with_file_name("allowed");
    fs::create_dir_all(parent.join("demo")).unwrap();
    let mut service = root.open().await;
    service.flow.store.2 = Some(Parent::open(&parent, &root.0).unwrap());
    service.seed("$argon2id$fixture").await?;
    service
        .db()
        .execute("UPDATE users SET role='Admin'")
        .await?;
    let login = service
        .flow
        .login(NAME, PEER, CLI, |_| async { Ok(true) })
        .await
        .unwrap();
    let pair = service.issue_credentials(&login, CLI).await.unwrap();
    let actor = service.check_access(&pair.access, CLI).await.unwrap();
    let Output::Registered(project) = service
        .flow
        .project(
            &actor,
            Operation::Register {
                name: "Demo".into(),
                root: "demo".into(),
                key: "register".into(),
            },
        )
        .await
        .unwrap()
    else {
        panic!("expected project")
    };
    let create = || {
        Sessions::Create(Create {
            workspace: crate::domain::authorization::WorkspaceId::decode(&project.workspace)
                .unwrap(),
            title: "Private".into(),
            profile: "rpi-test".into(),
            model: Some("model-a".into()),
            profile_revision: Some(1),
            overrides: None,
            key: "same".into(),
        })
    };
    for state in [Fixture::MissingLogin, Fixture::MissingModel] {
        service.flow.store.3 = Some(state);
        assert!(matches!(
            service.flow.sessions(&actor, create()).await,
            Err(Error::Conflict)
        ));
    }
    service.flow.store.3 = Some(Fixture::Ready);
    service
        .db()
        .execute(
            "CREATE TEMP TRIGGER fail_session BEFORE INSERT ON session_creation_audit
        BEGIN SELECT RAISE(ABORT, 'audit unavailable'); END",
        )
        .await?;
    assert!(matches!(
        service.flow.sessions(&actor, create()).await,
        Err(Error::Login(Failure::Storage(_)))
    ));
    let count: i64 = sqlx::query_scalar("SELECT count(*) FROM sessions")
        .fetch_one(service.db())
        .await?;
    assert_eq!(count, 0);
    service.db().execute("DROP TRIGGER fail_session").await?;
    let ResultPage::Created(session) = service.flow.sessions(&actor, create()).await.unwrap()
    else {
        panic!("expected private session")
    };
    service.flow.store.3 = None;
    assert!(matches!(
        service.flow.sessions(&actor, create()).await,
        Err(Error::Missing)
    ));
    assert!(
        matches!(service.flow.sessions(&actor,Sessions::Detail(session.id)).await,
        Ok(ResultPage::Detail(info)) if info.execution.is_none())
    );
    let count: i64 = sqlx::query_scalar("SELECT count(*) FROM session_creation_audit")
        .fetch_one(service.db())
        .await?;
    assert_eq!(count, 1);
    service.close().await.unwrap();
    Ok(())
}

#[tokio::test(flavor = "current_thread")]
async fn bindings_are_attached_automatically_and_immutable() -> sqlx::Result<()> {
    let root = Root::new("binding-auto");
    let mut service = root.open().await;
    service.seed("$argon2id$fixture").await?;
    seed_session(service.db()).await?;
    let count:i64=sqlx::query_scalar("SELECT count(*) FROM bindings WHERE profile_id='mock' AND profile_revision=1 AND model='deterministic'")
        .fetch_one(service.db()).await?;
    assert_eq!(count, 1);
    assert!(
        service
            .db()
            .execute("UPDATE bindings SET profile_revision=2")
            .await
            .is_err()
    );
    assert!(service.db().execute("DELETE FROM bindings").await.is_err());
    assert!(
        service
            .db()
            .execute("UPDATE sessions SET profile_id='other'")
            .await
            .is_err()
    );
    service.close().await.unwrap();
    Ok(())
}

pub(super) async fn seed_session(db: &mut SqliteConnection) -> sqlx::Result<()> {
    db.execute("INSERT INTO projects(project_id,owner_id,name,parent_identity,root,root_identity,create_key)
        VALUES(printf('%032x',1),'fixture-id','example','parent','root','root','seed')").await?;
    db.execute("INSERT INTO workspaces VALUES(printf('%032x',2),printf('%032x',1),1)")
        .await?;
    db.execute("INSERT INTO sessions(session_id,owner_id,workspace_id,title,profile_id,profile_revision,model,created_at,create_key)
        VALUES(printf('%032x',3),'fixture-id',printf('%032x',2),'First','mock',1,'deterministic',1000,randomblob(32))").await?;
    Ok(())
}

#[tokio::test(flavor = "current_thread")]
async fn competing_profiles_fence_stale_writers() -> sqlx::Result<()> {
    use crate::application::login::writers::WriterStore;
    use crate::{WriterError, authorization::SessionId, domain::profiles::Fixture};
    use sqlx::Connection;
    let root = Root::new("binding-race");
    let mut service = root.open().await;
    service.seed("$argon2id$fixture").await?;
    service
        .db()
        .execute("UPDATE users SET role='Admin'")
        .await?;
    service.flow.store.3 = Some(Fixture::Ready);
    seed_session(service.db()).await?;
    // Inject two aliases for one physical history in this disposable database.
    // Normal session creation always allocates a separate offline identity.
    service
        .db()
        .execute("DROP TRIGGER session_initial_binding")
        .await?;
    service.db().execute("INSERT INTO sessions(session_id,owner_id,workspace_id,title,profile_id,profile_revision,model,created_at,create_key)
        VALUES(printf('%032x',4),'fixture-id',printf('%032x',2),'Second','rpi-test',1,'model-a',1000,randomblob(32))").await?;
    service.db().execute("INSERT INTO bindings(binding_id,session_id,profile_id,profile_revision,model,namespace,native_id)
        SELECT lower(hex(randomblob(16))),printf('%032x',4),'rpi-test',1,'model-a',namespace,native_id FROM bindings").await?;
    let login = service
        .flow
        .login(NAME, PEER, CLI, |_| async { Ok(true) })
        .await
        .unwrap();
    let tokens = service.issue_credentials(&login, CLI).await.unwrap();
    let actor = service.check_access(&tokens.access, CLI).await.unwrap();
    let other = Binding {
        device: [7; 16],
        ..CLI
    };
    let login = service
        .flow
        .login(NAME, PEER, other, |_| async { Ok(true) })
        .await
        .unwrap();
    let tokens = service.issue_credentials(&login, other).await.unwrap();
    let device = service.check_access(&tokens.access, other).await.unwrap();
    let db = SqliteConnection::connect_with(
        &sqlx::sqlite::SqliteConnectOptions::new().filename(root.0.join("yiwocode.sqlite3")),
    )
    .await?;
    let mut rival = Store::new(db, None, None, Some(Fixture::Ready));
    let (first, second) = (SessionId::from(3), SessionId::from(4));
    let (a, b) = tokio::join!(
        service.flow.claim(&actor, first),
        rival.claim(&device, second, &|| Ok(1000))
    );
    rival.0.close().await?;
    let (old, winner, loser, waiting) = match (a, b) {
        (Ok(lease), Err(Error::Conflict)) => (lease, &actor, &device, second),
        (Err(Error::Conflict), Ok(lease)) => (lease, &device, &actor, first),
        _ => panic!("expected only one current writer"),
    };
    assert_eq!(old.generation(), 1);
    assert!(matches!(
        service.advance_writer(loser, &old, 1).await,
        Err(WriterError::Denied)
    ));
    service.advance_writer(winner, &old, 1).await.unwrap();
    assert!(matches!(
        service.advance_writer(winner, &old, 1).await,
        Err(WriterError::Conflict)
    ));
    service.release_writer(&old).await.unwrap();
    let current = service.claim_writer(loser, waiting).await.unwrap();
    assert_eq!(current.generation(), 2);
    assert!(matches!(
        service.advance_writer(winner, &old, 9).await,
        Err(WriterError::Conflict)
    ));
    assert!(matches!(
        service.release_writer(&old).await,
        Err(WriterError::Conflict)
    ));
    service.advance_writer(loser, &current, 2).await.unwrap();
    service
        .db()
        .execute("UPDATE password_policy SET disabled=1")
        .await?;
    assert!(matches!(
        service.advance_writer(loser, &current, 3).await,
        Err(WriterError::Denied)
    ));
    service.release_writer(&current).await.unwrap();
    let state: (i64, i64, bool) =
        sqlx::query_as("SELECT generation,position,holder IS NULL FROM native_leases")
            .fetch_one(service.db())
            .await?;
    assert_eq!(state, (2, 2, true));
    service.close().await.unwrap();
    Ok(())
}

#[tokio::test(flavor = "current_thread")]
async fn command_receipt_survives_lost_http_ack_on_socket_and_enforces_bound_device()
-> sqlx::Result<()> {
    use crate::domain::authorization::SessionId;
    use yiwocode_protocol::command::Route;
    let root = Root::new("receipt");
    let mut service = root.open().await;
    service.seed("$argon2id$fixture").await?;
    seed_session(service.db()).await?;
    let mut actors = Vec::new();
    for binding in [
        CLI,
        Binding {
            device: [4; 16],
            ..CLI
        },
    ] {
        let login = service
            .flow
            .login(NAME, PEER, binding, |_| async { Ok(true) })
            .await
            .unwrap();
        let pair = service.issue_credentials(&login, binding).await.unwrap();
        actors.push(service.check_access(&pair.access, binding).await.unwrap());
    }
    let id = SessionId::from(3);
    let encoded = id.encode();
    let http = Route::Http {
        version: 1,
        session_id: &encoded,
        idempotency_key: Some("original"),
    };
    let ws = Route::WebSocket {
        negotiated_version: 1,
    };
    let input = |route, bound| {
        let bytes = serde_json::to_vec(
            &serde_json::json!({"kind":"command","version":1,"id":"original",
            "type":"turn.start","sessionId":encoded,"expectedRevision":1,
            "payload":{"content":[{"type":"text","text":"synthetic"}]}}),
        )
        .unwrap();
        let mut input = crate::interfaces::commands::decode(route, &bytes).unwrap();
        input.device_bound = bound;
        input
    };
    service
        .db()
        .execute(
            "CREATE TEMP TRIGGER fail_receipt BEFORE INSERT ON commands
        BEGIN SELECT RAISE(ABORT, 'unavailable'); END",
        )
        .await?;
    assert!(matches!(
        service.flow.submit(&actors[0], &input(http, true)).await,
        Err(Error::Login(Failure::Storage(_)))
    ));
    let rev: i64 = sqlx::query_scalar("SELECT revision FROM sessions")
        .fetch_one(service.db())
        .await?;
    assert_eq!(rev, 1);
    service.db().execute("DROP TRIGGER fail_receipt").await?;
    let first = service
        .flow
        .submit(&actors[0], &input(http, true))
        .await
        .unwrap();
    let retry = service
        .flow
        .submit(&actors[0], &input(ws, false))
        .await
        .unwrap();
    assert_eq!(first.turn_id, retry.turn_id);
    assert_eq!(first.revision, retry.revision);
    assert!(matches!(
        service.flow.submit(&actors[1], &input(ws, false)).await,
        Err(Error::Missing)
    ));
    assert!(matches!(
        service.flow.lookup(&actors[1], id, "original").await,
        Err(Error::Missing)
    ));
    let count: i64 = sqlx::query_scalar("SELECT count(*) FROM commands")
        .fetch_one(service.db())
        .await?;
    assert_eq!(count, 1);
    service
        .db()
        .execute("UPDATE password_policy SET disabled=1")
        .await?;
    assert!(matches!(
        service.flow.submit(&actors[0], &input(ws, false)).await,
        Err(Error::Login(Failure::Denied(_)))
    ));
    service.close().await.unwrap();
    Ok(())
}
