use super::*;
use crate::authorization::Capabilities;
use crate::{AccountChange::*, Role};
use sqlx::Connection;

const FIRST: &str = "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";
const SECOND: &str = "bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb";

async fn seed(
    service: &mut PasswordService,
    id: &str,
    name: &str,
    role: &str,
    hash: &str,
) -> sqlx::Result<()> {
    sqlx::query("INSERT INTO users VALUES (?,?,?,?,1)")
        .bind(id)
        .bind(name)
        .bind(role)
        .bind(hash)
        .execute(service.db())
        .await?;
    sqlx::query("INSERT INTO password_policy(user_id) VALUES (?)")
        .bind(id)
        .execute(service.db())
        .await?;
    Ok(())
}

async fn session(service: &mut PasswordService, name: &str) -> PasswordSession {
    let login = service
        .flow
        .login(name, PEER, CLI, |_| async { Ok(true) })
        .await
        .unwrap();
    let pair = service.issue_credentials(&login, CLI).await.unwrap();
    service.check_access(&pair.access, CLI).await.unwrap()
}

fn grants<'a>(server: &'a str, actor: &'a PasswordSession) -> Grants<'a> {
    let cap = Capabilities {
        administer: true,
        ..Default::default()
    };
    Grants {
        server,
        user: &actor.user,
        login: DeviceLoginId(actor.login_id.as_slice().try_into().unwrap()),
        binding: CLI,
        device: cap,
        service: cap,
        project: None,
    }
}

async fn server(service: &mut PasswordService) -> sqlx::Result<String> {
    sqlx::query_scalar("SELECT server_id FROM server_meta WHERE singleton=1")
        .fetch_one(service.db())
        .await
}

#[tokio::test(flavor = "current_thread")]
async fn accounts_concurrent_self_disable_leaves_one_usable_admin() -> sqlx::Result<()> {
    let root = Root::new("accounts-race");
    let mut service = root.open().await;
    let hash = admin::hash(Password::validate(secret()).unwrap()).unwrap();
    seed(&mut service, FIRST, "first", "Admin", &hash.0).await?;
    seed(&mut service, SECOND, "second", "Admin", &hash.0).await?;
    let a = session(&mut service, "first").await;
    let b = session(&mut service, "second").await;
    let server = server(&mut service).await?;
    let left = grants(&server, &a);
    let right = grants(&server, &b);
    let db = SqliteConnection::connect_with(
        &sqlx::sqlite::SqliteConnectOptions::new().filename(root.0.join("yiwocode.sqlite3")),
    )
    .await?;
    let mut rival = LoginFlow {
        boot_restart: None,
        limits: crate::MockLimits::default(),
        samples: Default::default(),
        store: Store::new(db, None, None, None),
        clock: Box::new(|| Ok(1000)),
        issuer: Arc::clone(&service.flow.issuer),
    };
    let (x, y) = tokio::join!(
        service.flow.manage_account(&a, CLI, &left, Disable(FIRST)),
        rival.manage_account(&b, CLI, &right, Disable(SECOND))
    );
    rival.store.0.close().await?;
    let (winner, loser, id) = match (x, y) {
        (Ok(_), Err(Failure::Denied(_))) => (&b, &a, SECOND),
        (Err(Failure::Denied(_)), Ok(_)) => (&a, &b, FIRST),
        _ => panic!("exactly one disablement must commit"),
    };
    assert!(matches!(
        service
            .manage_account(
                winner,
                CLI,
                &grants(&server, winner),
                SetRole(id, Role::Viewer)
            )
            .await,
        Err(LoginError::Denied)
    ));
    assert!(matches!(
        service
            .manage_account(loser, CLI, &grants(&server, loser), Disable(id))
            .await,
        Err(LoginError::Denied)
    ));
    let enabled: i64 = sqlx::query_scalar("SELECT count(*) FROM password_policy WHERE disabled=0")
        .fetch_one(service.db())
        .await?;
    assert_eq!(enabled, 1);
    service.close().await.unwrap();
    Ok(())
}

