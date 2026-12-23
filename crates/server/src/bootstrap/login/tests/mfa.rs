use super::*;
use crate::application::login::mfa::FactorStore;
use crate::{Exposure, FactorCode, Purpose};
use totp_rs::{Builder, Secret, Totp};

impl Root {
    pub(super) async fn public(&self) -> PasswordService {
        let mut service =
            PasswordService::open_with_mfa(&self.0, Exposure::Public, Zeroizing::new([7; 32]))
                .await
                .unwrap();
        service.at(1000);
        service
    }
}

#[tokio::test(flavor = "current_thread")]
async fn mfa_public_admin_enrollment_is_explicit_and_restricted() -> sqlx::Result<()> {
    let root = Root::new("mfa-public");
    let mut service = root.public().await;
    service.seed("$argon2id$fixture").await?;
    service
        .db()
        .execute("UPDATE users SET role='Admin'")
        .await?;
    let ordinary = candidate(&mut service, CLI).await;
    assert_eq!(ordinary.next(), Next::Authenticated);
    service.issue_credentials(&ordinary, CLI).await.unwrap();
    let login = service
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
    assert_eq!(login.next(), Next::EnrollMfa);
    assert_eq!(login.expires_at(), 1300);
    assert!(matches!(
        service.issue_credentials(&login, CLI).await,
        Err(LoginError::Denied)
    ));
    for action in [
        Action::BusinessRead,
        Action::Refresh,
        Action::SocketTicket,
        Action::ChangePassword,
    ] {
        assert_eq!(
            service.check(&login, CLI, action).await,
            Err(LoginError::Denied)
        );
    }
    assert!(matches!(
        service
            .verify_login(&login, CLI, PEER, FactorCode::Recovery(secret()))
            .await,
        Err(LoginError::Denied)
    ));
    service.close().await.unwrap();
    Ok(())
}

const WEB: Binding = Binding {
    client: Client::Web,
    device: [2; 16],
};

// Only password verification is stubbed. The clock, authenticated binding and
// test authenticator are controlled by the fixture.
async fn candidate(service: &mut PasswordService, binding: Binding) -> PasswordSession {
    service
        .flow
        .login(NAME, PEER, binding, |_| async { Ok(true) })
        .await
        .unwrap()
}

async fn proof(
    service: &mut PasswordService,
    login: &PasswordSession,
    purpose: Purpose,
) -> RecentAuth {
    service
        .flow
        .reauthenticate(login, CLI, PEER, purpose, None, |_| async { Ok(true) })
        .await
        .unwrap()
}

pub(super) fn code(totp: &Totp, time: u64) -> Zeroizing<String> {
    Zeroizing::new(totp.generate(time).to_string())
}

pub(super) fn import(enrollment: &mut Enrollment) -> Totp {
    let uri = enrollment.take_uri().unwrap();
    assert!(enrollment.take_uri().is_none());
    assert!(uri.starts_with("otpauth://totp/YiwoCode:"));
    let seed = uri
        .split_once("?secret=")
        .unwrap()
        .1
        .split('&')
        .next()
        .unwrap();
    Builder::new()
        .with_secret(Secret::try_from_base32(seed).unwrap())
        .build()
        .unwrap()
}

async fn pending(service: &mut PasswordService, login: &PasswordSession) -> (Enrollment, Totp) {
    let auth = proof(service, login, Purpose::MfaEnroll).await;
    let mut enrollment = service.enroll(login, CLI, &auth).await.unwrap();
    assert!(matches!(
        service.enroll(login, CLI, &auth).await,
        Err(LoginError::Denied)
    ));
    let totp = import(&mut enrollment);
    (enrollment, totp)
}

async fn enrolled(service: &mut PasswordService) -> (Totp, Vec<Zeroizing<String>>) {
    service.seed("$argon2id$fixture").await.unwrap();
    let login = candidate(service, CLI).await;
    let (enrollment, totp) = pending(service, &login).await;
    let codes = service
        .verify_enrollment(&login, CLI, PEER, &enrollment, code(&totp, 1000))
        .await
        .unwrap();
    assert_eq!(
        service.check(&login, CLI, Action::BusinessRead).await,
        Err(LoginError::Denied)
    );
    (totp, codes.into_codes())
}

