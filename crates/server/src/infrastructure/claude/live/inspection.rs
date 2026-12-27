//! Even with no tools, the 2.1.353 subprocess environment scrub creates
//! project stubs and appends Git excludes at startup. Protect the original
//! checkout (including external Git metadata) without changing resume paths.
//! A registered MCP service may record startup beside its pinned executable.
#[cfg(test)]
use super::{Duration, timeout};
use super::{
    Error, Result,
    mcp::Host,
    supervisor::{Owned, Permit},
};
use std::{
    fs::File,
    path::Path,
    process::{Command, Stdio},
};
use tokio::sync::Semaphore;

fn wrapper(program: &str, native: &Command) -> Command {
    let mut cmd = Command::new(program);
    cmd.env_clear()
        .envs(native.get_envs().filter_map(|(key, val)| Some((key, val?))))
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null());
    cmd
}

fn cwd(cmd: &Command) -> Result<&Path> {
    cmd.get_current_dir()
        .filter(|p| p.is_absolute())
        .ok_or(Error::Identity)
}

fn mounted(native: &Command, writable: Option<&Path>) -> Result<Command> {
    let mut cmd = wrapper("/usr/bin/bwrap", native);
    cmd.env("TMPDIR", "/dev/shm").current_dir("/").args([
        "--die-with-parent",
        "--ro-bind",
        "/",
        "/",
        "--dev",
        "/dev",
        "--tmpfs",
        "/dev/shm",
    ]);
    if let Some(dir) = writable {
        cmd.arg("--bind").arg(dir).arg(dir);
    }
    cmd.arg("--chdir")
        .arg(cwd(native)?)
        .arg("--")
        .arg(native.get_program())
        .args(native.get_args());
    Ok(cmd)
}

// Probe exactly the mount used for this lookup, without credentials or
// a native process. A busy slot waits within the discovery deadline.
async fn mount_available(root: &Path, writable: Option<&Path>) -> Result<bool> {
    static SLOTS: Semaphore = Semaphore::const_new(2);
    let mut probe = Command::new("/usr/bin/true");
    probe.env_clear().current_dir(root);
    let command = mounted(&probe, writable)?;
    let slot = SLOTS.acquire().await.map_err(|_| Error::Busy)?;
    let Ok(child) = Owned::launch(command, slot).await else {
        return Ok(false);
    };
    Ok(child.guard.tool_status().await? == Some(0))
}

// Select before launching Claude. Never retry an uncertain operation.
// util-linux setpriv enforces Landlock in the process and its descendants
// without requiring user namespaces. Only the supervisor creates scratch.
fn restricted(native: &Command, writable: Option<&Path>) -> Result<Command> {
    const WRITES: &str = "write-file,truncate,remove-dir,remove-file,make-char,make-dir,make-reg,make-sock,make-fifo,make-block,make-sym,refer";
    let scratch = std::env::temp_dir().join(format!(
        "yiwo-inspect-{:032x}",
        getrandom::u64().map_err(std::io::Error::other)?
    ));
    if !scratch.is_absolute() {
        return Err(Error::Identity);
    }
    let mut cmd = wrapper("/usr/bin/setpriv", native);
    cmd.current_dir(&scratch)
        .env("TMPDIR", &scratch)
        .args(["--no-new-privs", "--landlock-access"])
        .arg(format!("fs:{WRITES}"))
        .args([
            "--landlock-rule",
            "path-beneath:write-file,truncate:/dev/null",
        ]);
    for dir in [Some(scratch.as_path()), writable].into_iter().flatten() {
        let mut rule = std::ffi::OsString::from(format!("path-beneath:{WRITES}:"));
        rule.push(dir);
        cmd.arg("--landlock-rule").arg(rule);
    }
    cmd.args(["--", "/usr/bin/env", "--chdir"])
        .arg(cwd(native)?)
        .arg(native.get_program())
        .args(native.get_args());
    Ok(cmd)
}

pub(super) async fn launch(
    native: Command,
    permit: Permit,
    writer: Option<File>,
    host: Option<&Host>,
) -> Result<Owned> {
    // Registration checks canonical paths and forbids in-project programs.
    // A service in a parent directory must not make the project writable.
    let root = cwd(&native)?;
    let service = host
        .and_then(Host::directory)
        .filter(|dir| !root.starts_with(dir));
    protected(native, permit, writer, service).await
}

/// Turns without project access still need native history on the host.
/// Never make the workspace writable by mounting an overlapping profile.
pub(super) async fn read_only_project(
    native: Command,
    permit: Permit,
    writer: Option<File>,
) -> Result<Owned> {
    let workspace = cwd(&native)?.to_owned();
    let profile = super::checks::read(move || {
        let dir = super::history::config().ok_or(Error::Identity)?;
        if !dir.is_absolute()
            || !separate(&dir, &workspace)
            || dir.canonicalize()? != dir
            || workspace.canonicalize()? != workspace
            || !dir.metadata()?.is_dir()
        {
            return Err(Error::Identity);
        }
        Ok(dir)
    })
    .await?;
    protected(native, permit, writer, Some(&profile)).await
}

