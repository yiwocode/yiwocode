//! A decision may hold the dispatch lock. Only read-only checks run on
//! blocking workers. A late result must never deliver a native decision.
use super::{Duration, Error, Result, timeout};
use tokio::sync::Semaphore;

pub(super) async fn read<T: Send + 'static>(
    work: impl FnOnce() -> Result<T> + Send + 'static,
) -> Result<T> {
    static SLOTS: Semaphore = Semaphore::const_new(8);
    bounded(&SLOTS, Duration::from_secs(1), work).await
}

async fn bounded<T: Send + 'static>(
    slots: &'static Semaphore,
    limit: Duration,
    work: impl FnOnce() -> Result<T> + Send + 'static,
) -> Result<T> {
    let slot = slots.try_acquire().map_err(|_| Error::Busy)?;
    // Dropping a JoinHandle cannot cancel a blocked filesystem call.
    let worker = tokio::task::spawn_blocking(move || {
        let _slot = slot;
        work()
    });
    timeout(limit, worker).await??
}

#[tokio::test]
async fn claude_slow_check_cannot_release_capacity_or_authorize_late() {
    static SLOTS: Semaphore = Semaphore::const_new(2);
    let (release, held) = std::sync::mpsc::channel();
    let mut delivered = false;
    let result = bounded(&SLOTS, Duration::from_millis(25), move || {
        held.recv_timeout(Duration::from_secs(3))
            .map_err(|_| Error::Identity)
    })
    .await
    .map(|()| delivered = true);
    assert!(matches!(result, Err(Error::Timeout(_))));
    assert_eq!(SLOTS.available_permits(), 1);
    bounded(&SLOTS, Duration::from_secs(1), || Ok(()))
        .await
        .unwrap();
    let other = SLOTS.try_acquire().unwrap();
    assert!(matches!(
        bounded(&SLOTS, Duration::from_secs(1), || Ok(())).await,
        Err(Error::Busy)
    ));
    release.send(()).unwrap();
    drop(other);
    let _all = timeout(Duration::from_secs(1), SLOTS.acquire_many(2))
        .await
        .unwrap()
        .unwrap();
    assert!(!delivered);
}