#[tokio::test(flavor = "current_thread")]
async fn mfa_enrollment_is_bound_expires_and_rolls_back_failed_audit() -> sqlx::Result<()> {
    let root = Root::new("mfa-bind");
    let mut service = root.public().await;
    service.seed("$argon2id$fixture").await?;
    let login = candidate(&mut service, CLI).await;
    let rival = candidate(&mut service, CLI).await;
    let wrong = proof(&mut service, &login, Purpose::Password).await;
    assert!(matches!(
        service.enroll(&login, CLI, &wrong).await,
        Err(LoginError::Denied)
    ));
    service
        .db()
        .execute("UPDATE password_policy SET enroll_required=1")
        .await?;
    let login = candidate(&mut service, CLI).await;
    let (pending_setup, totp) = pending(&mut service, &login).await;
    assert_eq!(pending_setup.expires_at(), 1300);
    assert!(matches!(
        service
            .verify_enrollment(&rival, CLI, PEER, &pending_setup, code(&totp, 1000))
            .await,
        Err(LoginError::Denied)
    ));
    let same_device = candidate(&mut service, CLI).await;
    for (s, b) in [(&same_device, CLI), (&login, WEB)] {
        assert!(matches!(
            service
                .verify_enrollment(s, b, PEER, &pending_setup, code(&totp, 1000))
                .await,
            Err(LoginError::Denied)
        ));
    }
    assert!(matches!(
        service
            .verify_enrollment(&login, CLI, PEER, &pending_setup, secret())
            .await,
        Err(LoginError::Denied)
    ));
    service.at(1300);
    assert!(matches!(
        service
            .verify_enrollment(&login, CLI, PEER, &pending_setup, code(&totp, 1300))
            .await,
        Err(LoginError::Denied)
    ));
    let fresh = candidate(&mut service, CLI).await;
    assert_eq!(fresh.next(), Next::Authenticated);
    let (pending_setup, totp) = pending(&mut service, &fresh).await;
    service
        .db()
        .execute(
            "CREATE TEMP TRIGGER abort_confirm BEFORE INSERT ON mfa_audit
        WHEN NEW.action='mfa.confirm' AND NEW.outcome='success'
        BEGIN SELECT RAISE(ABORT,'private-marker'); END",
        )
        .await?;
    assert!(matches!(
        service
            .verify_enrollment(&fresh, CLI, PEER, &pending_setup, code(&totp, 1300))
            .await,
        Err(LoginError::Unavailable)
    ));
    let state: (i64, i64, i64, i64, i64) = sqlx::query_as(
        "SELECT credential_version,enroll_required,
        (SELECT count(*) FROM mfa_factors),(SELECT count(*) FROM mfa_recovery),
        (SELECT count(*) FROM mfa_challenges) FROM users JOIN password_policy USING(user_id)",
    )
    .fetch_one(service.db())
    .await?;
    assert_eq!(state, (1, 1, 0, 0, 1));
    service.db().execute("DROP TRIGGER abort_confirm").await?;
    let codes = service
        .verify_enrollment(&fresh, CLI, PEER, &pending_setup, code(&totp, 1300))
        .await
        .unwrap()
        .into_codes();
    assert_eq!(codes.len(), 8);
    assert!(matches!(
        service
            .verify_enrollment(&fresh, CLI, PEER, &pending_setup, code(&totp, 1300))
            .await,
        Err(LoginError::Denied)
    ));
    service.close().await.unwrap();
    let bytes = fs::read(root.0.join("yiwocode.sqlite3")).unwrap();
    for value in [
        totp.secret().as_bytes(),
        b"otpauth://",
        b"private-marker",
        codes[0].as_bytes(),
    ] {
        assert!(!bytes.windows(value.len()).any(|w| w == value));
    }
    Ok(())
}

