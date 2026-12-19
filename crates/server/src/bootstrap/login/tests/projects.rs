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
        matches!(service.flow.project(&actor,Operation::Workspaces(project.id)).await,Ok(Output::Default(id)) if id==project.workspace)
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