#[tokio::test(flavor = "current_thread")]
async fn accounts_first_login_role_change_disable_and_audit() -> sqlx::Result<()> {
    use crate::{AuditDecision, AuditResource};
    let _permit = PASSWORD_FIXTURES.acquire().await.unwrap();
    let root = Root::new("accounts-life");
    let mut service = root.open().await;
    seed(&mut service, FIRST, "admin", "Admin", "$argon2id$fixture").await?;
    let actor = session(&mut service, "admin").await;
    let server = server(&mut service).await?;
    let rights = grants(&server, &actor);
    let created = service
        .manage_account(
            &actor,
            CLI,
            &rights,
            Create {
                name: "New-User",
                role: Role::Member,
            },
        )
        .await
        .unwrap();
    let id = created.user_id;
    let issued = created.temporary.unwrap();
    assert_eq!(issued.expires_at, 1000 + 86400);
    let temporary = issued.into_password();
    let name = "new-user";
    assert!(matches!(
        service
            .manage_account(
                &actor,
                CLI,
                &rights,
                Create {
                    name,
                    role: Role::Admin
                }
            )
            .await,
        Err(LoginError::Denied)
    ));
    let login = service
        .login(name, temporary.clone(), PEER, CLI)
        .await
        .unwrap();
    assert_eq!(login.next(), Next::ChangePassword);
    assert!(matches!(
        service.issue_credentials(&login, CLI).await,
        Err(LoginError::Denied)
    ));
    assert!(matches!(
        service.login(name, temporary.clone(), PEER, CLI).await,
        Err(LoginError::Denied)
    ));
    let proof = service
        .reauthenticate(&login, CLI, PEER, Purpose::Password, temporary.clone())
        .await
        .unwrap();
    service
        .change_password(&login, CLI, &proof, secret())
        .await
        .unwrap();
    assert!(matches!(
        service
            .manage_account(&actor, CLI, &rights, Reissue(&id))
            .await,
        Err(LoginError::Denied)
    ));
    let member = service.login(name, secret(), PEER, CLI).await.unwrap();
    let pair = service.issue_credentials(&member, CLI).await.unwrap();
    let access = service.check_access(&pair.access, CLI).await.unwrap();
    assert!(matches!(
        service
            .manage_account(
                &access,
                CLI,
                &grants(&server, &access),
                SetRole(&id, Role::Admin)
            )
            .await,
        Err(LoginError::Denied)
    ));
    let changed = service
        .manage_account(&actor, CLI, &rights, SetRole(&id, Role::Viewer))
        .await
        .unwrap();
    assert!(changed.temporary.is_none());
    assert!(matches!(
        service.check_access(&pair.access, CLI).await,
        Err(LoginError::Denied)
    ));
    assert!(matches!(
        service.refresh(&pair.refresh, CLI).await,
        Err(LoginError::Denied)
    ));
    let viewer = service.login(name, secret(), PEER, CLI).await.unwrap();
    let pair = service.issue_credentials(&viewer, CLI).await.unwrap();
    let access = service.check_access(&pair.access, CLI).await.unwrap();
    for action in [
        Create {
            name: "bad",
            role: Role::Admin,
        },
        SetRole(&id, Role::Admin),
        Reissue(&id),
        Disable(FIRST),
    ] {
        assert!(matches!(
            service
                .manage_account(&access, CLI, &grants(&server, &access), action)
                .await,
            Err(LoginError::Denied)
        ));
    }
    let disabled = service
        .manage_account(&actor, CLI, &rights, Disable(&id))
        .await
        .unwrap();
    assert!(disabled.temporary.is_none());
    assert!(matches!(
        service.check_access(&pair.access, CLI).await,
        Err(LoginError::Denied)
    ));
    assert!(matches!(
        service.refresh(&pair.refresh, CLI).await,
        Err(LoginError::Denied)
    ));
    assert!(matches!(
        service.login(name, secret(), PEER, CLI).await,
        Err(LoginError::Denied)
    ));
    let events = service.audit_records(&actor, CLI, None).await.unwrap();
    for (action, reason) in [
        ("account.create", "member"),
        ("account.role", "viewer"),
        ("account.disable", "disabled"),
    ] {
        assert!(events.iter().any(|e| e.action == action
            && e.reason == reason
            && e.actor_id.as_deref() == Some(FIRST)
            && matches!(&e.resource,AuditResource::Account(Some(target)) if target==&id)
            && e.decision == AuditDecision::Allowed));
    }
    assert!(events.iter().any(|e| e.action == "account.disable"
        && e.actor_id.as_ref() == Some(&id)
        && e.decision == AuditDecision::Denied));
    for statement in [
        "UPDATE account_audit SET recorded_at=1",
        "DELETE FROM account_audit",
        "INSERT OR REPLACE INTO account_audit SELECT * FROM account_audit",
    ] {
        assert!(service.db().execute(statement).await.is_err());
    }
    service.close().await.unwrap();
    let bytes = fs::read(root.0.join("yiwocode.sqlite3")).unwrap();
    assert!(
        !bytes
            .windows(temporary.len())
            .any(|s| s == temporary.as_bytes())
    );
    let mut reopened = root.open().await;
    assert!(matches!(
        reopened.login(name, secret(), PEER, CLI).await,
        Err(LoginError::Denied)
    ));
    reopened.close().await.unwrap();
    Ok(())
}

