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
        matches!(service.flow.project(&actor,Operation::Workspaces(project.id)).await,Ok(Output::Default(id)) if id.id==project.workspace)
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
        matches!(service.flow.project(reader,read()).await,Ok(Output::Default(ws)) if !ws.execute && !ws.git_write)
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
