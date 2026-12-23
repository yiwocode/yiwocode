use super::*;
use crate::DeviceCredentials;

const WEB: Binding = Binding {
    client: Client::Web,
    device: [2; 16],
};

async fn login(service: &mut PasswordService, binding: Binding) -> PasswordSession {
    service
        .flow
        .login(NAME, PEER, binding, |_| async { Ok(true) })
        .await
        .unwrap()
}

async fn issue(service: &mut PasswordService, binding: Binding) -> DeviceCredentials {
    let session = login(service, binding).await;
    service.issue_credentials(&session, binding).await.unwrap()
}

#[tokio::test(flavor = "current_thread")]
async fn device_lost_response_replay_revokes_only_the_matched_family() -> sqlx::Result<()> {
    let root = Root::new("device-replay");
    let mut service = root.open().await;
    service.seed("$argon2id$fixture").await?;
    let first = issue(&mut service, CLI).await;
    let other = issue(&mut service, WEB).await;
    let prior = service.check_access(&first.access, CLI).await.unwrap();
    service.at(1100);
    let lost = service.refresh(&first.refresh, CLI).await.unwrap();
    assert!(matches!(
        service.check_access(&first.access, CLI).await,
        Err(LoginError::Denied)
    ));
    assert_eq!(
        service.check(&prior, CLI, Action::BusinessRead).await,
        Err(LoginError::Denied)
    );
    let latest = service.check_access(&lost.access, CLI).await.unwrap();
    assert!(matches!(
        service.refresh(&first.refresh, CLI).await,
        Err(LoginError::Denied)
    ));
    assert_eq!(
        service.check(&latest, CLI, Action::BusinessRead).await,
        Err(LoginError::Denied)
    );
    service.close().await.unwrap();
    let mut service = root.open().await;
    service.at(1101);
    assert!(matches!(
        service.check_access(&lost.access, CLI).await,
        Err(LoginError::Denied)
    ));
    assert!(matches!(
        service.refresh(&lost.refresh, CLI).await,
        Err(LoginError::Denied)
    ));
    service.check_access(&other.access, WEB).await.unwrap();
    let next = service.refresh(&other.refresh, WEB).await.unwrap();
    service.check_access(&next.access, WEB).await.unwrap();
    service.close().await.unwrap();
    Ok(())
}

#[tokio::test(flavor = "current_thread")]
async fn device_exchange_requires_full_authentication_and_matching_context() -> sqlx::Result<()> {
    let root = Root::new("device-issue");
    let mut service = root.open().await;
    service.seed("$argon2id$fixture").await?;
    service
        .db()
        .execute("UPDATE password_policy SET temporary_until=1500")
        .await?;
    let temporary = login(&mut service, CLI).await;
    assert_eq!(temporary.next(), Next::ChangePassword);
    assert!(matches!(
        service.issue_credentials(&temporary, CLI).await,
        Err(LoginError::Denied)
    ));
    service
        .db()
        .execute(
            "UPDATE password_policy SET temporary_until=NULL, consumed_at=NULL, enroll_required=1",
        )
        .await?;
    let setup = login(&mut service, CLI).await;
    assert_eq!(setup.next(), Next::Authenticated);
    service.issue_credentials(&setup, CLI).await.unwrap();
    service
        .db()
        .execute("UPDATE password_policy SET enroll_required=0")
        .await?;
    let full = login(&mut service, CLI).await;
    assert!(matches!(
        service.issue_credentials(&full, WEB).await,
        Err(LoginError::Denied)
    ));
    let pair = service.issue_credentials(&full, CLI).await.unwrap();
    assert!(matches!(
        service.issue_credentials(&full, CLI).await,
        Err(LoginError::Denied)
    ));
    assert_eq!(
        service.check(&full, CLI, Action::BusinessRead).await,
        Err(LoginError::Denied)
    );
    let active = service.check_access(&pair.access, CLI).await.unwrap();
    assert!(matches!(
        service.issue_credentials(&active, CLI).await,
        Err(LoginError::Denied)
    ));
    for other in [
        Binding {
            device: WEB.device,
            ..CLI
        },
        Binding {
            client: Client::Web,
            ..CLI
        },
    ] {
        assert!(matches!(
            service.check_access(&pair.access, other).await,
            Err(LoginError::Denied)
        ));
        assert!(matches!(
            service.refresh(&pair.refresh, other).await,
            Err(LoginError::Denied)
        ));
    }
    let foreign = Root::new("device-other");
    let mut elsewhere = foreign.open().await;
    elsewhere.seed("$argon2id$fixture").await?;
    assert!(matches!(
        elsewhere.check_access(&pair.access, CLI).await,
        Err(LoginError::Denied)
    ));
    assert!(matches!(
        elsewhere.refresh(&pair.refresh, CLI).await,
        Err(LoginError::Denied)
    ));
    elsewhere.close().await.unwrap();
    // Simulate an adapter putting a credential into the wrong slot.
    assert!(matches!(
        service
            .refresh(&RefreshToken(pair.access.0.clone()), CLI)
            .await,
        Err(LoginError::Denied)
    ));
    assert!(matches!(
        service
            .check_access(&AccessToken(pair.refresh.0.clone()), CLI)
            .await,
        Err(LoginError::Denied)
    ));
    service.refresh(&pair.refresh, CLI).await.unwrap();
    service.close().await.unwrap();
    Ok(())
}