fn separate(profile: &Path, workspace: &Path) -> bool {
    !profile.starts_with(workspace) && !workspace.starts_with(profile)
}

async fn protected(
    native: Command,
    permit: Permit,
    writer: Option<File>,
    writable: Option<&Path>,
) -> Result<Owned> {
    if mount_available(cwd(&native)?, writable).await? {
        Ok(Owned::launch_with_writer(mounted(&native, writable)?, permit, writer).await?)
    } else {
        Ok(Owned::launch_private(restricted(&native, writable)?, permit, writer).await?)
    }
}

#[cfg(test)]
#[tokio::test]
async fn claude_discovery_is_read_only_even_in_a_git_checkout() {
    if !mount_available(Path::new("/"), None).await.unwrap()
        || !Path::new("/usr/bin/bash").is_file()
    {
        return;
    }
    static SLOTS: Semaphore = Semaphore::const_new(1);
    let root = std::env::temp_dir().join(format!("claude-probe-{}", getrandom::u64().unwrap()));
    std::fs::create_dir(&root).unwrap();
    let exclude = root.join(".git/info/exclude");
    std::fs::create_dir_all(exclude.parent().unwrap()).unwrap();
    std::fs::write(&exclude, "original\n").unwrap();
    let mut native = Command::new("/usr/bin/bash");
    native
        .env_clear()
        .current_dir(&root)
        .env("CLAUDE_CODE_SUBPROCESS_ENV_SCRUB", "1")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .args([
            "--noprofile",
            "--norc",
            "-c",
            r#"test "$CLAUDE_CODE_SUBPROCESS_ENV_SCRUB" = 1 || exit 1
read -r line < .git/info/exclude && test "$line" = original || exit 2
if echo stub >> .git/info/exclude; then echo wrote; else echo protected; fi"#,
        ]);
    let result = timeout(
        Duration::from_secs(10),
        super::process::inspect(
            mounted(&native, None).unwrap(),
            SLOTS.try_acquire().unwrap(),
        ),
    )
    .await;
    let bytes = std::fs::read_to_string(exclude).unwrap();
    std::fs::remove_dir_all(root).unwrap();
    let (out, done) = result.unwrap().unwrap();
    drop(done.unwrap());
    assert_eq!(bytes, "original\n");
    assert_eq!(out.as_slice(), b"protected\n");
}

#[test]
fn claude_discovery_without_mounts_still_restricts_writes_and_preserves_the_workspace() {
    let mut native = Command::new("/opt/claude");
    native
        .current_dir("/projects/with spaces")
        .env_clear()
        .env("CLAUDE_CODE_SUBPROCESS_ENV_SCRUB", "1")
        .arg("--no-session-persistence");
    for service in [None, Some(Path::new("/trusted/registry"))] {
        let cmd = restricted(&native, service).unwrap();
        assert_eq!(cmd.get_program(), "/usr/bin/setpriv");
        let args = cmd.get_args().collect::<Vec<_>>();
        assert!(args.ends_with(&[
            "--".as_ref(),
            "/usr/bin/env".as_ref(),
            "--chdir".as_ref(),
            "/projects/with spaces".as_ref(),
            "/opt/claude".as_ref(),
            "--no-session-persistence".as_ref()
        ]));
        let scratch = cmd.get_current_dir().unwrap();
        assert!(scratch.starts_with(std::env::temp_dir()) && scratch != std::env::temp_dir());
        let mut rules = Vec::new();
        for pair in args.windows(2).filter(|p| p[0] == "--landlock-rule") {
            let arg = pair[1].to_str().unwrap();
            let (access, path) = arg.split_once(":/").unwrap();
            if path != "dev/null" {
                assert!(access.contains("write-file,truncate") && access.contains("make-reg"));
                rules.push(std::path::PathBuf::from("/").join(path));
            }
        }
        assert_eq!(
            rules,
            [Some(scratch), service]
                .into_iter()
                .flatten()
                .collect::<Vec<_>>()
        );
        assert!(
            cmd.get_envs()
                .any(|(name, v)| name == "CLAUDE_CODE_SUBPROCESS_ENV_SCRUB"
                    && v == Some("1".as_ref()))
        );
    }
}

#[test]
fn claude_no_tools_requires_separate_history_storage() {
    let project = Path::new("/work/project");
    assert!(separate(Path::new("/work/profile"), project));
    for dir in ["/", "/work", "/work/project", "/work/project/.claude"] {
        assert!(!separate(Path::new(dir), project));
    }
}
