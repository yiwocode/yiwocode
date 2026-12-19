//! Crash a disposable Mock service at three controlled durability boundaries.
//! The main file is checkpointed first so the normal WAL safety gate applies.

use super::{
    dispatch::{actor, input, seed},
    *,
};
use crate::{
    MockReceiver,
    application::login::{dispatch::DispatchStore, projects::Error},
    authorization::SessionId,
};
use std::process::Command;

const CHILD: &str = "YIWOCODE_TEST_RESTART_PARENT";

#[tokio::test(flavor = "current_thread")]
async fn restart_child() -> sqlx::Result<()> {
    let Ok(parent) = std::env::var(CHILD) else {
        return Ok(());
    };
    let parent = parent.parse::<u32>().unwrap();
    let case = std::env::var("YIWOCODE_TEST_RESTART_CASE")
        .unwrap()
        .parse::<u8>()
        .unwrap();
    let root = std::mem::ManuallyDrop::new(Root(
        PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("../../build/tmp")
            .join(format!("login-interrupted-{case}-{parent}"))
            .join("private"),
    ));
    let mut service = root.open().await;
    seed(&mut service).await?;
    let login = actor(&mut service, 1).await;
    service.flow.submit(&login, &input("start")).await.unwrap();
    let claim = service.claim_mock(SessionId::from(3)).await.unwrap();
    let mut receiver = MockReceiver::default();
    match case {
        0 => {}
        1 => service
            .flow
            .store
            .attempt(&claim, &|| Ok(1000))
            .await
            .unwrap(),
        2 | 3 => service.deliver_mock(&claim, &mut receiver).await.unwrap(),
        _ => unreachable!(),
    }
    if case == 3 {
        std::process::exit(73 + receiver.calls() as i32);
    }
    let checkpoint: (i64, i64, i64) = sqlx::query_as("PRAGMA wal_checkpoint(TRUNCATE)")
        .fetch_one(service.db())
        .await?;
    assert_eq!(checkpoint, (0, 0, 0));
    if case == 0 {
        service.db().execute("BEGIN IMMEDIATE; INSERT INTO dispatch_attempts SELECT command_id,generation,lower(hex(randomblob(16))),1000 FROM dispatch_claims").await?;
    }
    // No service close, lease release, commit or Rust destructors.
    std::process::exit(73 + receiver.calls() as i32);
}

fn crash(case: u8) -> i32 {
    let mut child = Command::new(std::env::current_exe().unwrap())
        .args(["--exact", "bootstrap::login::tests::restart::restart_child"])
        .env(CHILD, std::process::id().to_string())
        .env("YIWOCODE_TEST_RESTART_CASE", case.to_string())
        .spawn()
        .unwrap();
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(15);
    loop {
        if let Some(status) = child.try_wait().unwrap() {
            return status.code().unwrap();
        }
        if std::time::Instant::now() >= deadline {
            let _ = child.kill();
            let _ = child.wait();
            panic!("Mock fixture timed out");
        }
        std::thread::sleep(std::time::Duration::from_millis(10));
    }
}

#[tokio::test(flavor = "current_thread")]
async fn restart_both_sides_of_attempt() -> sqlx::Result<()> {
    for case in 0..=2u8 {
        let root = Root::new(&format!("interrupted-{case}"));
        let initial = tokio::task::spawn_blocking(move || crash(case))
            .await
            .unwrap()
            - 73;
        assert_eq!(initial, i32::from(case == 2));
        let id = SessionId::from(3);
        let mut receiver = MockReceiver::default();
        for restart in 1..=2 {
            let mut service = root.open().await;
            let login = actor(&mut service, 2).await;
            let receipt = service.flow.lookup(&login, id, "start").await.unwrap();
            if case == 0 && restart == 1 {
                assert_eq!(receipt.state, "queued");
                let claim = service.claim_mock(id).await.unwrap();
                assert_eq!(claim.writer.generation(), 2);
                service.deliver_mock(&claim, &mut receiver).await.unwrap();
            } else {
                assert_eq!(receipt.state, "unknown");
                assert_eq!(receipt.attempt.unwrap().state, "unknown");
                assert!(service.claim_mock(id).await.is_err());
                assert!(service.claim_writer(&login, id).await.is_err());
                assert!(matches!(
                    service.flow.submit(&login, &input("another")).await,
                    Err(Error::Busy)
                ));
                let count: i64 =
                    sqlx::query_scalar("SELECT count(*) FROM events WHERE kind='dispatch.unknown'")
                        .fetch_one(service.db())
                        .await?;
                assert_eq!(count, 1);
            }
            service.close().await.unwrap();
        }
        assert_eq!(receiver.calls(), u64::from(case == 0));
    }
    Ok(())
}

#[tokio::test(flavor = "current_thread")]
async fn restart_stale_claim_cannot_begin_delivery() -> sqlx::Result<()> {
    let root = Root::new("restart-stale");
    let id = SessionId::from(3);
    let mut service = root.open().await;
    seed(&mut service).await?;
    let login = actor(&mut service, 1).await;
    service.flow.submit(&login, &input("start")).await.unwrap();
    let old = service.claim_mock(id).await.unwrap();
    service.close().await.unwrap();
    let mut service = root.open().await;
    let current = service.claim_mock(id).await.unwrap();
    let mut receiver = MockReceiver::default();
    assert!(service.deliver_mock(&old, &mut receiver).await.is_err());
    assert_eq!(receiver.calls(), 0);
    service
        .db()
        .execute("UPDATE device_families SET revoked_at=1000")
        .await?;
    assert!(service.deliver_mock(&current, &mut receiver).await.is_err());
    assert_eq!(receiver.calls(), 0);
    service.close().await.unwrap();
    Ok(())
}

#[tokio::test(flavor = "current_thread")]
async fn restart_preserves_pending_wal() -> sqlx::Result<()> {
    use sqlx::Connection;
    let root = Root::new("interrupted-3");
    assert_eq!(tokio::task::spawn_blocking(|| crash(3)).await.unwrap(), 74);
    let wal = root.0.join("yiwocode.sqlite3-wal");
    let saved = fs::read(&wal).unwrap();
    assert!(!saved.is_empty());
    assert!(PasswordService::open(&root.0).await.is_err());
    assert_eq!(fs::read(&wal).unwrap(), saved);
    // Offline reconciliation on a separate copy of this synthetic fixture.
    // Never checkpoint or remove journals in the quarantined root.
    let copy = Root::new("restart-copy");
    let fresh = copy.open().await;
    fresh.close().await.unwrap();
    let target = copy.0.join("yiwocode.sqlite3");
    fs::copy(root.0.join("yiwocode.sqlite3"), &target).unwrap();
    fs::copy(wal, copy.0.join("yiwocode.sqlite3-wal")).unwrap();
    let mut db = SqliteConnection::connect_with(
        &sqlx::sqlite::SqliteConnectOptions::new().filename(&target),
    )
    .await?;
    let check: (i64, i64, i64) = sqlx::query_as("PRAGMA wal_checkpoint(TRUNCATE)")
        .fetch_one(&mut db)
        .await?;
    assert_eq!(check, (0, 0, 0));
    db.close().await?;
    for _ in 0..2 {
        let mut service = copy.open().await;
        let login = actor(&mut service, 2).await;
        let id = SessionId::from(3);
        assert_eq!(
            service
                .flow
                .lookup(&login, id, "start")
                .await
                .unwrap()
                .state,
            "unknown"
        );
        assert!(service.claim_mock(id).await.is_err());
        service.close().await.unwrap();
    }
    Ok(())
}
