use super::*;
use crate::Purpose;
use crate::application::Verifier;
use crate::application::login::step_up::StepUpStore;
use sqlx::Connection;

fn new_password() -> Zeroizing<String> {
    Zeroizing::new("different-private-marker".into())
}

#[tokio::test(flavor = "current_thread")]
async fn step_up_changes_a_consumed_temporary_password_and_preserves_enrollment() -> sqlx::Result<()>
{
    let _permit = PASSWORD_FIXTURES.acquire().await.unwrap();
    let root = Root::new("temporary");
    let mut service = root.open().await;
    let verifier = admin::hash(Password::confirmed(secret(), secret()).unwrap()).unwrap();
    service.seed(&verifier.0).await?;
    service
        .db()
        .execute("UPDATE password_policy SET temporary_until=1100,enroll_required=1")
        .await?;
    let session = service.login(NAME, secret(), PEER, CLI).await.unwrap();
    assert_eq!(session.next(), Next::ChangePassword);
    for (purpose, password) in [
        (Purpose::MfaEnroll, secret()),
        (Purpose::Password, new_password()),
    ] {
        assert!(matches!(
            service
                .reauthenticate(&session, CLI, PEER, purpose, password)
                .await,
            Err(LoginError::Denied)
        ));
    }
    let proof = service
        .reauthenticate(&session, CLI, PEER, Purpose::Password, secret())
        .await
        .unwrap();
    assert_eq!(proof.expires_at(), 1100);
    for candidate in [secret(), Zeroizing::new("short".into())] {
        assert_eq!(
            service
                .change_password(&session, CLI, &proof, candidate)
                .await,
            Err(LoginError::Denied)
        );
    }
    service
        .change_password(&session, CLI, &proof, new_password())
        .await
        .unwrap();
    assert_eq!(
        service.check(&session, CLI, Action::ChangePassword).await,
        Err(LoginError::Denied)
    );
    assert_eq!(
        service
            .change_password(&session, CLI, &proof, secret())
            .await,
        Err(LoginError::Denied)
    );
    service.close().await.unwrap();
    let mut service = root.open().await;
    assert!(matches!(
        service.login(NAME, secret(), PEER, CLI).await,
        Err(LoginError::Denied)
    ));
    let fresh = service
        .login(NAME, new_password(), PEER, CLI)
        .await
        .unwrap();
    assert_eq!(fresh.next(), Next::EnrollMfa);
    assert!(matches!(
        service
            .reauthenticate(&fresh, CLI, PEER, Purpose::Password, new_password())
            .await,
        Err(LoginError::Denied)
    ));
    service.close().await.unwrap();
    let bytes = fs::read(root.0.join("yiwocode.sqlite3")).unwrap();
    assert!(
        !bytes
            .windows(b"private-marker".len())
            .any(|s| s == b"private-marker")
    );
    Ok(())
}

const OTHER: Binding = Binding {
    device: [2; 16],
    ..CLI
};

// Use controlled hash results for the interleavings below. The first test runs
// the actual password workers on both sides of a service restart.
async fn login_fixture(
    flow: &mut LoginFlow<Store>,
    name: &str,
    binding: Binding,
) -> PasswordSession {
    flow.login(name, PEER, binding, |_| async { Ok(true) })
        .await
        .unwrap()
}

async fn issue_fixture(
    flow: &mut LoginFlow<Store>,
    session: &PasswordSession,
    binding: Binding,
    purpose: Purpose,
) -> RecentAuth {
    flow.reauthenticate(session, binding, PEER, purpose, None, |_| async {
        Ok(true)
    })
    .await
    .unwrap()
}

fn candidate() -> Verifier {
    Verifier(Zeroizing::new("$argon2id$replacement".into()))
}