#[tokio::test(flavor = "current_thread")]
async fn mfa_login_replay_and_step_up_share_counters_and_recovery_digests() -> sqlx::Result<()> {
    let root = Root::new("mfa-replay");
    let mut service = root.public().await;
    let (totp, codes) = enrolled(&mut service).await;
    let first = candidate(&mut service, CLI).await;
    let other = candidate(&mut service, WEB).await;
    assert_eq!(first.next(), Next::VerifyMfa);
    assert_eq!(
        service.check(&first, CLI, Action::BusinessRead).await,
        Err(LoginError::Denied)
    );
    assert!(matches!(
        service
            .verify_login(&first, CLI, PEER, FactorCode::Totp(code(&totp, 1000)))
            .await,
        Err(LoginError::Denied)
    ));
    service.at(1030);
    assert!(matches!(
        service
            .verify_login(&first, WEB, PEER, FactorCode::Totp(code(&totp, 1030)))
            .await,
        Err(LoginError::Denied)
    ));
    let login = service
        .verify_login(&first, CLI, PEER, FactorCode::Totp(code(&totp, 1030)))
        .await
        .unwrap();
    assert_eq!(login.next(), Next::Authenticated);
    service
        .check(&login, CLI, Action::BusinessRead)
        .await
        .unwrap();
    assert!(matches!(
        service
            .verify_login(&other, WEB, PEER, FactorCode::Totp(code(&totp, 1030)))
            .await,
        Err(LoginError::Denied)
    ));
    service.at(1100);
    let recover = || FactorCode::Recovery(codes[0].clone());
    assert!(matches!(
        service.verify_login(&first, CLI, PEER, recover()).await,
        Err(LoginError::Denied)
    ));
    let recovered = service
        .verify_login(&other, WEB, PEER, recover())
        .await
        .unwrap();
    assert_eq!(recovered.next(), Next::Authenticated);
    for factor in [None, Some(recover())] {
        assert!(matches!(
            service
                .flow
                .reauthenticate(&login, CLI, PEER, Purpose::Password, factor, |_| async {
                    Ok(true)
                })
                .await,
            Err(Failure::Denied(_))
        ));
    }
    service
        .flow
        .reauthenticate(
            &login,
            CLI,
            PEER,
            Purpose::Password,
            Some(FactorCode::Totp(code(&totp, 1100))),
            |_| async { Ok(true) },
        )
        .await
        .unwrap();
    let third = candidate(&mut service, CLI).await;
    assert!(matches!(
        service
            .verify_login(&third, CLI, PEER, FactorCode::Totp(code(&totp, 1100)))
            .await,
        Err(LoginError::Denied)
    ));
    service.close().await.unwrap();
    let mut service = root.public().await;
    service.at(1200);
    let next = candidate(&mut service, CLI).await;
    assert!(matches!(
        service.verify_login(&third, CLI, PEER, recover()).await,
        Err(LoginError::Denied)
    ));
    assert!(matches!(
        service.verify_login(&next, CLI, PEER, recover()).await,
        Err(LoginError::Denied)
    ));
    service
        .verify_login(&next, CLI, PEER, FactorCode::Totp(code(&totp, 1200)))
        .await
        .unwrap();
    service.close().await.unwrap();
    Ok(())
}

#[tokio::test(flavor = "current_thread")]
async fn mfa_challenge_attempt_limit_expiry_and_temporary_login_order() -> sqlx::Result<()> {
    let root = Root::new("mfa-limit");
    let mut service = root.public().await;
    let (totp, codes) = enrolled(&mut service).await;
    let challenge = service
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
    assert_eq!(challenge.next(), Next::VerifyMfa);
    for _ in 0..5 {
        assert!(matches!(
            service
                .verify_login(&challenge, CLI, PEER, FactorCode::Totp(secret()))
                .await,
            Err(LoginError::Denied)
        ));
    }
    service.at(1070);
    assert!(matches!(
        service
            .verify_login(&challenge, CLI, PEER, FactorCode::Totp(code(&totp, 1070)))
            .await,
        Err(LoginError::Denied)
    ));
    let expiring = candidate(&mut service, CLI).await;
    service.at(1370);
    let recover = || FactorCode::Recovery(codes[0].clone());
    assert!(matches!(
        service.verify_login(&expiring, CLI, PEER, recover()).await,
        Err(LoginError::Denied)
    ));
    service
        .db()
        .execute("UPDATE password_policy SET temporary_until=1500")
        .await?;
    let a = candidate(&mut service, CLI).await;
    let b = candidate(&mut service, WEB).await;
    assert_eq!(a.next(), Next::VerifyMfa);
    assert_eq!(a.expires_at(), 1500);
    let setup = service
        .verify_login(&a, CLI, PEER, recover())
        .await
        .unwrap();
    assert_eq!(setup.next(), Next::ChangePassword);
    assert!(matches!(
        service
            .verify_login(&b, WEB, PEER, FactorCode::Recovery(codes[1].clone()))
            .await,
        Err(LoginError::Denied)
    ));
    service
        .check(&setup, CLI, Action::ChangePassword)
        .await
        .unwrap();
    service.close().await.unwrap();
    Ok(())
}

