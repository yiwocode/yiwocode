//! Optional display metadata. Login and execution never depend on this command.
use super::supervisor::Owned;
use std::{process::Command, time::Duration};
use tokio::{io::AsyncReadExt, sync::Semaphore, time::timeout};
use zeroize::Zeroizing;

pub(super) fn label(value: &str) -> Option<String> {
    yiwocode_protocol::native::version_label(value).then(|| value.to_owned())
}

fn parse(bytes: &[u8]) -> Option<String> {
    let line = std::str::from_utf8(bytes).ok()?.trim_end();
    let value = if let Some(grok) = line.strip_prefix("grok ") {
        grok.split_once(" (").map_or(grok, |(v, _)| v)
    } else {
        line.strip_suffix(" (Claude Code)").unwrap_or(line)
    };
    label(value)
}

pub(super) async fn observe(
    command: impl FnOnce() -> Option<Command> + Send + 'static,
) -> Option<String> {
    static SLOTS: Semaphore = Semaphore::const_new(4);
    let permit = SLOTS.try_acquire().ok()?;
    timeout(Duration::from_secs(1), async {
        let (permit, cmd) = tokio::task::spawn_blocking(move || (permit, command()))
            .await
            .ok()?;
        let mut cmd = cmd?;
        cmd.arg("--version");
        let child = Owned::launch(cmd, permit).await.ok()?;
        let mut bytes = Zeroizing::new(Vec::new());
        child.output.take(257).read_to_end(&mut bytes).await.ok()?;
        if bytes.len() > 256 {
            return None;
        }
        drop(child.guard.wait().await.ok()?);
        parse(&bytes)
    })
    .await
    .ok()
    .flatten()
}

#[test]
fn only_project_display_labels() {
    for (raw, value) in [
        ("0.0.1\n", "0.0.1"),
        ("2.0.0-rc.1 (Claude Code)", "2.0.0-rc.1"),
        ("grok 99.1.0 (other-build)", "99.1.0"),
    ] {
        assert_eq!(parse(raw.as_bytes()).as_deref(), Some(value));
    }
    for raw in [
        "",
        "diagnostic",
        "1.0\nprivate",
        "/home/private",
        "1.0 (private)",
    ] {
        assert_eq!(parse(raw.as_bytes()), None);
    }
}