#[tokio::test(flavor = "current_thread")]
async fn step_up_binds_each_proof_to_server_account_login_device_purpose_and_deadline()
-> sqlx::Result<()> {
    let root = Root::new("proof");
    let mut service = root.open().await;
    service.seed("$argon2id$fixture").await?;
    service
        .db()
        .execute(
            "INSERT INTO users VALUES ('second','second','Member','$argon2id$fixture',1);
                         INSERT INTO password_policy(user_id) VALUES ('second')",
        )
        .await?;
    let session = login_fixture(&mut service.flow, NAME, CLI).await;
    let same_device = login_fixture(&mut service.flow, NAME, CLI).await;
    let second_device = login_fixture(&mut service.flow, NAME, OTHER).await;
    let other = login_fixture(&mut service.flow, "second", CLI).await;
    let proof = issue_fixture(&mut service.flow, &session, CLI, Purpose::Password).await;
    let enrollment = issue_fixture(&mut service.flow, &session, CLI, Purpose::MfaEnroll).await;
    assert_eq!(proof.expires_at(), 1300);
    let web = Binding {
        client: Client::Web,
        ..CLI
    };
    for (login, binding, submitted) in [
        (&session, OTHER, &proof),
        (&session, web, &proof),
        (&same_device, CLI, &proof),
        (&second_device, OTHER, &proof),
        (&other, CLI, &proof),
        (&session, CLI, &enrollment),
    ] {
        assert_eq!(
            service
                .change_password(login, binding, submitted, new_password())
                .await,
            Err(LoginError::Denied)
        );
    }
    let digests: Vec<Vec<u8>> = sqlx::query_scalar("SELECT digest FROM recent_auth")
        .fetch_all(service.db())
        .await?;
    assert_eq!(digests.len(), 2);
    assert!(
        digests
            .iter()
            .all(|d| d != proof.secret.as_slice() && d != enrollment.secret.as_slice())
    );
    for statement in [
        "UPDATE recent_auth SET server_id='foreign'",
        "UPDATE recent_auth SET credential_version=2",
        "UPDATE recent_auth SET device_id=zeroblob(16)",
        "UPDATE recent_auth SET client='web'",
        "UPDATE recent_auth SET user_id='second'",
    ] {
        service.db().execute("SAVEPOINT altered").await?;
        service.db().execute(statement).await?;
        assert!(matches!(
            service
                .flow
                .store
                .inspect(&session, &proof, &|| Ok(1000))
                .await,
            Err(Failure::Denied(_))
        ));
        service
            .db()
            .execute("ROLLBACK TO altered; RELEASE altered")
            .await?;
    }
    service.at(1300);
    assert_eq!(
        service
            .change_password(&session, CLI, &proof, new_password())
            .await,
        Err(LoginError::Denied)
    );
    service
        .check(&session, CLI, Action::BusinessRead)
        .await
        .unwrap();
    service.close().await.unwrap();
    Ok(())
}

#[tokio::test(flavor = "current_thread")]
async fn step_up_rechecks_before_issue_and_shares_both_login_budgets() -> sqlx::Result<()> {
    let root = Root::new("budget");
    let mut service = root.open().await;
    service.seed("$argon2id$fixture").await?;
    let session = login_fixture(&mut service.flow, NAME, CLI).await;
    let store = &mut service.flow.store;
    let purpose = Purpose::Password;
    let attempt = store
        .reserve(NAME, PEER, CLI, Some(purpose), &|| Ok(1000))
        .await
        .unwrap();
    store
        .0
        .execute("UPDATE users SET credential_version=2")
        .await?;
    assert!(matches!(
        store
            .issue(&session, &attempt, purpose, true, None, &|| Ok(1001))
            .await,
        Err(Failure::Denied(_))
    ));
    let session = login_fixture(&mut service.flow, NAME, CLI).await;
    for _ in 0..4 {
        assert!(matches!(
            service
                .flow
                .reauthenticate(&session, CLI, PEER, purpose, None, |_| async { Ok(false) })
                .await,
            Err(Failure::Denied(_))
        ));
    }
    for _ in 0..2 {
        assert!(matches!(
            service
                .flow
                .reauthenticate(&session, CLI, PEER, purpose, None, |_| async {
                    panic!("throttled verification")
                })
                .await,
            Err(Failure::Denied(Denial::Throttled))
        ));
    }
    assert!(matches!(
        service
            .flow
            .login(NAME, PEER, OTHER, |_| async { panic!("throttled login") })
            .await,
        Err(Failure::Denied(Denial::Throttled))
    ));
    service.at(1060);
    for i in 0..20 {
        service
            .flow
            .store
            .reserve(&format!("other-{i}"), PEER, CLI, None, &|| Ok(1060))
            .await
            .unwrap();
    }
    assert!(matches!(
        service
            .flow
            .reauthenticate(&session, CLI, PEER, purpose, None, |_| async {
                panic!("source throttled")
            })
            .await,
        Err(Failure::Denied(Denial::Throttled))
    ));
    let counts:(i64,i64)=sqlx::query_as("SELECT (SELECT count(*) FROM recent_auth), count(*) FROM step_up_audit WHERE reason='throttled'").fetch_one(service.db()).await?;
    assert_eq!(counts, (0, 3));
    service.close().await.unwrap();
    Ok(())
}