#[tokio::test(flavor = "current_thread")]
async fn accounts_reissue_replaces_only_temporary_passwords_and_revokes_proofs() -> sqlx::Result<()>
{
    let _permit = PASSWORD_FIXTURES.acquire().await.unwrap();
    let root = Root::new("accounts-reissue");
    let mut service = root.open().await;
    seed(&mut service, FIRST, "admin", "Admin", "$argon2id$fixture").await?;
    let actor = session(&mut service, "admin").await;
    let server = server(&mut service).await?;
    let rights = grants(&server, &actor);
    let created = service
        .manage_account(
            &actor,
            CLI,
            &rights,
            Create {
                name: NAME,
                role: Role::Admin,
            },
        )
        .await
        .unwrap();
    let id = created.user_id;
    let first = created.temporary.unwrap().into_password();
    let login = service.login(NAME, first.clone(), PEER, CLI).await.unwrap();
    let proof = service
        .reauthenticate(&login, CLI, PEER, Purpose::Password, first.clone())
        .await
        .unwrap();
    assert!(matches!(
        service
            .manage_account(&actor, CLI, &rights, Disable(FIRST))
            .await,
        Err(LoginError::Denied)
    ));
    let replaced = service
        .manage_account(&actor, CLI, &rights, Reissue(&id))
        .await
        .unwrap();
    let second = replaced.temporary.unwrap();
    let expiry = second.expires_at;
    let second = second.into_password();
    assert!(first != second);
    assert!(matches!(
        service.change_password(&login, CLI, &proof, secret()).await,
        Err(LoginError::Denied)
    ));
    assert!(matches!(
        service.login(NAME, first, PEER, CLI).await,
        Err(LoginError::Denied)
    ));
    service.at(expiry);
    assert!(matches!(
        service.login(NAME, second, PEER, CLI).await,
        Err(LoginError::Denied)
    ));
    let actor = session(&mut service, "admin").await;
    let rights = grants(&server, &actor);
    let fresh = service
        .manage_account(&actor, CLI, &rights, Reissue(&id))
        .await
        .unwrap();
    let login = service
        .login(NAME, fresh.temporary.unwrap().into_password(), PEER, CLI)
        .await
        .unwrap();
    assert_eq!(login.next(), Next::ChangePassword);
    assert!(matches!(
        service
            .manage_account(&actor, CLI, &rights, SetRole(FIRST, Role::Member))
            .await,
        Err(LoginError::Denied)
    ));
    service.close().await.unwrap();
    Ok(())
}

