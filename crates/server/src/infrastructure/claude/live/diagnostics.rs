//! Offline SDK compatibility check. The supervisor owns a single disposable
//! mount, network and process namespace including all Claude children.
use super::{
    Error, Result,
    history::Runtime,
    layers,
    supervisor::{Owned, Permit},
};
use std::{env, path::Path, process::Stdio};
use tokio::io::AsyncReadExt;
use yiwocode_protocol::native::listing::SdkState;

pub(super) async fn inspect(
    directory: &Path,
    program: &Path,
    permit: Permit,
    builtins: bool,
) -> SdkState {
    if !directory.is_absolute()
        || env::var_os("YIWOCODE_CLAUDE_SDK_CHECK_WORKSPACE").as_deref()
            != Some(directory.as_os_str())
    {
        return SdkState::Disabled;
    }
    match run(program, permit, builtins).await {
        Ok(()) => SdkState::Verified,
        Err(_) => SdkState::Unavailable,
    }
}

const RESULT: &[u8] = br#"["controls","initialize","argv","prewarm","query","catalog","model","read","tool","bridge","local","user","project","idle","startup"]"#;

async fn run(program: &Path, permit: Permit, builtins: bool) -> Result<()> {
    let runtime = Runtime::configured().ok_or(Error::Identity)?;
    let mut cmd = layers::sandbox(&runtime);
    cmd.env("PATH", "/bin:/usr/bin")
        .env("TMPDIR", "/tmp")
        .env("CLAUDE_CODE_DISABLE_NONESSENTIAL_TRAFFIC", "1")
        .env("DISABLE_AUTOUPDATER", "1")
        .arg("--ro-bind")
        .arg(program)
        .arg("/claude")
        .args([
            "--chdir",
            "/workspace",
            "--",
            "/node",
            "--max-old-space-size=96",
            "--input-type=module",
            "--eval",
        ]);
    let expected: &[u8] = if builtins {
        cmd.args([
            include_str!("builtins.mjs"),
            "--",
            yiwocode_protocol::native::listing::BUILTINS,
        ]);
        b"verified"
    } else {
        cmd.arg(include_str!("diagnostics.mjs"));
        RESULT
    };
    cmd.stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null());
    let child = Owned::launch(cmd, permit).await?;
    let mut data = Vec::new();
    child
        .output
        .take(expected.len() as u64 + 1)
        .read_to_end(&mut data)
        .await?;
    if data != expected {
        return Err(Error::Identity);
    }
    drop(child.guard.wait().await?);
    Ok(())
}
