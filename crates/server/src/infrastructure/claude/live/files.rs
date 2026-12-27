//! Compare a native file request with the checked workspace before approval,
//! at the decision fence, and after the peer reports a completed change.
use super::{Error, Path, Result, Value, Zeroizing};
use crate::infrastructure::coding::changes::{Image, diff};
use crate::{
    domain::{native::safe_label, workspace::valid_path},
    infrastructure::roots::inputs::Workspace,
};
use std::fmt::Write;

pub(super) struct File {
    pub path: String,
    identity: String,
    before: Option<Zeroizing<String>>,
    after: Option<Zeroizing<String>>,
}

fn relative(root: &Path, input: &Value) -> Option<String> {
    let raw = Path::new(input["file_path"].as_str()?);
    let path = raw
        .strip_prefix(root)
        .ok()?
        .to_str()?
        .replace(std::path::MAIN_SEPARATOR, "/");
    if !valid_path(&path)
        || !safe_label(&path)
        || raw.as_os_str() != root.join(&path).as_os_str()
        || path
            .split('/')
            .any(|part| part.starts_with('.') || part.trim() != part)
    {
        return None;
    }
    Some(path)
}

pub(super) fn display(text: &str) -> bool {
    text.split('\n')
        .all(|line| safe_label(&line.replace('\t', " ")))
}

fn edit(text: &str, input: &Value) -> Option<Zeroizing<String>> {
    let old = input["old_string"].as_str()?;
    let new = input["new_string"].as_str()?;
    let all = match input.get("replace_all") {
        None => false,
        Some(value) => value.as_bool()?,
    };
    if old.is_empty()
        || old == new
        || !text.contains(old)
        || (!all && text.matches(old).nth(1).is_some())
    {
        return None;
    }
    let count = text.matches(old).count();
    if text.len() - count * old.len() + count.checked_mul(new.len())?
        > crate::domain::attachments::MAX_BYTES
    {
        return None;
    }
    Some(Zeroizing::new(text.replace(old, new)))
}

impl File {
    pub(super) fn prepare(
        workspace: &Workspace,
        root: &Path,
        name: &str,
        input: &Value,
    ) -> Option<(Self, String)> {
        let path = if name == "NotebookEdit" {
            relative(
                root,
                &serde_json::json!({"file_path":input["notebook_path"]}),
            )?
        } else {
            relative(root, input)?
        };
        let (identity, before) = workspace.approval_source(&path).ok()?;
        let keys = input.as_object()?.keys();
        let mut detail = format!("Claude Code · {name}\n{path}");
        let after = match name {
            "Read"
                if keys
                    .clone()
                    .all(|k| matches!(k.as_str(), "file_path" | "offset" | "limit")) =>
            {
                before.as_ref()?;
                for k in ["offset", "limit"] {
                    if let Some(v) = input.get(k) {
                        write!(detail, " · {k} {}", v.as_u64()?).ok()?;
                    }
                }
                None
            }
            "NotebookEdit" if path.ends_with(".ipynb") => {
                let original = before.as_ref()?;
                if !display(original) {
                    return None;
                }
                let preview = super::notebook::preview(original, input)?;
                write!(detail, "\n{preview}").ok()?;
                None
            }
            "Write" if keys.len() == 2 => {
                Some(Zeroizing::new(input["content"].as_str()?.to_owned()))
            }
            "Edit"
                if keys.clone().all(|k| {
                    matches!(
                        k.as_str(),
                        "file_path" | "old_string" | "new_string" | "replace_all"
                    )
                }) =>
            {
                Some(edit(before.as_ref()?, input)?)
            }
            _ => return None,
        };
        if let Some(new) = &after {
            if !display(new)
                || before
                    .as_ref()
                    .is_some_and(|old| !display(old) || old == new)
            {
                return None;
            }
            let operation = if before.is_some() { "Modify" } else { "Create" };
            write!(
                detail,
                "\n{operation} ({} bytes)\n{}",
                new.len(),
                diff(&path, before.as_deref().map(String::as_str), new, false)?
            )
            .ok()?;
        }
        Some((
            Self {
                path,
                identity,
                before,
                after,
            },
            detail,
        ))
    }