#[tokio::test(flavor = "current_thread")]
async fn mfa_key_is_required_and_replacement_revokes_old_codes_only_after_confirmation()
-> sqlx::Result<()> {
    let root = Root::new("mfa-rotate");
    let mut service = root.public().await;
    let (old, codes) = enrolled(&mut service).await;
    service.close().await.unwrap();
    let mut service =
        PasswordService::open_with_mfa(&root.0, Exposure::Local, Zeroizing::new([9; 32]))
            .await
            .unwrap();
    service.at(1090);
    let login = candidate(&mut service, CLI).await;
    assert_eq!(login.next(), Next::VerifyMfa);
    assert!(matches!(
        service
            .verify_login(&login, CLI, PEER, FactorCode::Recovery(codes[0].clone()))
            .await,
        Err(LoginError::Unavailable)
    ));
    service.close().await.unwrap();
    let mut local = root.open().await;
    local.at(1090);
    let login = candidate(&mut local, CLI).await;
    assert_eq!(login.next(), Next::VerifyMfa);
    assert!(matches!(
        local
            .verify_login(&login, CLI, PEER, FactorCode::Totp(code(&old, 1090)))
            .await,
        Err(LoginError::Unavailable)
    ));
    local.close().await.unwrap();

    let mut service = root.public().await;
    service.at(1200);
    let login = candidate(&mut service, CLI).await;
    let full = service
        .verify_login(&login, CLI, PEER, FactorCode::Recovery(codes[0].clone()))
        .await
        .unwrap();
    let auth = service
        .flow
        .reauthenticate(
            &full,
            CLI,
            PEER,
            Purpose::MfaEnroll,
            Some(FactorCode::Totp(code(&old, 1200))),
            |_| async { Ok(true) },
        )
        .await
        .unwrap();
    let mut setup = service.enroll(&full, CLI, &auth).await.unwrap();
    let new = import(&mut setup);
    service.at(1240);
    let challenge = candidate(&mut service, WEB).await;
    let rival = service
        .verify_login(&challenge, WEB, PEER, FactorCode::Totp(code(&old, 1240)))
        .await
        .unwrap();
    let pending_login = candidate(&mut service, WEB).await;
    let replacement = service
        .verify_enrollment(&full, CLI, PEER, &setup, code(&new, 1240))
        .await
        .unwrap()
        .into_codes();
    assert_eq!(
        service.check(&rival, WEB, Action::BusinessRead).await,
        Err(LoginError::Denied)
    );
    let recover = || FactorCode::Recovery(replacement[0].clone());
    assert!(matches!(
        service
            .verify_login(&pending_login, WEB, PEER, recover())
            .await,
        Err(LoginError::Denied)
    ));
    let fresh = candidate(&mut service, WEB).await;
    assert!(matches!(
        service
            .verify_login(&fresh, WEB, PEER, FactorCode::Recovery(codes[1].clone()))
            .await,
        Err(LoginError::Denied)
    ));
    service
        .verify_login(&fresh, WEB, PEER, recover())
        .await
        .unwrap();
    service.close().await.unwrap();
    Ok(())
}

