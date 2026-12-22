use super::*;
use crate::authorization::*;

#[tokio::test(flavor = "current_thread")]
async fn authorization_rechecks_role_binding_and_live_device() -> sqlx::Result<()> {
    let root = Root::new("policy");
    let mut service = root.open().await;
    service.seed("$argon2id$fixture").await?;
    let login = service
        .flow
        .login(NAME, PEER, CLI, |_| async { Ok(true) })
        .await
        .unwrap();
    let pair = service.issue_credentials(&login, CLI).await.unwrap();
    let actor = service.check_access(&pair.access, CLI).await.unwrap();
    let id = service
        .list_devices(&actor, CLI, DeviceOwner::Own, None)
        .await
        .unwrap()[0]
        .id;
    let server: String = sqlx::query_scalar("SELECT server_id FROM server_meta WHERE singleton=1")
        .fetch_one(service.db())
        .await?;
    let project = ProjectId::from(1);
    let capabilities = Capabilities {
        view: true,
        git_write: true,
        ..Default::default()
    };
    let grants = Grants {
        server: &server,
        user: "fixture-id",
        login: id,
        binding: CLI,
        device: capabilities,
        service: capabilities,
        project: Some(ProjectGrant {
            id: project,
            execute: false,
            git_write: true,
            session: None,
            profiles: &[],
        }),
    };
    let write = Request::WriteGit(project);
    let read = Request::ReadProject(project);
    let denied = Err(LoginError::Denied);
    assert_eq!(service.authorize(&login, CLI, read, &grants).await, denied);
    assert_eq!(
        service
            .authorize(
                &actor,
                Binding {
                    device: [2; 16],
                    ..CLI
                },
                read,
                &grants
            )
            .await,
        denied
    );
    assert_eq!(service.authorize(&actor, CLI, write, &grants).await, Ok(()));
    for other in [
        Grants {
            user: "other",
            ..grants
        },
        Grants {
            server: "other",
            ..grants
        },
        Grants {
            login: DeviceLoginId([0; 16]),
            ..grants
        },
        Grants {
            binding: Binding {
                client: Client::Web,
                ..CLI
            },
            ..grants
        },
        Grants {
            project: None,
            ..grants
        },
    ] {
        assert_eq!(service.authorize(&actor, CLI, read, &other).await, denied);
    }
    service
        .db()
        .execute("UPDATE users SET role='Viewer'")
        .await?;
    assert_eq!(service.authorize(&actor, CLI, read, &grants).await, denied);
    let viewer = service.check_access(&pair.access, CLI).await.unwrap();
    assert_eq!(service.authorize(&viewer, CLI, read, &grants).await, Ok(()));
    assert_eq!(
        service.authorize(&viewer, CLI, write, &grants).await,
        denied
    );
    let _signal = service
        .revoke_device(&viewer, CLI, DeviceOwner::Own, id)
        .await
        .unwrap();
    assert_eq!(service.authorize(&viewer, CLI, read, &grants).await, denied);
    service.close().await.unwrap();
    Ok(())
}

#[tokio::test(flavor = "current_thread")]
async fn private_and_unknown_sessions_return_the_same_denial_to_admin() -> sqlx::Result<()> {
    let root = Root::new("policy-private");
    let mut service = root.open().await;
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
    let id = service
        .list_devices(&actor, CLI, DeviceOwner::Own, None)
        .await
        .unwrap()[0]
        .id;
    let server: String = sqlx::query_scalar("SELECT server_id FROM server_meta WHERE singleton=1")
        .fetch_one(service.db())
        .await?;
    let project = ProjectId::from(1);
    let capabilities = Capabilities {
        view: true,
        administer: true,
        ..Default::default()
    };
    let relationship = ProjectGrant {
        id: project,
        execute: true,
        git_write: true,
        session: None,
        profiles: &[],
    };
    let mut grants = Grants {
        server: &server,
        user: "fixture-id",
        login: id,
        binding: CLI,
        device: capabilities,
        service: capabilities,
        project: Some(relationship),
    };
    let session = SessionId::from(2);
    let replay = Request::Session(project, session, SessionAction::Replay);
    service
        .authorize(&actor, CLI, Request::Administer, &grants)
        .await
        .unwrap();
    assert_eq!(
        service.authorize(&actor, CLI, replay, &grants).await,
        Err(LoginError::Denied)
    );
    grants.project = Some(ProjectGrant {
        session: Some(SessionGrant {
            id: session,
            profile: ProfileId::from(3),
            scope: SessionScope::View,
        }),
        ..relationship
    });
    service
        .authorize(&actor, CLI, replay, &grants)
        .await
        .unwrap();
    let guessed = Request::Session(project, SessionId::from(4), SessionAction::Replay);
    assert_eq!(
        service.authorize(&actor, CLI, guessed, &grants).await,
        Err(LoginError::Denied)
    );
    grants.project = None;
    assert_eq!(
        service.authorize(&actor, CLI, replay, &grants).await,
        Err(LoginError::Denied)
    );
    service.at(actor.expires_at());
    assert_eq!(
        service
            .authorize(&actor, CLI, Request::Administer, &grants)
            .await,
        Err(LoginError::Denied)
    );
    service.close().await.unwrap();
    Ok(())
}
