use super::*;
use crate::{DeviceCredentials, DeviceOwner};

const WEB: Binding = Binding {
    client: Client::Web,
    device: [2; 16],
};

async fn issue(
    service: &mut PasswordService,
    name: &str,
    binding: Binding,
) -> (DeviceCredentials, PasswordSession) {
    let login = service
        .flow
        .login(name, PEER, binding, |_| async { Ok(true) })
        .await
        .unwrap();
    let pair = service.issue_credentials(&login, binding).await.unwrap();
    let session = service.check_access(&pair.access, binding).await.unwrap();
    (pair, session)
}

async fn rejected(service: &mut PasswordService, pair: &DeviceCredentials, binding: Binding) {
    assert!(matches!(
        service.check_access(&pair.access, binding).await,
        Err(LoginError::Denied)
    ));
    assert!(matches!(
        service.refresh(&pair.refresh, binding).await,
        Err(LoginError::Denied)
    ));
}

#[tokio::test(flavor = "current_thread")]
async fn revocation_survives_reopen_and_is_scoped_to_one_login() -> sqlx::Result<()> {
    let root = Root::new("revoke");
    let mut service = root.open().await;
    service.seed("$argon2id$fixture").await?;
    service
        .db()
        .execute(
            "INSERT INTO users VALUES ('other-id','other','Member','$argon2id$fixture',1);
        INSERT INTO password_policy(user_id) VALUES ('other-id')",
        )
        .await?;
    let (target, active) = issue(&mut service, NAME, CLI).await;
    let (sibling, same) = issue(&mut service, NAME, CLI).await;
    let (other, stranger) = issue(&mut service, "other", WEB).await;
    let own = DeviceOwner::Own;
    let list = service.list_devices(&active, CLI, own, None).await.unwrap();
    assert_eq!(list.len(), 2);
    let selected = list.iter().find(|d| d.current).unwrap();
    assert!(selected.binding == CLI);
    assert_eq!(
        (selected.created_at, selected.expires_at),
        (1000, target.refresh_until)
    );
    let id = selected.id;
    let theirs = service
        .list_devices(&stranger, WEB, own, None)
        .await
        .unwrap();
    assert_eq!(theirs.len(), 1);
    assert!(theirs[0].current && theirs[0].id != id);
    for account in ["fixture-id", "missing"] {
        let owner = DeviceOwner::Account(account);
        assert!(matches!(
            service.list_devices(&stranger, WEB, owner, None).await,
            Err(LoginError::Denied)
        ));
        assert!(matches!(
            service.revoke_device(&stranger, WEB, owner, id).await,
            Err(LoginError::Denied)
        ));
    }
    assert!(matches!(
        service.revoke_device(&stranger, WEB, own, id).await,
        Err(LoginError::Denied)
    ));
    service.check_access(&target.access, CLI).await.unwrap();
    let signal = service.revoke_device(&active, CLI, own, id).await.unwrap();
    assert!(signal.invalidates(&active));
    assert!(!signal.invalidates(&same) && !signal.invalidates(&stranger));
    assert_eq!(
        service.check(&active, CLI, Action::BusinessRead).await,
        Err(LoginError::Denied)
    );
    assert!(matches!(
        service.list_devices(&active, CLI, own, None).await,
        Err(LoginError::Denied)
    ));
    rejected(&mut service, &target, CLI).await;
    service.close().await.unwrap();

    let mut service = root.open().await;
    rejected(&mut service, &target, CLI).await;
    let current = service.check_access(&sibling.access, CLI).await.unwrap();
    let list = service
        .list_devices(&current, CLI, own, None)
        .await
        .unwrap();
    assert_eq!(list.len(), 1);
    assert!(list[0].current && list[0].id != id);
    assert!(matches!(
        service.revoke_device(&current, CLI, own, id).await,
        Err(LoginError::Denied)
    ));
    service.refresh(&sibling.refresh, CLI).await.unwrap();
    service.refresh(&other.refresh, WEB).await.unwrap();
    service.close().await.unwrap();
    Ok(())
}