#[tokio::test(flavor = "current_thread")]
async fn mfa_recovery_rolls_back_and_concurrent_devices_consume_once() -> sqlx::Result<()> {
    use sqlx::Connection;
    let root = Root::new("mfa-race");
    let mut service = root.public().await;
    let (_, codes) = enrolled(&mut service).await;
    let a = candidate(&mut service, CLI).await;
    let b = candidate(&mut service, WEB).await;
    let code = FactorCode::Recovery(codes[0].clone());
    service
        .db()
        .execute(
            "CREATE TEMP TRIGGER abort_use BEFORE INSERT ON mfa_audit
        WHEN NEW.action='mfa.recovery' AND NEW.outcome='success'
        BEGIN SELECT RAISE(ABORT,'private-marker'); END",
        )
        .await?;
    assert!(matches!(
        service
            .verify_login(&a, CLI, PEER, FactorCode::Recovery(codes[0].clone()))
            .await,
        Err(LoginError::Unavailable)
    ));
    let saved: (i64, i64) =
        sqlx::query_as("SELECT (SELECT count(*) FROM mfa_recovery),count(*) FROM mfa_challenges")
            .fetch_one(service.db())
            .await?;
    assert_eq!(saved, (8, 2));
    service.db().execute("DROP TRIGGER abort_use").await?;
    let db = SqliteConnection::connect_with(
        &sqlx::sqlite::SqliteConnectOptions::new().filename(root.0.join("yiwocode.sqlite3")),
    )
    .await?;
    let mut rival = Store::new(
        db,
        Some(Protection {
            exposure: Exposure::Public,
            key: Zeroizing::new([7; 32]),
        }),
        None,
        None,
    );
    let store = &mut service.flow.store;
    let first = store
        .reserve(NAME, PEER, CLI, None, &|| Ok(1000))
        .await
        .unwrap();
    let second = rival
        .reserve(NAME, PEER, WEB, None, &|| Ok(1000))
        .await
        .unwrap();
    let (left, right) = tokio::join!(
        store.complete(&a, &first, &code, &|| Ok(1000)),
        rival.complete(&b, &second, &code, &|| Ok(1000))
    );
    assert!(matches!(
        (left, right),
        (Ok((Next::Authenticated, _)), Err(Failure::Denied(_)))
            | (Err(Failure::Denied(_)), Ok((Next::Authenticated, _)))
    ));
    rival.0.close().await?;
    let state: (i64, i64, i64) = sqlx::query_as(
        "SELECT (SELECT count(*) FROM mfa_recovery),(SELECT count(*) FROM mfa_challenges),
        count(*) FROM mfa_audit WHERE action='mfa.recovery' AND outcome='success'",
    )
    .fetch_one(service.db())
    .await?;
    assert_eq!(state, (7, 1, 1));
    service.close().await.unwrap();
    Ok(())
}

#[tokio::test(flavor = "current_thread")]
async fn mfa_rejects_unexpected_factor_and_superseded_or_expired_enrollment() -> sqlx::Result<()> {
    let root = Root::new("mfa-scope");
    let mut service = root.public().await;
    service.seed("$argon2id$fixture").await?;
    let login = candidate(&mut service, CLI).await;
    assert!(matches!(
        service
            .flow
            .reauthenticate(
                &login,
                CLI,
                PEER,
                Purpose::MfaEnroll,
                Some(FactorCode::Totp(secret())),
                |_| async { Ok(true) }
            )
            .await,
        Err(Failure::Denied(_))
    ));
    let (first, old) = pending(&mut service, &login).await;
    let (second, new) = pending(&mut service, &login).await;
    assert!(matches!(
        service
            .verify_enrollment(&login, CLI, PEER, &first, code(&old, 1000))
            .await,
        Err(LoginError::Denied)
    ));
    service.at(second.expires_at());
    service.check(&login, CLI, Action::EnrollMfa).await.unwrap();
    assert!(matches!(
        service
            .verify_enrollment(&login, CLI, PEER, &second, code(&new, 1300))
            .await,
        Err(LoginError::Denied)
    ));
    let count: i64 = sqlx::query_scalar("SELECT count(*) FROM mfa_factors")
        .fetch_one(service.db())
        .await?;
    assert_eq!(count, 0);
    service.close().await.unwrap();
    Ok(())
}