#[tokio::test(flavor = "current_thread")]
async fn device_access_expires_but_dormant_and_active_logins_renew_after_restart()
-> sqlx::Result<()> {
    let root = Root::new("device-expiry");
    let mut service = root.open().await;
    service.seed("$argon2id$fixture").await?;
    let mut pair = issue(&mut service, CLI).await;
    let dormant = issue(&mut service, WEB).await;
    assert_eq!(pair.access_until, 1900);
    for now in [999, pair.access_until] {
        service.at(now);
        assert!(matches!(
            service.check_access(&pair.access, CLI).await,
            Err(LoginError::Denied)
        ));
    }
    for now in [1900, 1000 + 31 * 86400, 1000 + 90 * 86400] {
        service.close().await.unwrap();
        service = root.open().await;
        service.at(now);
        pair = service.refresh(&pair.refresh, CLI).await.unwrap();
        assert_eq!(pair.access_until, now + 900);
        service.check_access(&pair.access, CLI).await.unwrap();
    }
    issue(&mut service, CLI).await;
    let mut next = service.refresh(&dormant.refresh, WEB).await.unwrap();
    service.check_access(&next.access, WEB).await.unwrap();
    for _ in 0..130 {
        next = service.refresh(&next.refresh, WEB).await.unwrap();
    }
    let count: i64 = sqlx::query_scalar(
        "SELECT max(n) FROM (SELECT count(*) n FROM device_tokens GROUP BY login_id)",
    )
    .fetch_one(service.db())
    .await?;
    assert_eq!(count, 129);
    assert!(service.refresh(&dormant.refresh, WEB).await.is_err());
    service.check_access(&next.access, WEB).await.unwrap();
    service.close().await.unwrap();
    Ok(())
}

#[tokio::test(flavor = "current_thread")]
async fn device_rechecks_policy_and_version_across_listener_changes() -> sqlx::Result<()> {
    let root = Root::new("device-policy");
    let mut service = root.open().await;
    service.seed("$argon2id$fixture").await?;
    service
        .db()
        .execute("UPDATE users SET role='Admin'")
        .await?;
    let admin = issue(&mut service, CLI).await;
    service.close().await.unwrap();
    let mut service =
        PasswordService::open_with_mfa(&root.0, Exposure::Public, Zeroizing::new([7; 32]))
            .await
            .unwrap();
    service.at(1001);
    service.check_access(&admin.access, CLI).await.unwrap();
    let renewed = service.refresh(&admin.refresh, CLI).await.unwrap();
    service.check_access(&renewed.access, CLI).await.unwrap();
    service
        .db()
        .execute("UPDATE users SET role='Member'")
        .await?;
    let active = issue(&mut service, CLI).await;
    for change in [
        "UPDATE password_policy SET disabled=1",
        "UPDATE password_policy SET disabled=0,temporary_until=1900",
        "UPDATE password_policy SET temporary_until=NULL; UPDATE users SET credential_version=2",
    ] {
        service.db().execute(change).await?;
        assert!(matches!(
            service.check_access(&active.access, CLI).await,
            Err(LoginError::Denied)
        ));
        assert!(matches!(
            service.refresh(&active.refresh, CLI).await,
            Err(LoginError::Denied)
        ));
    }
    service.close().await.unwrap();
    Ok(())
}