#[tokio::test(flavor = "current_thread")]
async fn step_up_rechecks_after_hash_and_rolls_back_on_missing_audit() -> sqlx::Result<()> {
    let root = Root::new("atomic");
    let mut service = root.open().await;
    service.seed("$argon2id$fixture").await?;
    service
        .db()
        .execute("UPDATE password_policy SET temporary_until=1200")
        .await?;
    let session = login_fixture(&mut service.flow, NAME, CLI).await;
    let proof = issue_fixture(&mut service.flow, &session, CLI, Purpose::Password).await;
    let store = &mut service.flow.store;
    let current = store.inspect(&session, &proof, &|| Ok(1000)).await.unwrap();
    for now in [999, 1200] {
        assert!(matches!(
            store
                .replace(&session, &proof, &current, candidate(), &move || Ok(now))
                .await,
            Err(Failure::Denied(_))
        ));
    }
    store
        .0
        .execute("UPDATE password_policy SET disabled=1")
        .await?;
    assert!(matches!(
        store
            .replace(&session, &proof, &current, candidate(), &|| Ok(1001))
            .await,
        Err(Failure::Denied(_))
    ));
    store
        .0
        .execute(
            "UPDATE password_policy SET disabled=0;
        CREATE TEMP TRIGGER fail_audit BEFORE INSERT ON step_up_audit
        WHEN NEW.outcome='success' AND NOT EXISTS (SELECT 1 FROM recent_auth)
        BEGIN SELECT RAISE(ABORT,'private-marker'); END",
        )
        .await?;
    let error = store
        .replace(&session, &proof, &current, candidate(), &|| Ok(1001))
        .await
        .unwrap_err();
    assert!(matches!(error, Failure::Storage(_)));
    assert!(!format!("{error:?}").contains("private-marker"));
    let restored = store.inspect(&session, &proof, &|| Ok(1002)).await.unwrap();
    assert!(current == restored);
    store.0.execute("DROP TRIGGER fail_audit").await?;
    store
        .replace(&session, &proof, &current, candidate(), &|| Ok(1003))
        .await
        .unwrap();
    service.close().await.unwrap();
    Ok(())
}

