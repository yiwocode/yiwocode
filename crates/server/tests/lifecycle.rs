//! Each owner runs in a disposable session, with a sibling outside its scope.
#![cfg(target_os = "linux")]

use rustix::process::{self, Pid, WaitOptions};
use std::{
    env, fs,
    io::{self, Read, Write},
    process::{Command, Stdio},
    thread,
    time::{Duration, Instant},
};
use yiwocode_server::worker::{OwnedTree, Stop, WorkerError};

const POLL: Duration = Duration::from_millis(2);

fn fixture(name: &str) -> Command {
    let mut cmd = Command::new(env::current_exe().unwrap());
    cmd.env_clear()
        .args(["--exact", name, "--nocapture"])
        .env("YIWOCODE_LIFECYCLE_FIXTURE", "1");
    cmd
}

fn inside() -> bool {
    env::var_os("YIWOCODE_LIFECYCLE_FIXTURE").is_some()
}

#[test]
fn descendant() {
    if !inside() {
        return;
    }
    if env::var_os("ESCAPE").is_some() {
        process::setsid().unwrap();
    }
    fs::write("ready", std::process::id().to_string()).unwrap();
    let end = Instant::now() + Duration::from_secs(8);
    while !std::path::Path::new("done").exists() && Instant::now() < end {
        thread::sleep(POLL);
    }
}

#[test]
fn leader() {
    if !inside() {
        return;
    }
    assert!(env::var_os("HOME").is_none());
    let mode = env::var("MODE").unwrap();
    let mut cmd = fixture("descendant");
    if mode == "escape" {
        cmd.env("ESCAPE", "1");
    }
    let mut child = cmd
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .unwrap();
    let end = Instant::now() + Duration::from_secs(6);
    while !std::path::Path::new("ready").exists() {
        assert!(Instant::now() < end);
        thread::sleep(POLL);
    }
    io::stderr().write_all(&[b'x'; 131072]).unwrap();
    println!("online");
    if matches!(mode.as_str(), "stuck" | "drop") {
        thread::sleep(Duration::from_secs(5));
    } else if mode != "natural" {
        io::stdin().read_exact(&mut [0; 1]).unwrap_err();
    }
    if mode == "clean" {
        fs::write("done", []).unwrap();
        assert!(child.wait().unwrap().success());
    } else {
        // Leave the child for the dedicated subreaper.
        drop(child);
    }
}

#[test]
fn owner() {
    if !inside() {
        return;
    }
    let mode = env::var("MODE").unwrap();
    let exe = env::current_exe().unwrap();
    let root = env::current_dir().unwrap();
    let mut tree = OwnedTree::launch(
        &exe,
        &["--exact", "leader", "--nocapture"],
        &root,
        &[("YIWOCODE_LIFECYCLE_FIXTURE", "1"), ("MODE", &mode)],
        7.try_into().unwrap(),
    )
    .unwrap();
    assert_eq!(tree.generation().get(), 7);
    let end = Instant::now() + Duration::from_secs(4);
    let mut output = Vec::new();
    while !output.windows(6).any(|s| s == b"online") || tree.diagnostic_bytes() < 131072 {
        let mut buf = [0; 128];
        let len = tree.poll(&mut buf).unwrap();
        output.extend_from_slice(&buf[..len]);
        assert!(Instant::now() < end && output.len() < 8192);
        thread::sleep(POLL);
    }
    assert!(tree.diagnostic_bytes() >= 131072);
    let pid = Pid::from_raw(fs::read_to_string("ready").unwrap().parse().unwrap()).unwrap();
    let start = Instant::now();
    if mode == "drop" {
        drop(tree);
        assert!(matches!(
            process::waitpid(Some(pid), WaitOptions::NOHANG),
            Err(rustix::io::Errno::CHILD)
        ));
        assert!(!std::path::Path::new(&format!("/proc/{}", pid.as_raw_nonzero())).exists());
        println!("mode=drop no children");
        return;
    }
    let report = tree.stop(Duration::from_millis(120)).unwrap();
    if mode == "escape" {
        assert_eq!(report, Stop::Incomplete);
        fs::write("done", []).unwrap();
        let limit = Instant::now() + Duration::from_secs(2);
        loop {
            if let Some((_, status)) = process::waitpid(Some(pid), WaitOptions::NOHANG).unwrap() {
                assert_eq!(status.exit_status(), Some(0));
                break;
            }
            assert!(Instant::now() < limit);
            thread::sleep(POLL);
        }
    } else {
        let Stop::Reaped {
            leader,
            descendants,
            forced,
        } = report
        else {
            panic!("incomplete tree")
        };
        assert_eq!(leader.success(), mode != "stuck");
        assert_eq!(forced, mode != "clean");
        assert_eq!(descendants, usize::from(mode != "clean"));
        assert!(!std::path::Path::new(&format!("/proc/{}", pid.as_raw_nonzero())).exists());
        if mode == "stuck" {
            assert!(start.elapsed() >= Duration::from_millis(120));
        }
    }
    println!("mode={mode} result={report:?} wall={:?}", start.elapsed());
}

#[test]
fn owned_tree() {
    let base = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../build/tmp");
    fs::create_dir_all(&base).unwrap();
    let mut control = Command::new(env::current_exe().unwrap())
        .env_clear()
        .args(["--exact", "control"])
        .env("YIWOCODE_LIFECYCLE_FIXTURE", "1")
        .stdin(Stdio::piped())
        .stdout(Stdio::null())
        .spawn()
        .unwrap();
    let launch = |exe: &std::path::Path| {
        OwnedTree::launch(
            exe,
            &["--exact", "control"],
            &base,
            &[],
            7.try_into().unwrap(),
        )
    };
    assert!(
        matches!(launch(&base.join("missing-program")),Err(WorkerError::Launch(e)) if e.kind()==io::ErrorKind::NotFound)
    );
    assert!(matches!(
        launch(&env::current_exe().unwrap()),
        Err(WorkerError::Invalid)
    ));
    assert!(control.try_wait().unwrap().is_none());
    for mode in ["clean", "stuck", "natural", "escape", "drop"] {
        let root = base.join(format!("lifecycle-{}-{mode}", std::process::id()));
        fs::create_dir(&root).unwrap();
        let status = fixture("owner")
            .env("MODE", mode)
            .current_dir(&root)
            .output()
            .unwrap();
        fs::remove_dir_all(root).unwrap();
        assert!(status.status.success(), "{:?}", status);
        let output = String::from_utf8(status.stdout).unwrap();
        println!(
            "{}",
            output
                .lines()
                .find(|line| line.starts_with("mode="))
                .unwrap()
        );
        assert!(control.try_wait().unwrap().is_none());
    }
    drop(control.stdin.take());
    assert!(control.wait().unwrap().success());
}

#[test]
fn control() {
    if inside() {
        assert_eq!(io::stdin().read(&mut [0; 1]).unwrap(), 0);
    }
}