#[tokio::test(flavor = "current_thread")]
async fn device_audit_failure_rolls_back_and_bearers_are_never_written() -> sqlx::Result<()> {
    let root = Root::new("device-audit");
    let mut service = root.open().await;
    service.seed("$argon2id$fixture").await?;
    let login = login(&mut service, CLI).await;
    service
        .db()
        .execute(
            "CREATE TEMP TRIGGER fail_device BEFORE INSERT ON device_audit
        BEGIN SELECT RAISE(ABORT,'private-marker'); END",
        )
        .await?;
    assert!(matches!(
        service.issue_credentials(&login, CLI).await,
        Err(LoginError::Unavailable)
    ));
    let count: i64 = sqlx::query_scalar("SELECT count(*) FROM device_families")
        .fetch_one(service.db())
        .await?;
    assert_eq!(count, 0);
    service.db().execute("DROP TRIGGER fail_device").await?;
    let original = service.issue_credentials(&login, CLI).await.unwrap();
    service
        .db()
        .execute(
            "CREATE TEMP TRIGGER fail_rotation BEFORE INSERT ON device_audit
        WHEN NEW.reason='rotated' BEGIN SELECT RAISE(ABORT,'private-marker'); END",
        )
        .await?;
    let error = service.refresh(&original.refresh, CLI).await.err().unwrap();
    assert_eq!(error, LoginError::Unavailable);
    assert!(!format!("{error:?} {error}").contains("private-marker"));
    service.check_access(&original.access, CLI).await.unwrap();
    service.db().execute("DROP TRIGGER fail_rotation").await?;
    let second = service.refresh(&original.refresh, CLI).await.unwrap();
    let third = service.refresh(&second.refresh, CLI).await.unwrap();
    let other = issue(&mut service, WEB).await;
    // A replay with an unrelated binding can only revoke the token's original family.
    assert!(matches!(
        service.refresh(&original.refresh, WEB).await,
        Err(LoginError::Denied)
    ));
    assert!(matches!(
        service.check_access(&third.access, CLI).await,
        Err(LoginError::Denied)
    ));
    service.check_access(&other.access, WEB).await.unwrap();
    let reasons: Vec<String> = sqlx::query_scalar("SELECT reason FROM device_audit ORDER BY rowid")
        .fetch_all(service.db())
        .await?;
    assert!(reasons == ["issued", "rotated", "rotated", "issued", "refresh_reused"]);
    service.close().await.unwrap();
    let bytes = fs::read(root.0.join("yiwocode.sqlite3")).unwrap();
    for pair in [original, second, third, other] {
        for token in [pair.access.0, pair.refresh.0] {
            assert!(!bytes.windows(token.len()).any(|w| w == token.as_slice()));
        }
    }
    Ok(())
}

