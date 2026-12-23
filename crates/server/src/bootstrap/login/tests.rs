//! Exercise the real handler and transactional store on disposable server roots.

use super::*;
use crate::application::login::LoginStore;
use crate::domain::Password;
use crate::domain::login::{Client, Denial, Next};
use crate::infrastructure::admin;
use sqlx::{Executor, SqliteConnection};
use std::fs;
use std::net::Ipv4Addr;
use std::path::PathBuf;

const CLI: Binding = Binding {
    client: Client::Cli,
    device: [1; 16],
};
const PEER: IpAddr = IpAddr::V4(Ipv4Addr::LOCALHOST);
const NAME: &str = "test-user";
// Only two concurrent password checks can run in the process. Independently
// scheduled fixtures using the real verifier must share that budget.
static PASSWORD_FIXTURES: tokio::sync::Semaphore = tokio::sync::Semaphore::const_new(2);

fn secret() -> Zeroizing<String> {
    Zeroizing::new("test-only-private-marker".to_owned())
}

struct Root(PathBuf);

impl Root {
    fn new(label: &str) -> Self {
        let root = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("../../build/tmp")
            .join(format!("login-{label}-{}", std::process::id()));
        fs::create_dir(&root).unwrap();
        Self(root.join("private"))
    }

    async fn open(&self) -> PasswordService {
        let mut service = PasswordService::open(&self.0).await.unwrap();
        service.at(1000);
        service
    }
}

impl Drop for Root {
    fn drop(&mut self) {
        fs::remove_dir_all(self.0.parent().unwrap()).unwrap();
    }
}

impl PasswordService {
    fn at(&mut self, now: i64) {
        self.flow.clock = Box::new(move || Ok(now));
    }
    fn db(&mut self) -> &mut SqliteConnection {
        &mut self.flow.store.0
    }
    async fn seed(&mut self, encoded: &str) -> sqlx::Result<()> {
        sqlx::query("INSERT INTO users VALUES ('fixture-id',?,'Member',?,1)")
            .bind(NAME)
            .bind(encoded)
            .execute(self.db())
            .await?;
        self.db()
            .execute("INSERT INTO password_policy(user_id) VALUES ('fixture-id')")
            .await?;
        Ok(())
    }
}

