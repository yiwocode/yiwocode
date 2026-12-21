//! A disposable Linux worker and a credential-free counting peer.
#[cfg(not(target_os = "linux"))]
fn main() {}

#[cfg(target_os = "linux")]
fn main() {
    linux::run();
}

#[cfg(target_os = "linux")]
mod linux {
    use serde_json::{Value, json};
    use std::{
        env, fs,
        io::Write,
        num::NonZeroU64,
        process::{Command, Stdio},
        thread,
        time::{Duration, Instant},
    };
    use yiwocode_server::{
        AcpAccess, AcpError, AcpEvent, AcpLauncher,
        worker::{AcpLaunchError, OwnedTree, Stop},
    };

    const MARK: &str = "synthetic-private-policy";
    const POLL: Duration = Duration::from_millis(2);

    fn clean(bytes: &[u8]) {
        assert!(!bytes.windows(MARK.len()).any(|b| b == MARK.as_bytes()));
    }

    fn peer() {
        fs::OpenOptions::new()
            .append(true)
            .open("count")
            .unwrap()
            .write_all(b"1")
            .unwrap();
        assert!(env::vars_os().next().is_none());
        eprint!("{MARK}");
        println!(
            "{}",
            json!({"jsonrpc":"2.0","id":3,"method":"terminal/create",
                              "params":{"command":MARK}})
        );
    }

    fn owner() {
        let exe = env::current_exe().unwrap();
        let root = env::current_dir().unwrap();
        let spec = AcpLauncher {
            program: exe.to_str().unwrap(),
            argv: &["--peer"],
            cwd: root.to_str().unwrap(),
            environment: "empty",
        };
        let access = AcpAccess {
            scope: "fixture",
            control: true,
            session: None,
            features: Default::default(),
        };
        let launch = |requested, rights| {
            OwnedTree::launch_acp(NonZeroU64::MIN, spec, requested, Default::default(), rights)
        };
        let alias = root.join(MARK);
        std::os::unix::fs::symlink(&exe, &alias).unwrap();
        for (request, rights) in [
            (
                AcpLauncher {
                    program: MARK,
                    ..spec
                },
                access,
            ),
            (
                AcpLauncher {
                    program: alias.to_str().unwrap(),
                    ..spec
                },
                access,
            ),
            (AcpLauncher { cwd: MARK, ..spec }, access),
            (
                AcpLauncher {
                    environment: MARK,
                    ..spec
                },
                access,
            ),
            (
                AcpLauncher {
                    argv: &["--peer", MARK],
                    ..spec
                },
                access,
            ),
            (
                spec,
                AcpAccess {
                    control: false,
                    ..access
                },
            ),
        ] {
            let Err(e @ AcpLaunchError::Policy(AcpError::Denied)) = launch(request, rights) else {
                panic!("expected policy denial");
            };
            clean(format!("{e} {e:?}").as_bytes());
            assert!(fs::read("count").unwrap().is_empty());
        }

        let unknown = AcpLauncher {
            environment: MARK,
            ..spec
        };
        assert!(matches!(
            OwnedTree::launch_acp(
                NonZeroU64::MIN,
                unknown,
                unknown,
                Default::default(),
                access
            ),
            Err(AcpLaunchError::Policy(AcpError::Denied))
        ));
        assert!(fs::read("count").unwrap().is_empty());
        let (mut tree, mut adapter) = launch(spec, access).unwrap();
        adapter.initialize(access).unwrap();
        let end = Instant::now() + Duration::from_secs(5);
        let mut frame = Vec::new();
        while !frame.ends_with(b"\n") || tree.diagnostic_bytes() < MARK.len() as u64 {
            let mut buf = [0; 256];
            let n = tree.poll(&mut buf).unwrap();
            frame.extend_from_slice(&buf[..n]);
            assert!(frame.len() <= 512 && Instant::now() < end);
            thread::sleep(POLL);
        }
        let generation = tree.generation().get();
        let Some(AcpEvent::Reply(reply)) = adapter.receive(generation, access, &frame).unwrap()
        else {
            panic!("expected terminal denial");
        };
        clean(&reply);
        let response: Value = serde_json::from_slice(&reply).unwrap();
        assert_eq!(response["error"]["code"], -32601);
        let mut callback: Value = serde_json::from_slice(&frame).unwrap();
        callback["id"] = json!(4);
        let stale = format!("{callback}\n");
        let Err(e @ AcpError::State) = adapter.receive(generation + 1, access, stale.as_bytes())
        else {
            panic!("expected generation denial");
        };
        clean(format!("{e} {e:?}").as_bytes());
        let Stop::Reaped {
            leader,
            descendants: 0,
            forced: false,
        } = tree.stop(Duration::from_secs(1)).unwrap()
        else {
            panic!("cleanup failed")
        };
        assert!(leader.success());
        assert_eq!(fs::read("count").unwrap(), b"1");
    }

    pub fn run() {
        match env::args().nth(1).as_deref() {
            Some("--peer") => return peer(),
            Some("--owner") => return owner(),
            _ => {}
        }
        let base = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../build/tmp");
        fs::create_dir_all(&base).unwrap();
        let root = base.join(format!("policy-{}", std::process::id()));
        fs::create_dir(&root).unwrap();
        fs::write(root.join("count"), []).unwrap();
        let mut child = Command::new(env::current_exe().unwrap())
            .env_clear()
            .env("PATH", MARK)
            .env("HOME", MARK)
            .env("YIWO_FIXTURE", MARK)
            .arg("--owner")
            .current_dir(&root)
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap();
        let end = Instant::now() + Duration::from_secs(10);
        while child.try_wait().unwrap().is_none() {
            if Instant::now() >= end {
                let _ = child.kill();
                break;
            }
            thread::sleep(POLL);
        }
        let result = child.wait_with_output().unwrap();
        fs::remove_dir_all(root).unwrap();
        clean(&result.stdout);
        clean(&result.stderr);
        assert!(result.status.success(), "policy worker failed");
        println!(
            "execution policy passed, seven denied launches, one invocation, terminal and stale callbacks denied"
        );
    }
}