#[tokio::test(flavor = "current_thread")]
async fn device_concurrent_refresh_commits_one_rotation_then_revokes_the_winner() -> sqlx::Result<()>
{
    use crate::application::login::device::DeviceStore;
    use sqlx::Connection;
    let root = Root::new("device-race");
    let mut service = root.open().await;
    service.seed("$argon2id$fixture").await?;
    let a = issue(&mut service, CLI).await;
    let b = issue(&mut service, WEB).await;
    let db = SqliteConnection::connect_with(
        &sqlx::sqlite::SqliteConnectOptions::new().filename(root.0.join("yiwocode.sqlite3")),
    )
    .await?;
    let mut rival = Store::new(db, None, None, None);
    let (one, two) = tokio::join!(
        service.flow.store.rotate(&a.refresh, CLI, &|| Ok(1000)),
        rival.rotate(&a.refresh, CLI, &|| Ok(1000))
    );
    rival.0.close().await?;
    let winner = match (one, two) {
        (Ok(pair), Err(Failure::Denied(_))) | (Err(Failure::Denied(_)), Ok(pair)) => pair,
        _ => panic!("expected exactly one rotation and one replay denial"),
    };
    assert!(matches!(
        service.check_access(&winner.access, CLI).await,
        Err(LoginError::Denied)
    ));
    assert!(matches!(
        service.refresh(&winner.refresh, CLI).await,
        Err(LoginError::Denied)
    ));
    service.refresh(&b.refresh, WEB).await.unwrap();
    let state: (i64, i64, i64) = sqlx::query_as(
        "SELECT count(*),sum(revoked_at IS NOT NULL),
        (SELECT count(*) FROM device_audit WHERE reason='refresh_reused') FROM device_families",
    )
    .fetch_one(service.db())
    .await?;
    assert_eq!(state, (2, 1, 1));
    service.close().await.unwrap();
    Ok(())
}

#[tokio::test(flavor = "current_thread")]
async fn device_rotation_stops_in_flight_step_up_and_replay_blocks_proof_use() -> sqlx::Result<()> {
    use crate::application::login::step_up::StepUpStore;
    let root = Root::new("device-step-up");
    let mut service = root.open().await;
    service.seed("$argon2id$fixture").await?;
    let pair = issue(&mut service, CLI).await;
    let session = service.check_access(&pair.access, CLI).await.unwrap();
    let purpose = Purpose::Password;
    let reserved = service
        .flow
        .store
        .reserve(NAME, PEER, CLI, Some(purpose), &|| Ok(1000))
        .await
        .unwrap();
    let rotated = service.refresh(&pair.refresh, CLI).await.unwrap();
    assert!(matches!(
        service
            .flow
            .store
            .issue(&session, &reserved, purpose, true, None, &|| Ok(1000))
            .await,
        Err(Failure::Denied(_))
    ));
    let fresh = service.check_access(&rotated.access, CLI).await.unwrap();
    let proof = service
        .flow
        .reauthenticate(&fresh, CLI, PEER, purpose, None, |_| async { Ok(true) })
        .await
        .unwrap();
    service
        .flow
        .store
        .inspect(&fresh, &proof, &|| Ok(1000))
        .await
        .unwrap();
    assert!(matches!(
        service.refresh(&pair.refresh, CLI).await,
        Err(LoginError::Denied)
    ));
    assert!(matches!(
        service
            .flow
            .store
            .inspect(&fresh, &proof, &|| Ok(1000))
            .await,
        Err(Failure::Denied(_))
    ));
    service.close().await.unwrap();
    Ok(())
}

async fn ephemeral(
    service: &mut PasswordService,
    session: &PasswordSession,
) -> (RecentAuth, Enrollment, Zeroizing<String>) {
    let setup = service
        .flow
        .reauthenticate(session, CLI, PEER, Purpose::MfaEnroll, None, |_| async {
            Ok(true)
        })
        .await
        .unwrap();
    let mut pending = service.enroll(session, CLI, &setup).await.unwrap();
    let uri = pending.take_uri().unwrap();
    let seed = uri
        .split_once("?secret=")
        .unwrap()
        .1
        .split('&')
        .next()
        .unwrap();
    let totp = totp_rs::Builder::new()
        .with_secret(totp_rs::Secret::try_from_base32(seed).unwrap())
        .build()
        .unwrap();
    let unused = service
        .flow
        .reauthenticate(session, CLI, PEER, Purpose::MfaEnroll, None, |_| async {
            Ok(true)
        })
        .await
        .unwrap();
    (
        unused,
        pending,
        Zeroizing::new(totp.generate(1000).to_string()),
    )
}