#[tokio::test(flavor = "current_thread")]
async fn login_handler_checks_password_expiry_binding_and_only_the_required_step()
-> sqlx::Result<()> {
    let _permit = PASSWORD_FIXTURES.acquire().await.unwrap();
    let root = Root::new("handler");
    let mut service = root.open().await;
    let verifier = admin::hash(Password::confirmed(secret(), secret()).unwrap()).unwrap();
    service.seed(&verifier.0).await?;
    assert!(matches!(
        PasswordService::open(&root.0).await,
        Err(LoginError::Unavailable)
    ));
    let ordinary = service.login(NAME, secret(), PEER, CLI).await.unwrap();
    assert_eq!(ordinary.next(), Next::Authenticated);
    assert_eq!(ordinary.expires_at(), 1900);
    service
        .check(&ordinary, CLI, Action::BusinessRead)
        .await
        .unwrap();
    for binding in [
        Binding {
            device: [2; 16],
            ..CLI
        },
        Binding {
            client: Client::Web,
            ..CLI
        },
    ] {
        assert_eq!(
            service
                .check(&ordinary, binding, Action::BusinessRead)
                .await,
            Err(LoginError::Denied)
        );
    }
    service.at(1900);
    assert_eq!(
        service.check(&ordinary, CLI, Action::BusinessRead).await,
        Err(LoginError::Denied)
    );
    service
        .db()
        .execute("UPDATE password_policy SET temporary_until=1900")
        .await?;
    for (name, password) in [
        (NAME, secret()),
        ("missing-private-marker", secret()),
        (NAME, Zeroizing::new("incorrect".into())),
    ] {
        let error = service
            .login(name, password, PEER, CLI)
            .await
            .err()
            .unwrap();
        assert_eq!(error, LoginError::Denied);
        assert_eq!(error.to_string(), "authentication denied");
    }
    service
        .db()
        .execute("UPDATE password_policy SET temporary_until=2400,enroll_required=1")
        .await?;
    let setup = service.login(NAME, secret(), PEER, CLI).await.unwrap();
    assert_eq!(setup.next(), Next::ChangePassword);
    assert_eq!(setup.expires_at(), 2200);
    for action in [Action::ReauthenticatePassword, Action::ChangePassword] {
        service.check(&setup, CLI, action).await.unwrap();
    }
    for action in [
        Action::ReauthenticateSettings,
        Action::ReauthenticateManagement,
        Action::BusinessRead,
        Action::Refresh,
        Action::SocketTicket,
        Action::ReauthenticateEnrollment,
        Action::EnrollMfa,
        Action::VerifyEnrollment,
    ] {
        assert_eq!(
            service.check(&setup, CLI, action).await,
            Err(LoginError::Denied)
        );
    }
    assert!(matches!(
        service.login(NAME, secret(), PEER, CLI).await,
        Err(LoginError::Denied)
    ));
    service.at(2200);
    assert_eq!(
        service.check(&setup, CLI, Action::ChangePassword).await,
        Err(LoginError::Denied)
    );
    service
        .db()
        .execute(
            "UPDATE password_policy SET temporary_until=NULL,consumed_at=NULL;
                          UPDATE users SET credential_version=2",
        )
        .await?;
    let enrollment = service
        .flow
        .password(
            NAME,
            secret(),
            PEER,
            CLI,
            LoginSupport::Complete(LoginIntent::EnrollMfa),
            async |_, _| Ok(true),
        )
        .await
        .unwrap();
    assert_eq!(enrollment.next(), Next::EnrollMfa);
    for action in [
        Action::ReauthenticateEnrollment,
        Action::EnrollMfa,
        Action::VerifyEnrollment,
    ] {
        service.check(&enrollment, CLI, action).await.unwrap();
    }
    for action in [
        Action::ChangePassword,
        Action::Refresh,
        Action::ReauthenticateSettings,
        Action::ReauthenticateManagement,
        Action::BusinessRead,
    ] {
        assert_eq!(
            service.check(&enrollment, CLI, action).await,
            Err(LoginError::Denied)
        );
    }
    service
        .db()
        .execute("UPDATE users SET credential_version=3")
        .await?;
    assert_eq!(
        service.check(&enrollment, CLI, Action::EnrollMfa).await,
        Err(LoginError::Denied)
    );
    let decisions: Vec<String> =
        sqlx::query_scalar("SELECT reason FROM password_audit ORDER BY rowid")
            .fetch_all(service.db())
            .await?;
    assert!(
        decisions
            == [
                "password_verified",
                "expired",
                "invalid_credential",
                "invalid_credential",
                "change_password",
                "already_used",
                "enroll_mfa"
            ]
    );
    service.close().await.unwrap();
    let bytes = fs::read(root.0.join("yiwocode.sqlite3")).unwrap();
    assert!(
        !bytes
            .windows(b"private-marker".len())
            .any(|b| b == b"private-marker")
    );
    Ok(())
}

#[tokio::test(flavor = "current_thread")]
async fn login_reserves_both_budgets_before_verification_and_recovers_at_deadline()
-> sqlx::Result<()> {
    let root = Root::new("rates");
    let mut service = root.open().await;
    for i in 1..=5 {
        let result = service
            .flow
            .login(NAME, Ipv4Addr::new(127, 0, 0, i).into(), CLI, |_| async {
                Ok(false)
            })
            .await;
        assert!(matches!(result, Err(Failure::Denied(Denial::Invalid))));
    }
    service.close().await.unwrap();
    let mut service = root.open().await;
    service.at(1059);
    assert!(matches!(
        service
            .login(
                "TEST-USER",
                secret(),
                Ipv4Addr::new(127, 0, 0, 6).into(),
                CLI
            )
            .await,
        Err(LoginError::Denied)
    ));
    let reason: String =
        sqlx::query_scalar("SELECT reason FROM password_audit ORDER BY rowid DESC LIMIT 1")
            .fetch_one(service.db())
            .await?;
    assert!(reason == "throttled");
    service.at(1060);
    // Abandoned reservations also count. Changing names cannot evade the source limit.
    for i in 0..20 {
        let name = if i == 0 {
            NAME.to_owned()
        } else {
            format!("name-{i}")
        };
        service
            .flow
            .store
            .reserve(&name, PEER, CLI, None, &|| Ok(1060))
            .await
            .unwrap();
    }
    let result = service
        .flow
        .login("extra", PEER, CLI, |_| async {
            panic!("throttled verification")
        })
        .await;
    assert!(matches!(result, Err(Failure::Denied(Denial::Throttled))));
    service.at(1120);
    let result = service
        .flow
        .login("extra", PEER, CLI, |_| async { Ok(false) })
        .await;
    assert!(matches!(result, Err(Failure::Denied(Denial::Invalid))));
    service.close().await.unwrap();
    Ok(())
}

