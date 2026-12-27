//! Explicit host checks. The native CLI receives no host credentials,
//! configuration or workspace mount. It only sees one disposable manifest
//! at a time. All command paths and arguments come from this build.
use super::{
    ClaudeError, Error, Result,
    layers::Snapshot,
    supervisor::{Owned, Permit},
};
use sha2::{Digest, Sha256};
use std::{
    env,
    path::Path,
    process::{Command, Stdio},
};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use yiwocode_protocol::native::listing::{HostHelp, Manifest, Manifests};
use zeroize::Zeroizing;

pub(super) fn enabled(dir: &Path) -> bool {
    dir.is_absolute()
        && env::var_os("YIWOCODE_CLAUDE_INSPECTION_WORKSPACE").is_some_and(|v| v == dir.as_os_str())
}

fn command(program: &Path, target: Option<&str>) -> Command {
    let mut cmd = Command::new("/usr/bin/bwrap");
    cmd.env_clear()
        .env("HOME", "/home/reader")
        .env("CLAUDE_CODE_DISABLE_NONESSENTIAL_TRAFFIC", "1")
        .env("DISABLE_AUTOUPDATER", "1")
        .args([
            "--unshare-all",
            "--die-with-parent",
            "--ro-bind",
            "/usr/lib",
            "/usr/lib",
            "--ro-bind-try",
            "/usr/lib64",
            "/usr/lib64",
            "--symlink",
            "usr/lib",
            "/lib",
            "--symlink",
            "usr/lib64",
            "/lib64",
            "--dev",
            "/dev",
            "--proc",
            "/proc",
            "--tmpfs",
            "/tmp",
            "--ro-bind",
        ])
        .arg(program)
        .args([
            "/claude",
            "--dir",
            "/home/reader",
            "--chdir",
            "/home/reader",
        ]);
    if let Some(target) = target {
        cmd.args(["--ro-bind-data", "0", target])
            .stdin(Stdio::piped());
    } else {
        cmd.stdin(Stdio::null());
    }
    cmd.args(["--", "/claude"])
        .stdout(Stdio::piped())
        .stderr(Stdio::null());
    cmd
}

async fn output(child: &mut Owned) -> Result<Zeroizing<Vec<u8>>> {
    let mut bytes = Zeroizing::new(Vec::new());
    (&mut child.output)
        .take(65537)
        .read_to_end(&mut bytes)
        .await?;
    if bytes.len() > 65536 {
        return Err(Error::Identity);
    }
    Ok(bytes)
}

pub(super) async fn help(program: &Path, mut permit: Permit) -> Result<HostHelp> {
    for line in include_str!("help.txt").lines() {
        let (digest, scope) = line.split_once(' ').ok_or(Error::Identity)?;
        let mut cmd = command(program, None);
        if scope != "." {
            cmd.args(scope.split_ascii_whitespace());
        }
        cmd.arg("--help");
        let mut child = Owned::launch(cmd, permit).await?;
        let bytes = output(&mut child).await?;
        permit = child.guard.wait().await?;
        if data_encoding::HEXLOWER.encode(&Sha256::digest(&bytes)) != digest {
            return Err(Error::Identity);
        }
    }
    Ok(HostHelp::Verified)
}

const NAMES: [&str; 2] = ["plugin", "marketplace"];
type Snapshots = [Result<Snapshot>; 2];

fn snapshots(root: &Path) -> Snapshots {
    NAMES.map(|name| Snapshot::files(root, [format!(".claude-plugin/{name}.json").into()]))
}

fn stable(before: &Result<Snapshot>, after: &Result<Snapshot>) -> bool {
    matches!((before, after), (Ok(a), Ok(b)) if a == b)
}

async fn capture(dir: &Path, permit: Permit) -> Result<(Snapshots, Permit)> {
    let root = dir.to_owned();
    Ok(tokio::task::spawn_blocking(move || (snapshots(&root), permit)).await?)
}

