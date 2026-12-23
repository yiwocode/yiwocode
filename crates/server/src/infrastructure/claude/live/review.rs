//! Compute one bounded preview before displaying native approval.
use super::{ClaudePermission, Duration, Error, Event, Path, PathBuf, Result, Value, timeout};
use std::{future::Future, pin::Pin};

pub(super) type Ticket = (ClaudePermission, Option<Value>);
pub(super) type Inspection = Pin<Box<dyn Future<Output = (Ticket, Event)> + Send + Sync>>;

pub(super) fn inspect(ticket: ClaudePermission, workspace: &Path, input: Value) -> Inspection {
    let preview = preview(workspace, &input);
    Box::pin(async move {
        let detail = if preview.is_some()
            && matches!(
                timeout(Duration::from_secs(1), absent(&input)).await,
                Ok(Ok(true))
            ) {
            preview
        } else {
            None
        };
        let allow = detail.is_some();
        let detail = detail.unwrap_or_else(|| {
            "Claude Code · Only new workspace files are supported. Deny this request.".into()
        });
        (
            (ticket, allow.then_some(input)),
            Event::Approval {
                key: 1,
                detail,
                allow,
            },
        )
    })
}

// Only a new direct child with an unambiguous name can be approved. The
// restricted native file tool enforces its own workspace and policy checks.
fn preview(workspace: &Path, input: &Value) -> Option<String> {
    let file = Path::new(input["file_path"].as_str()?);
    let name = file.file_name()?.to_str()?;
    let text = input["content"].as_str()?;
    if input.as_object()?.len() != 2
        || file.as_os_str() != workspace.join(name).as_os_str()
        || name.len() > 128
        || name.starts_with(['.', '-'])
        || name.ends_with('.')
        || !name
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"._-".contains(&b))
        || text.len() > 12000
        || text.contains('\r')
        || text
            .lines()
            .any(|line| !crate::domain::native::safe_label(line))
    {
        return None;
    }
    Some(format!(
        "Claude Code · Write\nCreate {name} ({} bytes)\n\n{text}",
        text.len()
    ))
}

pub(super) async fn absent(input: &Value) -> Result<bool> {
    let name = input["file_path"].as_str().ok_or(Error::Identity)?;
    let path = PathBuf::from(name);
    match tokio::task::spawn_blocking(move || std::fs::symlink_metadata(path)).await? {
        Ok(_) => Ok(false),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(true),
        Err(e) => Err(e.into()),
    }
}

#[test]
fn preview_accepts_only_one_displayable_direct_child() {
    use serde_json::json;
    let root = Path::new("/repo");
    let child = root.join("note.txt");
    let valid = child.to_str().unwrap();
    let show = |path: &str, body: &str| preview(root, &json!({"file_path":path,"content":body}));
    assert!(
        show(valid, "hello\nworld")
            .unwrap()
            .contains("note.txt (11 bytes)")
    );
    for path in [
        "../file",
        "/repo/../file",
        "/repo/.env",
        "/repo/sub/file",
        "/repo/logo:stream",
        "/other/file",
        "/repo//file",
    ] {
        assert!(show(path, "text").is_none());
    }
    for body in [
        "\u{202e}hidden",
        "before\rafter",
        "\u{1b}x",
        &"x".repeat(12001),
    ] {
        assert!(show(valid, body).is_none());
    }
}