#[tokio::test(flavor = "current_thread")]
async fn revocation_requires_current_access_and_rechecks_admin_scope() -> sqlx::Result<()> {
    let root = Root::new("revoke-admin");
    let mut service = root.open().await;
    service.seed("$argon2id$fixture").await?;
    service
        .db()
        .execute(
            "INSERT INTO users VALUES ('operator','operator','Admin','$argon2id$fixture',1);
        INSERT INTO password_policy(user_id) VALUES ('operator')",
        )
        .await?;
    let (pair, target) = issue(&mut service, NAME, WEB).await;
    let login = service
        .flow
        .login("operator", PEER, CLI, |_| async { Ok(true) })
        .await
        .unwrap();
    let owner = DeviceOwner::Account("fixture-id");
    assert!(matches!(
        service.list_devices(&login, CLI, owner, None).await,
        Err(LoginError::Denied)
    ));
    let credentials = service.issue_credentials(&login, CLI).await.unwrap();
    let admin = service
        .check_access(&credentials.access, CLI)
        .await
        .unwrap();
    let rows = service
        .list_devices(&admin, CLI, owner, None)
        .await
        .unwrap();
    assert_eq!(rows.len(), 1);
    assert!(!rows[0].current && rows[0].binding == WEB);
    let id = rows[0].id;
    assert!(matches!(
        service.revoke_device(&admin, WEB, owner, id).await,
        Err(LoginError::Denied)
    ));
    assert!(matches!(
        service
            .revoke_device(&admin, CLI, DeviceOwner::Own, id)
            .await,
        Err(LoginError::Denied)
    ));
    let rotated = service.refresh(&credentials.refresh, CLI).await.unwrap();
    assert!(matches!(
        service.revoke_device(&admin, CLI, owner, id).await,
        Err(LoginError::Denied)
    ));
    let admin = service.check_access(&rotated.access, CLI).await.unwrap();
    service
        .db()
        .execute("UPDATE users SET role='Member' WHERE user_id='operator'")
        .await?;
    assert!(matches!(
        service.list_devices(&admin, CLI, owner, None).await,
        Err(LoginError::Denied)
    ));
    assert!(matches!(
        service.revoke_device(&admin, CLI, owner, id).await,
        Err(LoginError::Denied)
    ));
    service
        .db()
        .execute("UPDATE users SET role='Admin',credential_version=2 WHERE user_id='operator'")
        .await?;
    let (_, admin) = issue(&mut service, "operator", CLI).await;
    service.at(admin.expires_at());
    assert!(matches!(
        service.revoke_device(&admin, CLI, owner, id).await,
        Err(LoginError::Denied)
    ));
    let (_, fresh) = issue(&mut service, "operator", CLI).await;
    let signal = service.revoke_device(&fresh, CLI, owner, id).await.unwrap();
    assert!(signal.invalidates(&target));
    rejected(&mut service, &pair, WEB).await;
    type Outcome = (String, String, Option<String>, Option<Vec<u8>>);
    let outcomes: Vec<Outcome> = sqlx::query_as(
        "SELECT user_id,reason,owner_id,login_id FROM device_management_audit ORDER BY rowid",
    )
    .fetch_all(service.db())
    .await?;
    assert_eq!(
        outcomes,
        [
            (
                "operator".into(),
                "listed".into(),
                Some("fixture-id".into()),
                None
            ),
            ("operator".into(), "denied".into(), None, None),
            (
                "operator".into(),
                "revoked".into(),
                Some("fixture-id".into()),
                Some(id.0.to_vec())
            ),
        ]
    );
    service.close().await.unwrap();
    Ok(())
}

