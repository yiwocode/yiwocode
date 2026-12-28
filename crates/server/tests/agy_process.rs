//! Only a dedicated AGY worker can own descendants that start new sessions.
#![cfg(target_os = "linux")]
use rustix::process::{Pid, Signal, kill_process};
use std::{
    fs,
    io::{BufRead, BufReader},
    os::unix::fs::PermissionsExt,
    path::Path,
    process::{Command, Stdio},
};

#[test]
fn agy_worker_reaps_separate_sessions_before_exit() {
    let dir = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../build/tmp")
        .join(format!("agy-worker-{}", std::process::id()));
    fs::create_dir_all(dir.parent().unwrap()).unwrap();
    fs::create_dir(&dir).unwrap();
    let program = dir.join("agy");
    fs::write(
        &program,
        r#"#!/bin/sh
case " $* " in
  *" --mode plan "*) ;;
  *) exit 2 ;;
esac
trap 'exit 1' INT
setsid sh -c 'echo $$; exec sleep 5' &
read -r line
exit 0
"#,
    )
    .unwrap();
    fs::set_permissions(&program, fs::Permissions::from_mode(0o700)).unwrap();
    for (signal, code) in [(None, 0), (Some(Signal::INT), 1), (Some(Signal::TERM), 2)] {
        let mut worker = Command::new(env!("CARGO_BIN_EXE_yiwocoded"))
            .env_clear()
            .env("YIWOCODE_AGY_WORKER_MODE", "plan")
            .env(
                "PATH",
                std::env::join_paths([dir.as_path(), Path::new("/usr/bin"), Path::new("/bin")])
                    .unwrap(),
            )
            .args([
                "--internal-agy-worker",
                &std::process::id().to_string(),
                "-",
            ])
            .current_dir(&dir)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .spawn()
            .unwrap();
        let mut line = String::new();
        BufReader::new(worker.stdout.take().unwrap())
            .read_line(&mut line)
            .unwrap();
        let descendant = line.trim().parse::<u32>().unwrap();
        if let Some(signal) = signal {
            kill_process(Pid::from_child(&worker), signal).unwrap();
        } else {
            worker.stdin.take();
        }
        let status = worker
            .try_wait()
            .unwrap()
            .or_else(|| {
                for _ in 0..200 {
                    std::thread::sleep(std::time::Duration::from_millis(10));
                    if let Some(status) = worker.try_wait().unwrap() {
                        return Some(status);
                    }
                }
                None
            })
            .expect("worker did not stop");
        assert_eq!(status.code(), Some(code));
        assert!(!Path::new(&format!("/proc/{descendant}")).exists());
    }
    fs::remove_dir_all(dir).unwrap();
}
