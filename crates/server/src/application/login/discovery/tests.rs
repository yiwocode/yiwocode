//! These disposable executable peers have no credentials or descendants.
//! Fixed exit codes stand in for the version and login transcripts.
use super::*;
use std::{
    env,
    process::{Child, Command, Stdio},
};
use tokio::sync::Barrier;

const SCENARIO: &str = "YIWO_TEST_DISCOVERY_PEER";

#[test]
fn executable_peer() {
    let Ok(mode) = env::var(SCENARIO) else { return };
    assert!(env::var_os("HOME").is_none());
    assert!(env::var_os("YIWO_FIXTURE_SECRET").is_none());
    std::process::exit(match mode.as_str() {
        "old" => 20,
        "out" => 21,
        "ok" => 22,
        _ => panic!("unexpected scenario"),
    });
}

struct Peer(Child);

impl Drop for Peer {
    fn drop(&mut self) {
        if self.0.try_wait().unwrap().is_none() {
            self.0.kill().unwrap();
            self.0.wait().unwrap();
        }
    }
}

async fn executable(target: &Target, gate: &Barrier) -> Report {
    let binary = env::current_exe().unwrap();
    if target.id == "absent" {
        let absent = binary.with_extension("absent-test-peer");
        assert!(!absent.try_exists().unwrap());
        gate.wait().await;
        return target.report(Some(Blocked::Executable));
    }
    let mut peer = Peer(
        Command::new(binary)
            .env_clear()
            .env(SCENARIO, &target.id)
            .args([
                "--exact",
                "application::login::discovery::tests::executable_peer",
            ])
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .unwrap(),
    );
    gate.wait().await;
    while peer.0.try_wait().unwrap().is_none() {
        tokio::time::sleep(Duration::from_millis(2)).await;
    }
    target.report(match peer.0.wait().unwrap().code() {
        Some(20) => Some(Blocked::Version),
        Some(21) => Some(Blocked::Login),
        Some(22) => None,
        _ => panic!("unexpected fixture exit"),
    })
}

fn mixed() -> Plan {
    Plan(
        [
            ("absent", Fixture::MissingExecutable),
            ("old", Fixture::Incompatible),
            ("out", Fixture::MissingLogin),
            ("ok", Fixture::Ready),
        ]
        .into_iter()
        .map(|(id, fixture)| Target {
            id: id.into(),
            revision: 1,
            profile: Profile::RpiFixture(fixture),
            model: "model-a",
        })
        .collect(),
    )
}

#[tokio::test(flavor = "current_thread")]
async fn discovery_executable_fixtures_overlap_and_match_offline_reports() {
    let plan = mixed();
    let gate = Barrier::new(4);
    let observed = plan
        .run(async |target| executable(target, &gate).await)
        .await;
    let released = plan.release(mixed(), observed).unwrap();
    for (peer, offline) in released.iter().zip(plan.probe().await) {
        assert_eq!(peer.blocked, offline.blocked);
        assert_eq!(peer.version, offline.version);
        assert_eq!(peer.login, offline.login);
        assert_eq!(peer.model, offline.model);
        assert_eq!(peer.account, offline.account);
        assert_eq!(peer.remaining, offline.remaining);
    }
    assert_eq!(released[0].version, None);
    assert_eq!(released[1].login, Login::Unknown);
    assert_eq!(released[2].account, None);
    assert_eq!(released[3].remaining, Some(5));
}

#[tokio::test(flavor = "current_thread")]
async fn discovery_timeout_releases_capacity_and_stale_results_are_discarded() {
    let mut plan = mixed();
    let mut stalled = plan.0[0].clone();
    stalled.profile = Profile::RpiFixture(Fixture::Unresponsive);
    for i in 0..4 {
        stalled.id = format!("slow-{i}");
        plan.0.insert(0, stalled.clone());
    }
    let reports = timeout(Duration::from_secs(3), plan.probe()).await.unwrap();
    assert!(
        reports[..4]
            .iter()
            .all(|r| r.blocked == Some(Blocked::Timeout))
    );
    assert_eq!(reports[7].model, Some("model-a"));
    let mut changed = Plan(plan.0.clone());
    changed.0[7].revision += 1;
    assert!(matches!(
        plan.release(changed, reports),
        Err(Error::Conflict)
    ));
}