#[tokio::test(flavor = "current_thread")]
async fn accounts_require_current_authority_and_atomic_audit() -> sqlx::Result<()> {
    let _permit = PASSWORD_FIXTURES.acquire().await.unwrap();
    let root = Root::new("accounts-atomic");
    let mut service = root.public().await;
    let hash = admin::hash(Password::validate(secret()).unwrap()).unwrap();
    seed(&mut service, FIRST, "first", "Admin", &hash.0).await?;
    seed(&mut service, SECOND, "second", "Admin", &hash.0).await?;
    let actor = session(&mut service, "first").await;
    let other = session(&mut service, "second").await;
    let server = server(&mut service).await?;
    let rights = grants(&server, &actor);
    for restricted in [
        Grants {
            device: Capabilities::default(),
            ..rights
        },
        Grants {
            service: Capabilities::default(),
            ..rights
        },
        Grants {
            server: "other",
            ..rights
        },
    ] {
        assert!(matches!(
            service
                .manage_account(&actor, CLI, &restricted, Disable(SECOND))
                .await,
            Err(LoginError::Denied)
        ));
    }
    service.db().execute("UPDATE password_policy SET temporary_until=1200 WHERE user_id=(SELECT user_id FROM users WHERE normalized_name='second')").await?;
    assert!(matches!(
        service
            .manage_account(&actor, CLI, &rights, Disable(FIRST))
            .await,
        Err(LoginError::Denied)
    ));
    service
        .db()
        .execute("UPDATE password_policy SET temporary_until=NULL, enroll_required=1")
        .await?;
    service.db().execute("CREATE TRIGGER fail_account BEFORE INSERT ON account_audit BEGIN SELECT RAISE(ABORT,'no audit'); END").await?;
    for change in [
        Create {
            name: NAME,
            role: Role::Member,
        },
        SetRole(SECOND, Role::Member),
        Disable(SECOND),
    ] {
        assert!(matches!(
            service.manage_account(&actor, CLI, &rights, change).await,
            Err(LoginError::Unavailable)
        ));
    }
    let count: i64 = sqlx::query_scalar("SELECT count(*) FROM users")
        .fetch_one(service.db())
        .await?;
    assert_eq!(count, 2);
    service
        .authorize(&other, CLI, Request::Administer, &grants(&server, &other))
        .await
        .unwrap();
    service.db().execute("DROP TRIGGER fail_account").await?;
    service
        .manage_account(
            &other,
            CLI,
            &grants(&server, &other),
            SetRole(FIRST, Role::Viewer),
        )
        .await
        .unwrap();
    assert!(matches!(
        service
            .manage_account(&actor, CLI, &rights, Disable(SECOND))
            .await,
        Err(LoginError::Denied)
    ));
    service.close().await.unwrap();
    Ok(())
}

#[tokio::test(flavor = "current_thread")]
async fn accounts_current_access_alone_does_not_make_another_admin_usable() -> sqlx::Result<()> {
    let root = Root::new("accounts-factor");
    let mut service = root.open().await;
    let hash = admin::hash(Password::validate(secret()).unwrap()).unwrap();
    seed(&mut service, FIRST, "first", "Admin", &hash.0).await?;
    seed(&mut service, SECOND, "second", "Admin", &hash.0).await?;
    let login = service
        .flow
        .login("first", PEER, CLI, |_| async { Ok(true) })
        .await
        .unwrap();
    let pair = service.issue_credentials(&login, CLI).await.unwrap();
    // Simulate a bound administrator reopening with an unexpired device
    // credential but without the host key needed to sign in again.
    service.db().execute("INSERT INTO mfa_factors SELECT user_id,randomblob(60),0 FROM users WHERE normalized_name='first';
        UPDATE device_families SET has_factor=1").await?;
    let actor = service.check_access(&pair.access, CLI).await.unwrap();
    let server = server(&mut service).await?;
    assert!(matches!(
        service
            .manage_account(&actor, CLI, &grants(&server, &actor), Disable(SECOND))
            .await,
        Err(LoginError::Denied)
    ));
    service.close().await.unwrap();
    Ok(())
}