pub(super) async fn manifests(dir: &Path, program: &Path, permit: Permit) -> Result<Manifests> {
    let (before, mut permit) = capture(dir, permit).await?;
    let mut states = [Manifest::Absent; 2];
    for (index, name) in NAMES.iter().enumerate() {
        let Ok(snapshot) = &before[index] else {
            states[index] = Manifest::Unavailable;
            continue;
        };
        let (size, bytes) = snapshot
            .bytes()
            .split_first_chunk()
            .ok_or(Error::Identity)?;
        if u32::from_be_bytes(*size) as usize != bytes.len() {
            return Err(Error::Identity);
        }
        if bytes.is_empty() {
            continue;
        }
        let target = format!("/work/.claude-plugin/{name}.json");
        let mut cmd = command(program, Some(&target));
        cmd.args(["plugin", "validate", "--json", "--strict", &target]);
        let child = Owned::launch(cmd, permit).await?;
        (permit, states[index]) = check_file(child, bytes, &target, name).await?;
    }
    let (after, _permit) = capture(dir, permit).await?;
    for (index, state) in states.iter_mut().enumerate() {
        if !stable(&before[index], &after[index]) {
            *state = Manifest::Unavailable;
        }
    }
    Ok(Manifests {
        plugin: states[0],
        marketplace: states[1],
    })
}

async fn check_file(
    mut child: Owned,
    bytes: &[u8],
    target: &str,
    name: &str,
) -> Result<(Permit, Manifest)> {
    let read = async {
        let mut input = child.input.take().ok_or(Error::Identity)?;
        input.write_all(bytes).await?;
        drop(input);
        validate(&output(&mut child).await?, target, name)
    };
    let outcome = tokio::time::timeout(std::time::Duration::from_secs(2), read).await;
    // Close a full pipe before joining. The worker keeps the slot while
    // reaping even if the outer inspection deadline cancels this check.
    drop(child.output);
    let (permit, code) = child.guard.tool_result().await?;
    let state = match (outcome, code) {
        (Ok(Ok(Manifest::Passed)), Some(0)) => Manifest::Passed,
        (Ok(Ok(Manifest::Refused)), Some(1)) => Manifest::Refused,
        _ => Manifest::Unavailable,
    };
    Ok((permit, state))
}

fn validate(bytes: &[u8], target: &str, name: &str) -> Result<Manifest> {
    let data = yiwocode_protocol::checked_json(bytes).map_err(ClaudeError::from)?;
    let manifest = &data["manifest"];
    if data["target"] != target
        || data["strict"] != true
        || manifest["file"] != target
        || manifest["type"] != name
    {
        return Err(Error::Identity);
    }
    let errors = manifest["errors"].as_array().ok_or(Error::Identity)?;
    let warnings = manifest["warnings"].as_array().ok_or(Error::Identity)?;
    let clean = errors.is_empty() && warnings.is_empty();
    if data["success"] != clean {
        return Err(Error::Identity);
    }
    // Only plain metadata and the marketplace list itself are independent
    // of omitted resources. A nested entry may refer to a missing file.
    let mut conclusive = true;
    for entry in errors.iter().chain(warnings) {
        let path = entry["path"]
            .as_str()
            .filter(|s| !s.is_empty())
            .ok_or(Error::Identity)?;
        if entry["message"].as_str().is_none_or(str::is_empty)
            || !matches!(
                entry.get("code"),
                Some(serde_json::Value::Null | serde_json::Value::String(_))
            )
        {
            return Err(Error::Identity);
        }
        conclusive &= matches!(
            path,
            "name" | "version" | "description" | "author" | "owner" | "plugins"
        );
    }
    if !conclusive {
        return Ok(Manifest::Unavailable);
    }
    Ok(if clean {
        Manifest::Passed
    } else {
        Manifest::Refused
    })
}

#[test]
fn claude_host_guide_matches_cli_topics_and_web() {
    const WEB: &str = include_str!("../../../../../../clients/web/src/claudeGuide.ts");
    let rows = HostHelp::GUIDE
        .lines()
        .filter(|s| s.starts_with("claude ") && !s.contains(" · "))
        .collect::<Vec<_>>();
    let topics = include_str!("help.txt").lines().collect::<Vec<_>>();
    assert_eq!(topics.len(), 66);
    assert_eq!(topics.len(), rows.len());
    for (topic, row) in topics.into_iter().zip(rows) {
        let (digest, s) = topic.split_once(' ').unwrap();
        assert_eq!(digest.len(), 64);
        assert!(data_encoding::HEXLOWER.decode(digest.as_bytes()).is_ok());
        let label = if s == "." {
            "claude --help".to_owned()
        } else {
            format!("claude {s} --help")
        };
        assert_eq!(row, label);
    }
    assert!(WEB.contains(HostHelp::GUIDE.trim_end()));
}