#[tokio::test(flavor = "current_thread")]
async fn login_commit_rechecks_expiry_version_and_one_use_and_rolls_back_failed_audit()
-> sqlx::Result<()> {
    let root = Root::new("commit");
    let mut service = root.open().await;
    service.seed("$argon2id$fixture").await?;
    service
        .db()
        .execute("UPDATE password_policy SET temporary_until=1001")
        .await?;
    let store = &mut service.flow.store;
    let expired = store
        .reserve(NAME, PEER, CLI, None, &|| Ok(1000))
        .await
        .unwrap();
    assert!(matches!(
        store
            .finish(&expired, Some(LoginIntent::SignIn), CLI, &|| Ok(1001))
            .await,
        Err(Failure::Denied(Denial::Expired))
    ));
    store
        .0
        .execute("UPDATE password_policy SET temporary_until=1100")
        .await?;
    let stale = store
        .reserve(NAME, PEER, CLI, None, &|| Ok(1002))
        .await
        .unwrap();
    store
        .0
        .execute("UPDATE users SET credential_version=2")
        .await?;
    assert!(matches!(
        store
            .finish(&stale, Some(LoginIntent::SignIn), CLI, &|| Ok(1003))
            .await,
        Err(Failure::Denied(Denial::Changed))
    ));
    let first = store
        .reserve(NAME, PEER, CLI, None, &|| Ok(1004))
        .await
        .unwrap();
    let rival = store
        .reserve(NAME, PEER, CLI, None, &|| Ok(1004))
        .await
        .unwrap();
    store
        .0
        .execute(
            "CREATE TEMP TRIGGER fail_event BEFORE INSERT ON password_audit
        WHEN EXISTS (SELECT 1 FROM password_policy WHERE consumed_at IS NOT NULL)
        BEGIN SELECT RAISE(ABORT,'private-marker'); END",
        )
        .await?;
    let error = store
        .finish(&first, Some(LoginIntent::SignIn), CLI, &|| Ok(1005))
        .await
        .unwrap_err();
    assert!(matches!(error, Failure::Storage(_)));
    assert!(!format!("{error:?}").contains("private-marker"));
    let consumed: Option<i64> = sqlx::query_scalar("SELECT consumed_at FROM password_policy")
        .fetch_one(&mut store.0)
        .await?;
    assert_eq!(consumed, None);
    store.0.execute("DROP TRIGGER fail_event").await?;
    assert_eq!(
        store
            .finish(&first, Some(LoginIntent::SignIn), CLI, &|| Ok(1006))
            .await
            .unwrap(),
        (Next::ChangePassword, 1006)
    );
    assert!(matches!(
        store
            .finish(&rival, Some(LoginIntent::SignIn), CLI, &|| Ok(1006))
            .await,
        Err(Failure::Denied(Denial::Changed))
    ));
    service.close().await.unwrap();
    let mut service = root.open().await;
    let saved:(i64,i64)=sqlx::query_as("SELECT consumed_at,(SELECT count(*) FROM password_audit WHERE outcome='restricted') FROM password_policy")
        .fetch_one(service.db()).await?;
    assert_eq!(saved, (1006, 1));
    service.close().await.unwrap();
    Ok(())
}

#[tokio::test(flavor = "current_thread")]
async fn login_scope_rejects_foreign_instances_and_disabled_or_damaged_accounts() -> sqlx::Result<()>
{
    let root = Root::new("scope");
    let mut service = root.open().await;
    service.seed("$argon2id$fixture").await?;
    service
        .db()
        .execute("UPDATE password_policy SET temporary_until=1010")
        .await?;
    let session = service
        .flow
        .login(NAME, PEER, CLI, |_| async { Ok(true) })
        .await
        .unwrap();
    assert_eq!(session.expires_at(), 1010);
    service
        .check(&session, CLI, Action::ChangePassword)
        .await
        .unwrap();
    service.close().await.unwrap();
    let mut service = root.open().await;
    assert_eq!(
        service.check(&session, CLI, Action::ChangePassword).await,
        Err(LoginError::Denied)
    );
    service
        .db()
        .execute("UPDATE password_policy SET disabled=1")
        .await?;
    let result = service
        .flow
        .login(NAME, PEER, CLI, |_| async { Ok(true) })
        .await;
    assert!(matches!(result, Err(Failure::Denied(Denial::Disabled))));
    service.db().execute("DELETE FROM password_policy").await?;
    assert!(matches!(
        service.login(NAME, secret(), PEER, CLI).await,
        Err(LoginError::Unavailable)
    ));
    service.close().await.unwrap();
    Ok(())
}

mod step_up;

mod mfa;

mod accounts;
mod audit;
mod authorization;
mod budgets;
mod decisions;
mod device;
mod dispatch;
mod display;
mod follow_up;
mod onboarding;
mod projections;
mod projects;
mod queue;
mod races;
mod recovery;
mod resolution;
mod restart;
mod restored;
mod returning;
mod revocation;
mod rpi;
