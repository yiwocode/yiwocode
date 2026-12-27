//! Disposable subprocess workspace. Construct and release only in the
//! blocking worker that holds custody through process group cleanup.
use crate::infrastructure::roots::identity_at;
use std::{io::Write, path::PathBuf};

pub(super) struct Directory {
    path: PathBuf,
    identity: String,
}
impl Drop for Directory {
    fn drop(&mut self) {
        // The native sandbox may leave placeholders even without Bash.
        // Only the freshly created, service-private directory belongs to us.
        // Never follow a replacement root or clean the actual workspace.
        let removed = self.path.symlink_metadata().is_ok_and(|m| m.is_dir())
            && identity_at(&self.path).is_ok_and(|id| id == self.identity)
            && std::fs::remove_dir_all(&self.path).is_ok();
        if !removed {
            cleanup_warning();
        }
    }
}

fn cleanup_warning() {
    let _ = writeln!(
        std::io::stderr().lock(),
        "Native scratch directory cleanup could not be verified"
    );
}

impl Directory {
    pub(super) fn fresh(path: PathBuf) -> std::io::Result<Self> {
        let mut builder = std::fs::DirBuilder::new();
        #[cfg(unix)]
        {
            use std::os::unix::fs::DirBuilderExt;
            builder.mode(0o700);
        }
        builder.create(&path)?;
        let identity = identity_at(&path).inspect_err(|_| cleanup_warning())?;
        Ok(Self { path, identity })
    }
}

#[test]
fn claude_disposable_timer_cleans_native_placeholders_only_in_the_fresh_directory() {
    let base = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../../build/tmp")
        .join(format!("timer-clean-{}", getrandom::u64().unwrap()));
    std::fs::create_dir_all(&base).unwrap();
    let outside = base.join("kept");
    std::fs::write(&outside, "preserved").unwrap();
    let path = base.join("temp");
    let dir = Directory::fresh(path.clone()).unwrap();
    std::fs::create_dir(path.join(".claude")).unwrap();
    std::fs::write(path.join(".env"), "").unwrap();
    #[cfg(unix)]
    std::os::unix::fs::symlink(&outside, path.join("link")).unwrap();
    assert!(Directory::fresh(path.clone()).is_err());
    drop(dir);
    let cleaned = !path.exists();
    let replaced = base.join("replaced");
    let guard = Directory::fresh(replaced.clone()).unwrap();
    std::fs::rename(&replaced, base.join("moved")).unwrap();
    std::fs::create_dir(&replaced).unwrap();
    drop(guard);
    assert!(replaced.exists());
    let untouched = std::fs::read_to_string(&outside).unwrap() == "preserved";
    std::fs::remove_dir_all(base).unwrap();
    assert!(cleaned && untouched);
}

#[cfg(all(test, unix))]
#[tokio::test]
async fn private_launch_cleans_up_on_cancellation_spawn_and_pipe_errors() {
    use super::{Command, Duration, Error, Owned};
    static SLOT: tokio::sync::Semaphore = tokio::sync::Semaphore::const_new(1);
    let base = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../build/tmp");
    std::fs::create_dir_all(&base).unwrap();
    let scratch = base.join(format!("timer-launch-{}", getrandom::u64().unwrap()));
    for case in ["spawn", "pipes", "cancel"] {
        let mut command = Command::new(if case == "spawn" {
            "/nonexistent-yiwocode-timer"
        } else {
            "/bin/sleep"
        });
        command.env_clear().arg("30").current_dir(&scratch);
        let launch = Owned::launch_private(command, SLOT.try_acquire().unwrap(), None);
        match case {
            "spawn" => assert!(matches!(launch.await, Err(Error::Io(_)))),
            "pipes" => assert!(matches!(launch.await, Err(Error::Pipes))),
            _ => {
                // Drop the launch future before taking custody of the pipes.
                let mut launch = Box::pin(launch);
                std::future::poll_fn(|cx| {
                    let _ = launch.as_mut().poll(cx);
                    std::task::Poll::Ready(())
                })
                .await;
            }
        }
        let _permit = tokio::time::timeout(Duration::from_secs(5), SLOT.acquire())
            .await
            .unwrap()
            .unwrap();
        assert!(!scratch.exists());
    }
}
