//! Exercise the offline command's use case under the fixture's instance lock.

use super::mfa::{code, import};
use super::*;
use crate::application::recovery::{RecoveryStore, recover};
use crate::application::{AdminError, AdminStore};
use crate::{AuditDecision, AuditResource, DeviceCredentials};
use totp_rs::Totp;

const WEB: Binding = Binding {
    client: Client::Web,
    device: [2; 16],
};

fn new_password() -> Zeroizing<String> {
    Zeroizing::new("replacement-secret-fixture".to_owned())
}

async fn initialize(service: &mut PasswordService, root: &Root) -> String {
    let verifier = admin::hash(Password::confirmed(secret(), secret()).unwrap()).unwrap();
    let mut store = admin::LocalStore {
        db: service.db(),
        root: &root.0,
    };
    store.create_once(verifier).await.unwrap();
    store.recovery_target().await.unwrap().id
}

async fn reset(service: &mut PasswordService, root: &Root) -> Result<(), AdminError> {
    let mut store = admin::LocalStore {
        db: service.db(),
        root: &root.0,
    };
    recover(
        &mut store,
        async || Ok(Password::confirmed(new_password(), new_password())?),
        replacement,
    )
    .await
}

async fn enroll(
    service: &mut PasswordService,
    password: Zeroizing<String>,
    now: u64,
    expected: Next,
) -> (Totp, Vec<Zeroizing<String>>) {
    let login = service
        .login("admin", password.clone(), PEER, CLI)
        .await
        .unwrap();
    assert_eq!(login.next(), expected);
    if expected == Next::EnrollMfa {
        for action in [Action::Refresh, Action::BusinessRead, Action::SocketTicket] {
            assert_eq!(
                service.check(&login, CLI, action).await,
                Err(LoginError::Denied)
            );
        }
        assert!(matches!(
            service.issue_credentials(&login, CLI).await,
            Err(LoginError::Denied)
        ));
    }
    let proof = service
        .reauthenticate(&login, CLI, PEER, Purpose::MfaEnroll, password)
        .await
        .unwrap();
    let mut setup = service.enroll(&login, CLI, &proof).await.unwrap();
    let totp = import(&mut setup);
    let codes = service
        .verify_enrollment(&login, CLI, PEER, &setup, code(&totp, now))
        .await
        .unwrap();
    (totp, codes.into_codes())
}

async fn issue(
    service: &mut PasswordService,
    binding: Binding,
    factor: FactorCode,
) -> DeviceCredentials {
    let login = service
        .login("admin", secret(), PEER, binding)
        .await
        .unwrap();
    let full = service
        .verify_login(&login, binding, PEER, factor)
        .await
        .unwrap();
    service.issue_credentials(&full, binding).await.unwrap()
}

async fn revoked(service: &mut PasswordService, pair: &DeviceCredentials, binding: Binding) {
    assert!(matches!(
        service.check_access(&pair.access, binding).await,
        Err(LoginError::Denied)
    ));
    assert!(matches!(
        service.refresh(&pair.refresh, binding).await,
        Err(LoginError::Denied)
    ));
}

async fn state(
    service: &mut PasswordService,
) -> sqlx::Result<(i64, i64, i64, i64, i64, i64, i64, i64)> {
    sqlx::query_as(
        "SELECT credential_version,enroll_required,
            (SELECT count(*) FROM mfa_factors),(SELECT count(*) FROM mfa_recovery),
            (SELECT count(*) FROM mfa_challenges),(SELECT count(*) FROM recent_auth),
            (SELECT count(*) FROM device_families WHERE revoked_at IS NOT NULL),
            (SELECT count(*) FROM recovery_audit)
         FROM users JOIN password_policy USING(user_id) WHERE normalized_name='admin'",
    )
    .fetch_one(service.db())
    .await
}