#[tokio::test(flavor = "current_thread")]
async fn device_reopen_keeps_tokens_but_rejects_old_proof_and_pending_enrollment()
-> sqlx::Result<()> {
    let root = Root::new("device-reopen");
    let open = || PasswordService::open_with_mfa(&root.0, Exposure::Local, Zeroizing::new([9; 32]));
    let mut service = open().await.unwrap();
    service.at(1000);
    service.seed("$argon2id$fixture").await?;
    let a = issue(&mut service, CLI).await;
    let b = issue(&mut service, CLI).await;
    let first = service.check_access(&a.access, CLI).await.unwrap();
    let second = service.check_access(&b.access, CLI).await.unwrap();
    let (proof, _, _) = ephemeral(&mut service, &first).await;
    let (_, pending, code) = ephemeral(&mut service, &second).await;
    service.close().await.unwrap();
    let mut service = open().await.unwrap();
    service.at(1000);
    let first = service.check_access(&a.access, CLI).await.unwrap();
    let second = service.check_access(&b.access, CLI).await.unwrap();
    let refused_proof = matches!(
        service.enroll(&first, CLI, &proof).await,
        Err(LoginError::Denied)
    );
    let refused_setup = matches!(
        service
            .verify_enrollment(&second, CLI, PEER, &pending, code)
            .await,
        Err(LoginError::Denied)
    );
    assert!(
        refused_proof && refused_setup,
        "proof refused={refused_proof}, pending enrollment refused={refused_setup}"
    );
    service.refresh(&a.refresh, CLI).await.unwrap();
    service.refresh(&b.refresh, CLI).await.unwrap();
    service.close().await.unwrap();
    Ok(())
}

#[tokio::test(flavor = "current_thread")]
async fn device_rotation_invalidates_ephemeral_proofs_and_challenges() -> sqlx::Result<()> {
    let root = Root::new("device-generation");
    let mut service =
        PasswordService::open_with_mfa(&root.0, Exposure::Local, Zeroizing::new([9; 32]))
            .await
            .unwrap();
    service.at(1000);
    service.seed("$argon2id$fixture").await?;
    let pair = issue(&mut service, CLI).await;
    let login = service.check_access(&pair.access, CLI).await.unwrap();
    let (proof, pending, code) = ephemeral(&mut service, &login).await;
    let next = service.refresh(&pair.refresh, CLI).await.unwrap();
    let fresh = service.check_access(&next.access, CLI).await.unwrap();
    assert!(matches!(
        service
            .verify_enrollment(&fresh, CLI, PEER, &pending, code)
            .await,
        Err(LoginError::Denied)
    ));
    assert!(matches!(
        service.enroll(&fresh, CLI, &proof).await,
        Err(LoginError::Denied)
    ));
    let (_, pending, code) = ephemeral(&mut service, &fresh).await;
    let same = service.check_access(&next.access, CLI).await.unwrap();
    service
        .verify_enrollment(&same, CLI, PEER, &pending, code)
        .await
        .unwrap();
    assert!(matches!(
        service.refresh(&next.refresh, CLI).await,
        Err(LoginError::Denied)
    ));
    service.close().await.unwrap();
    Ok(())
}

#[tokio::test(flavor = "current_thread")]
async fn renewal_reclaims_obsolete_versions_without_removing_other_devices() -> sqlx::Result<()> {
    let root = Root::new("obsolete-devices");
    let mut service = root.open().await;
    service.seed("$argon2id$fixture").await?;
    let old = issue(&mut service, CLI).await;
    service
        .db()
        .execute("UPDATE users SET credential_version=2")
        .await?;
    let fresh = issue(&mut service, WEB).await;
    let revoked: i64 =
        sqlx::query_scalar("SELECT revoked_at FROM device_families WHERE credential_version=1")
            .fetch_one(service.db())
            .await?;
    assert_eq!(revoked, 1000);
    service.at(1000 + 31 * 86400);
    issue(&mut service, CLI).await;
    let n: i64 = sqlx::query_scalar("SELECT count(*) FROM device_tokens")
        .fetch_one(service.db())
        .await?;
    assert_eq!(n, 2);
    assert!(service.refresh(&old.refresh, CLI).await.is_err());
    service.refresh(&fresh.refresh, WEB).await.unwrap();
    service.close().await.unwrap();
    Ok(())
}