#[tokio::test(flavor = "current_thread")]
async fn step_up_concurrent_submissions_commit_once_and_invalidate_every_old_login()
-> sqlx::Result<()> {
    let root = Root::new("race");
    let mut service = root.open().await;
    service.seed("$argon2id$fixture").await?;
    let session = login_fixture(&mut service.flow, NAME, CLI).await;
    let second = login_fixture(&mut service.flow, NAME, OTHER).await;
    let proof = issue_fixture(&mut service.flow, &session, CLI, Purpose::Password).await;
    let stale = issue_fixture(&mut service.flow, &second, OTHER, Purpose::Password).await;

    // A second connection inside the same locked test root lets both requests
    // finish preflight before either competes for the SQLite writer lock.
    let db = SqliteConnection::connect_with(
        &sqlx::sqlite::SqliteConnectOptions::new().filename(root.0.join("yiwocode.sqlite3")),
    )
    .await?;
    let mut rival = LoginFlow {
        boot_restart: None,
        limits: crate::MockLimits::default(),
        samples: Default::default(),
        store: Store(db, None, None, None),
        issuer: Arc::clone(&service.flow.issuer),
        clock: Box::new(|| Ok(1000)),
    };
    let barrier = tokio::sync::Barrier::new(2);
    let prepare = |_: Zeroizing<String>, _: Password| async {
        barrier.wait().await;
        Ok(candidate())
    };
    let (a, b) = tokio::time::timeout(std::time::Duration::from_secs(5), async {
        tokio::join!(
            service
                .flow
                .change_password(&session, CLI, &proof, new_password(), prepare),
            rival.change_password(&session, CLI, &proof, new_password(), prepare)
        )
    })
    .await
    .unwrap();
    assert!(matches!(
        (a, b),
        (Ok(()), Err(Failure::Denied(_))) | (Err(Failure::Denied(_)), Ok(()))
    ));
    rival.store.0.close().await?;
    for (login, binding, expired) in [(&session, CLI, &proof), (&second, OTHER, &stale)] {
        assert_eq!(
            service.check(login, binding, Action::BusinessRead).await,
            Err(LoginError::Denied)
        );
        assert_eq!(
            service
                .change_password(login, binding, expired, new_password())
                .await,
            Err(LoginError::Denied)
        );
    }
    let fresh = login_fixture(&mut service.flow, NAME, OTHER).await;
    assert_eq!(
        service
            .change_password(&fresh, OTHER, &stale, new_password())
            .await,
        Err(LoginError::Denied)
    );
    service.close().await.unwrap();
    let mut reopened = root.open().await;
    let saved:(i64,i64,i64)=sqlx::query_as("SELECT credential_version, (SELECT count(*) FROM recent_auth),
            (SELECT count(*) FROM step_up_audit WHERE action='password.change' AND outcome='success') FROM users")
            .fetch_one(reopened.db()).await?;
    assert_eq!(saved, (2, 0, 1));
    reopened.close().await.unwrap();
    Ok(())
}

#[tokio::test(flavor = "current_thread")]
async fn settings_require_live_authority_and_commit_proof_with_audit() -> sqlx::Result<()> {
    use crate::application::login::settings::{Decision, Save};
    use crate::domain::settings::Value;
    let root = Root::new("settings");
    let mut service = root.open().await;
    service.seed("$argon2id$fixture").await?;
    service
        .db()
        .execute("UPDATE users SET role='Admin'")
        .await?;
    let session = login_fixture(&mut service.flow, NAME, CLI).await;
    let credentials = service.flow.issue_credentials(&session, CLI).await.unwrap();
    let actor = service
        .flow
        .check_access(&credentials.access, CLI)
        .await
        .unwrap();
    let make = |proof| {
        Some(Save {
            revision: 1,
            key: "settings-test".into(),
            changes: [("activeTurns", Some(Value::Number(1)))].into(),
            proof,
        })
    };
    let grant = issue_fixture(&mut service.flow, &actor, CLI, Purpose::Settings).await;
    let copy = || RecentAuth {
        secret: grant.secret.clone(),
        expires: grant.expires,
        scope: actor.scope(),
    };
    let mut invalid = make(Some(copy())).unwrap();
    invalid
        .changes
        .insert("idleMinutes", Some(Value::Number(0)));
    assert!(matches!(
        service.flow.settings(&actor, Some(invalid)).await.unwrap(),
        Decision::Invalid
    ));
    service
        .db()
        .execute(
            "CREATE TEMP TRIGGER fail_audit BEFORE INSERT ON step_up_audit
         WHEN NEW.action='settings.change' AND NEW.outcome='success'
         BEGIN SELECT RAISE(ABORT,'private-marker'); END",
        )
        .await?;
    let result = service.flow.settings(&actor, make(Some(copy()))).await;
    assert!(matches!(result, Err(Failure::Storage(_))));
    assert!(
        matches!(service.flow.settings(&actor,None).await.unwrap(), Decision::Read(s) if s.revision()==1)
    );
    service.db().execute("DROP TRIGGER fail_audit").await?;
    assert!(
        matches!(service.flow.settings(&actor,make(Some(copy()))).await.unwrap(), Decision::Read(s) if s.revision()==2)
    );
    service
        .db()
        .execute("UPDATE users SET role='Viewer'")
        .await?;
    assert!(matches!(
        service.flow.settings(&actor, make(None)).await,
        Err(Failure::Denied(_))
    ));
    service.close().await.unwrap();
    Ok(())
}
