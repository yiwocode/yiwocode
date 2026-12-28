//! The simulated observation stops at the native process boundary. The grant,
//! registration, immutable settings and final authorization use the real store.
use super::*;
use crate::application::login::{
    onboarding::{Intent, Observation, Request},
    projects::{Error, Operation, Output, ProjectResult},
};
use crate::domain::{
    authorization::WorkspaceId,
    native::{Model, Probe, Profile, Status},
};
use crate::infrastructure::roots::Parent;

async fn observe(
    service: &mut PasswordService,
    actor: &PasswordSession,
    request: Request,
) -> ProjectResult<Observation> {
    let Output::PlanSetup(plan) = service
        .flow
        .project(actor, Operation::Onboard(Box::new(request)))
        .await?
    else {
        panic!("missing plan")
    };
    let directory = plan
        .host
        .inspect(&plan.grant.root, plan.grant.identity.as_deref())
        .unwrap();
    let probe = Some(Probe {
        profile_revision: None,
        status: Status::Ready,
        version: Some("0.179.0".into()),
        models: vec![Model {
            service_revision: None,
            id: "test-model".into(),
            inputs: vec!["text"],
            efforts: vec!["low".into(), "high".into()],
            default_effort: "low".into(),
        }],
    });
    Ok(Observation {
        agy_agents: Some(vec![]),
        grok_host: None,
        workspace_tools: None,
        request: plan.request,
        grant: plan.grant,
        directory,
        probe,
    })
}

#[tokio::test(flavor = "current_thread")]
async fn native_setup_rechecks_grant_and_slot_before_returning() -> sqlx::Result<()> {
    let root = Root::new("native-onboarding");
    let parent = root.0.with_file_name("allowed");
    fs::create_dir_all(parent.join("work")).unwrap();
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
                name: "Work".into(),
                root: "work".into(),
                key: "register".into(),
            },
        )
        .await
        .unwrap()
    else {
        panic!("failed registration")
    };
    let workspace = WorkspaceId::decode(&project.workspace).unwrap();
    let choice = |slot, revision, effort: &str| Profile {
        service_revision: None,
        slot,
        revision,
        name: "Team".into(),
        model: "test-model".into(),
        effort: effort.into(),
    };
    let save = |slot, revision, effort: &str, key: &str| {
        Request::Native(
            project.id,
            Intent::Save(workspace, choice(slot, revision, effort), key.into()),
        )
    };
    let select = |revision, effort: &str| {
        Request::Native(
            project.id,
            Intent::Select(workspace, choice(1, revision, effort)),
        )
    };
    let mut stale = None;
    for (request, count) in [
        (save(1, 0, "low", "first"), 1),
        (save(1, 0, "low", "first"), 1),
        (save(2, 0, "high", "second"), 2),
        (select(1, "low"), 2),
        (save(1, 1, "high", "edit"), 2),
    ] {
        let observation = observe(&mut service, &actor, request).await.unwrap();
        let Output::Setup(catalog) = service
            .flow
            .project(&actor, Operation::Observed(Box::new(observation)))
            .await
            .unwrap()
        else {
            panic!("no verified profile")
        };
        assert_eq!(catalog.profiles.len(), count);
        if stale.is_none() {
            stale = Some(
                observe(&mut service, &actor, select(1, "low"))
                    .await
                    .unwrap(),
            );
        }
    }
    assert!(matches!(
        service
            .flow
            .project(&actor, Operation::Observed(Box::new(stale.unwrap())))
            .await,
        Err(Error::Conflict)
    ));
    for request in [
        select(1, "low"),
        select(2, "low"),
        save(2, 1, "future", "unknown"),
        save(1, 1, "low", "outdated"),
    ] {
        let observation = observe(&mut service, &actor, request).await.unwrap();
        assert!(matches!(
            service
                .flow
                .project(&actor, Operation::Observed(Box::new(observation)))
                .await,
            Err(Error::Conflict)
        ));
    }
    let observation = observe(&mut service, &actor, save(1, 2, "low", "second"))
        .await
        .unwrap();
    assert!(matches!(
        service
            .flow
            .project(&actor, Operation::Observed(Box::new(observation)))
            .await,
        Err(Error::Key)
    ));
    let pending = observe(&mut service, &actor, save(1, 2, "low", "lost"))
        .await
        .unwrap();
    service
        .flow
        .project(
            &actor,
            Operation::Remove {
                id: project.id,
                revision: 1,
                key: "remove".into(),
            },
        )
        .await
        .unwrap();
    assert!(matches!(
        service
            .flow
            .project(&actor, Operation::Observed(Box::new(pending)))
            .await,
        Err(Error::Missing)
    ));
    let counts:(i64,i64,i64)=sqlx::query_as("SELECT (SELECT count(*) FROM native_profile_edits),(SELECT count(*) FROM bindings),(SELECT count(*) FROM sessions)").fetch_one(service.db()).await?;
    assert_eq!(counts, (3, 0, 0));
    Ok(())
}