#[test]
fn claude_host_manifest_requires_the_requested_target_and_consistent_result() {
    use serde_json::json;
    let f = "/work/.claude-plugin/plugin.json";
    let sample = json!({"success":true,"strict":true,"target":f,"manifest":{"file":f,"type":"plugin","errors":[],"warnings":[]}});
    let read = |x: &serde_json::Value| validate(x.to_string().as_bytes(), f, "plugin");
    assert!(matches!(read(&sample), Ok(Manifest::Passed)));
    let mut bad = sample.clone();
    bad["manifest"]["warnings"] = json!([{"path":"version","message":"private","code":null}]);
    assert!(read(&bad).is_err());
    bad["success"] = json!(false);
    assert!(matches!(read(&bad), Ok(Manifest::Refused)));
    for path in [
        "commands",
        "agents[0]",
        "skills[0]",
        "outputStyles",
        "hooks[0]",
        "mcpServers",
        "lspServers",
        "plugins[1].source",
        "unknown",
    ] {
        bad["manifest"]["errors"] =
            json!([{"path":path,"message":"different wording","code":null}]);
        assert!(matches!(read(&bad), Ok(Manifest::Unavailable)));
    }
    for diagnostic in [
        json!(null),
        json!({"path":"name"}),
        json!({"message":"error"}),
        json!({"path":"plugins","message":false}),
        json!({"path":"","message":"error"}),
    ] {
        bad["manifest"]["errors"] = json!([diagnostic]);
        assert!(read(&bad).is_err());
    }
    let mut wrong = sample.clone();
    wrong["manifest"]["file"] = json!("/tmp/other");
    assert!(read(&wrong).is_err());
    wrong = sample.clone();
    wrong["strict"] = json!(false);
    assert!(read(&wrong).is_err());
    assert!(validate(br#"{"success":true,"success":false}"#, f, "plugin").is_err());
}

#[test]
fn claude_host_manifest_failures_are_per_file() {
    let dir = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../../build/tmp")
        .join(format!("claude-manifests-{}", getrandom::u64().unwrap()));
    let local = dir.join(".claude-plugin");
    std::fs::create_dir_all(&local).unwrap();
    let plugin = local.join("plugin.json");
    let market = local.join("marketplace.json");
    std::fs::write(&plugin, b"{").unwrap();
    std::fs::write(&market, b"{}").unwrap();
    let first = snapshots(&dir);
    assert!(first[0].is_err() && first[1].is_ok());
    std::fs::write(&plugin, b"{}").unwrap();
    let second = snapshots(&dir);
    assert!(!stable(&first[0], &second[0]) && stable(&first[1], &second[1]));
    std::fs::remove_file(&market).unwrap();
    let third = snapshots(&dir);
    assert!(stable(&second[0], &third[0]) && !stable(&second[1], &third[1]));
    std::fs::remove_dir_all(dir).unwrap();
}

#[tokio::test]
async fn claude_host_invalid_or_oversized_reply_releases_the_same_slot() {
    tokio::time::timeout(std::time::Duration::from_secs(10), check_supervision())
        .await
        .expect("manifest supervision exceeded its deadline");
}

#[cfg(test)]
async fn check_supervision() {
    static SLOTS: tokio::sync::Semaphore = tokio::sync::Semaphore::const_new(1);
    let mut permit = SLOTS.try_acquire().unwrap();
    let target = "/work/.claude-plugin/plugin.json";
    let response = serde_json::json!({"success":true,"strict":true,"target":target,"manifest":{"file":target,"type":"plugin","errors":[],"warnings":[]}});
    for (size, expected) in [
        (131072, Manifest::Unavailable),
        (7, Manifest::Unavailable),
        (0, Manifest::Passed),
    ] {
        let mut cmd = if size == 0 {
            let mut cmd = Command::new("/usr/bin/printf");
            cmd.args(["%s", &response.to_string()]);
            cmd
        } else {
            let mut cmd = Command::new("/usr/bin/head");
            cmd.args(["-c", &size.to_string(), "/dev/zero"]);
            cmd
        };
        cmd.env_clear()
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null());
        let child = Owned::launch(cmd, permit).await.unwrap();
        let (slot, state) = check_file(child, b"", target, "plugin").await.unwrap();
        assert!(state == expected);
        assert!(SLOTS.try_acquire().is_err());
        permit = slot;
    }
    drop(permit);
    assert_eq!(SLOTS.available_permits(), 1);
}