    pub(super) fn notebook(&self, input: &Value, result: &Value) -> Result<Zeroizing<String>> {
        super::notebook::receipt(self.before.as_ref().ok_or(Error::Identity)?, input, result)
            .ok_or(Error::Identity)
    }
    pub(super) fn finish(&mut self, updated: Option<Zeroizing<String>>) {
        if let Some(bytes) = updated {
            self.after = Some(bytes)
        }
    }

    pub(super) fn recheck(&self, workspace: &Workspace) -> Result<()> {
        let (id, text) = workspace.approval_source(&self.path)?;
        if self.identity != id || self.before != text {
            return Err(Error::Identity);
        }
        Ok(())
    }

    pub(super) fn verify(&self, workspace: &Workspace) -> Result<()> {
        let Some(expected) = &self.after else {
            return self.recheck(workspace);
        };
        let (_, actual) = workspace.approval_source(&self.path)?;
        if actual.as_ref() != Some(expected) {
            return Err(Error::Identity);
        }
        Ok(())
    }
}

#[test]
fn nested_edit_is_exact_and_reports_only_the_changed_range() {
    let root = Path::new("/repo");
    let input = serde_json::json!({"file_path":root.join("src/file.rs"),"old_string":"bad","new_string":"good"});
    assert_eq!(relative(root, &input).as_deref(), Some("src/file.rs"));
    assert!(edit("bad bad", &input).is_none());
    let before = "first\nbad\nlast\n";
    let after = edit(before, &input).unwrap();
    let report = diff("src/file.rs", Some(before), &after, true).unwrap();
    assert!(report.contains("@@ -2,1 +2,1 @@\n-bad\n+good\n"));
    assert!(report.lines().any(|line| line.starts_with("index ")));
    assert!(!report.contains("first"));
    for path in ["../other", ".git/config", ".env", "src/../out"] {
        assert!(relative(root, &serde_json::json!({"file_path":root.join(path)})).is_none());
    }
}

impl From<File> for Image {
    fn from(file: File) -> Self {
        Self {
            path: file.path,
            before: file.before,
            after: file.after,
        }
    }
}

impl File {
    pub(super) fn matches_read(&self, root: &Path, result: &Value) -> bool {
        let Some(before) = self.before.as_ref() else {
            return false;
        };
        let f = &result["file"];
        result["type"] == "text"
            && self.after.is_none()
            && f["startLine"] == 1
            && f["numLines"]
                .as_u64()
                .is_some_and(|n| n > 0 && f["totalLines"] == n)
            && f["filePath"].as_str() == root.join(&self.path).to_str()
            && f["content"].as_str() == Some(before.as_str())
    }

    pub(super) fn verified_read(&self, reader: &Workspace) -> Option<String> {
        let bytes = self.before.as_ref()?.as_bytes();
        let modified = reader.read_stamp(&self.path, &self.identity, bytes).ok()?;
        super::read_state::record(&self.path, &self.identity, bytes, modified)
    }
}

#[test]
fn claude_read_reuse_requires_every_byte_and_a_full_range() {
    let root = Path::new("atlas");
    let file = File {
        path: "x".into(),
        identity: "fixture".into(),
        before: Some(Zeroizing::new("one\ntwo".into())),
        after: None,
    };
    let good = serde_json::json!({"type":"text","file":{"filePath":root.join("x"),"startLine":1,"numLines":2,"totalLines":2,"content":"one\ntwo"}});
    assert!(file.matches_read(root, &good));
    for (key, v) in [
        ("filePath", serde_json::json!("other")),
        ("startLine", 2.into()),
        ("totalLines", 3.into()),
        ("content", "one".into()),
    ] {
        let mut changed = good.clone();
        changed["file"][key] = v;
        assert!(!file.matches_read(root, &changed));
    }
}