#[tokio::test(flavor = "current_thread")]
async fn recovery_invalidates_devices_and_requires_fresh_enrollment_after_restart()
-> sqlx::Result<()> {
    let _permit = PASSWORD_FIXTURES.acquire().await.unwrap();
    let root = Root::new("recover-public");
    let mut service = root.public().await;
    let id = initialize(&mut service, &root).await;
    let (old, mut codes) = enroll(&mut service, secret(), 1000, Next::Authenticated).await;
    service.at(1030);
    let a = issue(&mut service, CLI, FactorCode::Totp(code(&old, 1030))).await;
    let b = issue(
        &mut service,
        WEB,
        FactorCode::Recovery(codes.pop().unwrap()),
    )
    .await;
    let cached = service.check_access(&a.access, CLI).await.unwrap();
    let proof = service
        .reauthenticate_with_factor(
            &cached,
            CLI,
            PEER,
            Purpose::MfaEnroll,
            secret(),
            FactorCode::Recovery(codes.pop().unwrap()),
        )
        .await
        .unwrap();
    let pending = service.login("admin", secret(), PEER, CLI).await.unwrap();
    assert_eq!(pending.next(), Next::VerifyMfa);
    let before = state(&mut service).await?;
    assert_eq!(before, (2, 0, 1, 6, 1, 1, 0, 0));
    service
        .db()
        .execute(
            "CREATE TEMP TRIGGER fail_recovery BEFORE INSERT ON recovery_audit
        BEGIN SELECT RAISE(ABORT,'private-marker'); END",
        )
        .await?;
    let err = reset(&mut service, &root).await.unwrap_err();
    assert!(matches!(err, AdminError::Storage(_)));
    assert!(!format!("{err:?} {err}").contains("private-marker"));
    assert_eq!(state(&mut service).await?, before);
    service.check_access(&a.access, CLI).await.unwrap();
    service.db().execute("DROP TRIGGER fail_recovery").await?;
    reset(&mut service, &root).await.unwrap();
    assert_eq!(state(&mut service).await?, (3, 1, 0, 0, 0, 0, 2, 1));
    assert!(matches!(
        service.enroll(&cached, CLI, &proof).await,
        Err(LoginError::Denied)
    ));
    assert!(matches!(
        service
            .verify_login(
                &pending,
                CLI,
                PEER,
                FactorCode::Recovery(codes.pop().unwrap())
            )
            .await,
        Err(LoginError::Denied)
    ));
    revoked(&mut service, &a, CLI).await;
    revoked(&mut service, &b, WEB).await;
    service.close().await.unwrap();

    let mut local = root.open().await;
    local.at(1060);
    assert!(matches!(
        local.login("admin", secret(), PEER, CLI).await,
        Err(LoginError::Denied)
    ));
    assert_eq!(
        local
            .login("admin", new_password(), PEER, CLI)
            .await
            .unwrap()
            .next(),
        Next::EnrollMfa
    );
    local.close().await.unwrap();
    let mut service = root.public().await;
    service.at(1060);
    revoked(&mut service, &a, CLI).await;
    revoked(&mut service, &b, WEB).await;
    let (fresh, _) = enroll(&mut service, new_password(), 1060, Next::EnrollMfa).await;
    service.at(1090);
    let challenge = service
        .login("admin", new_password(), PEER, CLI)
        .await
        .unwrap();
    assert_eq!(challenge.next(), Next::VerifyMfa);
    assert!(matches!(
        service
            .verify_login(
                &challenge,
                CLI,
                PEER,
                FactorCode::Recovery(codes.pop().unwrap())
            )
            .await,
        Err(LoginError::Denied)
    ));
    let login = service
        .verify_login(&challenge, CLI, PEER, FactorCode::Totp(code(&fresh, 1090)))
        .await
        .unwrap();
    let next = service.issue_credentials(&login, CLI).await.unwrap();
    let current = service.check_access(&next.access, CLI).await.unwrap();
    let audit = service.audit_records(&current, CLI, None).await.unwrap();
    let event = audit.iter().find(|e| e.action == "admin.recover").unwrap();
    assert!(event.actor_id.is_none() && event.binding.is_none());
    assert!(event.resource == AuditResource::Account(Some(id)));
    assert!(event.decision == AuditDecision::Allowed && event.reason == "recovered");
    service.close().await.unwrap();
    Ok(())
}