#[tokio::test(flavor = "current_thread")]
async fn revocation_audit_failure_rolls_back_without_a_signal() -> sqlx::Result<()> {
    let root = Root::new("revoke-audit");
    let mut service = root.open().await;
    service.seed("$argon2id$fixture").await?;
    let (pair, actor) = issue(&mut service, NAME, CLI).await;
    let own = DeviceOwner::Own;
    let id = service.list_devices(&actor, CLI, own, None).await.unwrap()[0].id;
    service
        .db()
        .execute(
            "CREATE TEMP TRIGGER fail_management BEFORE INSERT ON device_management_audit
        BEGIN SELECT RAISE(ABORT,'private-marker'); END",
        )
        .await?;
    assert!(matches!(
        service.list_devices(&actor, CLI, own, None).await,
        Err(LoginError::Unavailable)
    ));
    let err = service
        .revoke_device(&actor, CLI, own, id)
        .await
        .err()
        .unwrap();
    assert_eq!(err, LoginError::Unavailable);
    assert!(!format!("{err:?} {err}").contains("private-marker"));
    service.close().await.unwrap();
    let mut service = root.open().await;
    service.check_access(&pair.access, CLI).await.unwrap();
    assert!(matches!(
        service.revoke_device(&actor, CLI, own, id).await,
        Err(LoginError::Denied)
    ));
    service.refresh(&pair.refresh, CLI).await.unwrap();
    service.close().await.unwrap();
    Ok(())
}

#[tokio::test(flavor = "current_thread")]
async fn revocation_concurrent_refresh_cannot_escape_the_revoked_login() -> sqlx::Result<()> {
    use crate::application::login::device::DeviceStore;
    use sqlx::Connection;
    let root = Root::new("revoke-race");
    let mut service = root.open().await;
    service.seed("$argon2id$fixture").await?;
    let (a, actor) = issue(&mut service, NAME, CLI).await;
    let (b, original) = issue(&mut service, NAME, WEB).await;
    let own = DeviceOwner::Own;
    let devices = service.list_devices(&actor, CLI, own, None).await.unwrap();
    let id = devices.iter().find(|d| !d.current).unwrap().id;
    let db = SqliteConnection::connect_with(
        &sqlx::sqlite::SqliteConnectOptions::new().filename(root.0.join("yiwocode.sqlite3")),
    )
    .await?;
    let mut rival = Store::new(db, None, None, None);
    let (revocation, rotation) = tokio::join!(
        service.revoke_device(&actor, CLI, own, id),
        rival.rotate(&b.refresh, WEB, &|| Ok(1000))
    );
    rival.0.close().await?;
    assert!(revocation.unwrap().invalidates(&original));
    match rotation {
        Ok(next) => rejected(&mut service, &next, WEB).await,
        Err(Failure::Denied(_)) => rejected(&mut service, &b, WEB).await,
        _ => panic!("unexpected refresh failure"),
    }
    service.refresh(&a.refresh, CLI).await.unwrap();
    service.close().await.unwrap();
    Ok(())
}

#[tokio::test(flavor = "current_thread")]
async fn revocation_pages_are_bounded_and_reauthorize_the_viewer() -> sqlx::Result<()> {
    let root = Root::new("revoke-pages");
    let mut service = root.open().await;
    service.seed("$argon2id$fixture").await?;
    service
        .db()
        .execute("UPDATE users SET role='Viewer'")
        .await?;
    let (_, actor) = issue(&mut service, NAME, CLI).await;
    // Seed additional families in a single transaction to exercise the page boundary.
    service
        .db()
        .execute(
            "WITH RECURSIVE n(i) AS (VALUES(1) UNION ALL SELECT i+1 FROM n WHERE i<64)
        INSERT INTO device_families SELECT randomblob(16),server_id,user_id,credential_version,
        randomblob(16),client,has_factor,admin,created_at,expires_at,NULL FROM device_families,n",
        )
        .await?;
    let own = DeviceOwner::Own;
    let first = service.list_devices(&actor, CLI, own, None).await.unwrap();
    assert_eq!(first.len(), 64);
    assert!(first.windows(2).all(|w| w[0].id.0 < w[1].id.0));
    let after = first[63].id;
    let last = service
        .list_devices(&actor, CLI, own, Some(after))
        .await
        .unwrap();
    assert_eq!(last.len(), 1);
    assert!(last[0].id.0 > after.0);
    service
        .db()
        .execute("UPDATE password_policy SET disabled=1")
        .await?;
    assert!(matches!(
        service.list_devices(&actor, CLI, own, Some(after)).await,
        Err(LoginError::Denied)
    ));
    assert!(matches!(
        service.revoke_device(&actor, CLI, own, after).await,
        Err(LoginError::Denied)
    ));
    service.close().await.unwrap();
    Ok(())
}
