//! Only run Git built-ins over a private snapshot, without the host's Git
//! configuration, repository programs, inherited descriptors for I/O or prompts.
use super::{Budget, invalid, io};
use std::{
    io::Read,
    path::{Path, PathBuf},
    process::{Command, Stdio},
    thread,
    time::Duration,
};

fn program() -> io::Result<PathBuf> {
    #[cfg(unix)]
    let candidates = [
        "/usr/bin/git",
        "/usr/local/bin/git",
        "/opt/homebrew/bin/git",
    ]
    .map(PathBuf::from);
    #[cfg(windows)]
    let candidates =
        [
            PathBuf::from(std::env::var_os("ProgramFiles").ok_or(io::ErrorKind::Unsupported)?)
                .join("Git/cmd/git.exe"),
        ];
    candidates
        .into_iter()
        .find(|p| p.is_absolute() && p.is_file())
        .ok_or_else(|| io::ErrorKind::Unsupported.into())
}

pub(super) fn run(
    root: &Path,
    args: &[&str],
    no_index: bool,
    budget: Budget<'_>,
) -> io::Result<Vec<u8>> {
    const LIMIT: u64 = 1024 * 1024;
    budget.check()?;
    let mut command = Command::new(program()?);
    command
        .current_dir(root)
        .env_clear()
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .env(
            "GIT_CONFIG_GLOBAL",
            if cfg!(windows) { "NUL" } else { "/dev/null" },
        )
        .env("GIT_ATTR_NOSYSTEM", "1")
        .env("GIT_TERMINAL_PROMPT", "0")
        .env("GIT_OPTIONAL_LOCKS", "0")
        .env("GIT_NO_LAZY_FETCH", "1")
        .env("GIT_NO_REPLACE_OBJECTS", "1")
        .env("LC_ALL", "C")
        .args([
            "--no-pager",
            "--literal-pathspecs",
            "--git-dir=.git",
            "--work-tree=.",
            "-c",
            "core.fsmonitor=false",
            "-c",
            "core.hooksPath=.git/no-hooks",
            "-c",
            "core.untrackedCache=false",
            "-c",
            "maintenance.auto=false",
            "-c",
            "gc.auto=0",
        ])
        .args(args)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null());
    #[cfg(windows)]
    if let Some(dir) = std::env::var_os("SystemRoot") {
        command.env("SystemRoot", dir);
    }
    let mut child = command.spawn()?;
    // Reap a cancelled child before leaving the scope. The scope joins its
    // stdout reader even on an early return, while we still hold the permit.
    thread::scope(|scope| {
        let result = (|| {
            let stdout = child.stdout.take().ok_or_else(invalid)?;
            let reader = thread::Builder::new().spawn_scoped(scope, move || {
                let mut bytes = Vec::new();
                stdout.take(LIMIT + 1).read_to_end(&mut bytes)?;
                if bytes.len() as u64 > LIMIT {
                    return Err(invalid());
                }
                Ok(bytes)
            })?;
            let status = loop {
                budget.check()?;
                if let Some(status) = child.try_wait()? {
                    break status;
                }
                thread::sleep(Duration::from_millis(2));
            };
            let bytes = reader.join().map_err(|_| invalid())??;
            if status.success() || no_index && status.code() == Some(1) {
                Ok(bytes)
            } else {
                Err(invalid())
            }
        })();
        if result.is_err() {
            let _ = child.kill();
            child.wait()?;
        }
        result
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{cell::Cell, time::Instant};

    #[test]
    fn cancellation_after_spawn_stops_the_reader_and_child() -> io::Result<()> {
        let binary = std::env::current_exe()?;
        let root = binary.parent().ok_or_else(invalid)?;
        let checks = Cell::new(0);
        let budget = Budget {
            start: Instant::now(),
            cancelled: &|| {
                checks.set(checks.get() + 1);
                checks.get() > 1
            },
        };
        let error = run(root, &["--version"], false, budget).unwrap_err();
        assert_eq!(error.kind(), io::ErrorKind::Interrupted);
        assert_eq!(checks.get(), 2);
        Ok(())
    }
}