#[tokio::test(flavor = "current_thread")]
async fn recovery_rechecks_the_original_identity_and_snapshot_before_writing() -> sqlx::Result<()> {
    let root = Root::new("recover-stale");
    let mut service = root.open().await;
    let mut store = admin::LocalStore {
        db: service.db(),
        root: &root.0,
    };
    assert!(matches!(
        store.recovery_target().await,
        Err(AdminError::RecoveryDenied)
    ));
    initialize(&mut service, &root).await;
    let mut store = admin::LocalStore {
        db: service.db(),
        root: &root.0,
    };
    let expected = store.recovery_target().await.unwrap();
    store
        .db
        .execute("UPDATE users SET credential_version=2")
        .await?;
    let verifier = admin::hash(Password::validate(new_password()).unwrap()).unwrap();
    assert!(matches!(
        store.finish_recovery(&expected, Some(verifier)).await,
        Err(AdminError::RecoveryDenied)
    ));
    let after = store.recovery_target().await.unwrap();
    assert!(after.version == 2 && after.verifier == expected.verifier);
    store
        .db
        .execute(
            "UPDATE users SET normalized_name='renamed',role='Member';
        INSERT INTO users VALUES ('other','admin','Admin','$argon2id$fixture',1);
        INSERT INTO password_policy(user_id) VALUES ('other')",
        )
        .await?;
    assert!(matches!(
        store.recovery_target().await,
        Err(AdminError::RecoveryDenied)
    ));
    let results: Vec<String> = sqlx::query_scalar("SELECT outcome FROM recovery_audit")
        .fetch_all(store.db)
        .await?;
    assert!(results == ["denied", "denied", "denied"]);
    service.close().await.unwrap();
    Ok(())
}

#[tokio::test(flavor = "current_thread")]
async fn recovery_keeps_enrollment_policy_and_other_accounts_intact() -> sqlx::Result<()> {
    let root = Root::new("recover-scope");
    let mut service = root.open().await;
    initialize(&mut service, &root).await;
    service
        .db()
        .execute(
            "UPDATE password_policy SET temporary_until=1200,consumed_at=1000,enroll_required=1",
        )
        .await?;
    service.seed("$argon2id$fixture").await?;
    let sibling = service
        .flow
        .login(NAME, PEER, WEB, |_| async { Ok(true) })
        .await
        .unwrap();
    let pair = service.issue_credentials(&sibling, WEB).await.unwrap();
    let mut store = admin::LocalStore {
        db: service.db(),
        root: &root.0,
    };
    let admin = store.recovery_target().await.unwrap();
    let next = admin::hash(Password::validate(new_password()).unwrap()).unwrap();
    store.finish_recovery(&admin, Some(next)).await.unwrap();
    let recovered = store.recovery_target().await.unwrap();
    assert!(recovered.policy.temporary_until.is_none() && recovered.policy.consumed_at.is_none());
    assert!(recovered.policy.enroll_required);
    assert_eq!(recovered.version, admin.version + 1);
    for sql in [
        "UPDATE recovery_audit SET user_id='fixture-id'",
        "DELETE FROM recovery_audit",
        "INSERT OR REPLACE INTO recovery_audit SELECT * FROM recovery_audit",
    ] {
        assert!(store.db.execute(sql).await.is_err());
    }
    service.check_access(&pair.access, WEB).await.unwrap();
    service.refresh(&pair.refresh, WEB).await.unwrap();
    service.close().await.unwrap();
    Ok(())
}
