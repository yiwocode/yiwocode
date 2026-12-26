//! Compare a native file request with the checked workspace before approval,
//! at the decision fence, and after the peer reports a completed change.
use super::{Error, Path, Result, Value, Zeroizing};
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

fn display(text: &str) -> bool {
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
        let path = relative(root, input)?;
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

#[derive(Default)]
pub(super) struct Report {
    files: Vec<File>,
    partial: bool,
}

impl Report {
    // Keep a single original and latest verified image per path. Do not
    // attribute an intervening external write to the native tool.
    pub(super) fn record(&mut self, mut file: File) -> Option<String> {
        file.after.as_ref()?;
        if let Some(index) = self.files.iter().position(|f| f.path == file.path) {
            let first = self.files.remove(index);
            if first.after == file.before {
                file.before = first.before;
            } else {
                self.partial = true;
            }
        }
        let size = |f: &File| {
            f.before.as_ref().map_or(0, |t| t.len()) + f.after.as_ref().map_or(0, |t| t.len())
        };
        if self.files.iter().map(size).sum::<usize>() + size(&file) <= 1024 * 1024 {
            self.files.push(file);
        } else {
            self.partial = true;
        }
        let mut out = String::new();
        let mut partial = self.partial;
        for f in &self.files {
            if f.before == f.after {
                continue;
            }
            if let Some(patch) = diff(
                &f.path,
                f.before.as_deref().map(String::as_str),
                f.after.as_deref()?,
                true,
            ) && out.len() + patch.len() <= 32768 - 128
            {
                out.push_str(&patch);
            } else {
                partial = true;
            }
        }
        if partial {
            out.insert_str(0, "Partial change report. Review all worktree changes.\n");
        }
        Some(out)
    }
}

// One zero-context hunk spanning all changed lines. A truncated patch must
// never masquerade as the complete review or be applied to a different file.
fn diff(path: &str, old: Option<&str>, new: &str, report: bool) -> Option<String> {
    let source = if old.is_some() {
        format!("a/{path}")
    } else {
        "/dev/null".to_owned()
    };
    let a: Vec<_> = old.unwrap_or("").split_inclusive('\n').collect();
    let b: Vec<_> = new.split_inclusive('\n').collect();
    let prefix = a.iter().zip(&b).take_while(|(x, y)| x == y).count();
    let suffix = a[prefix..]
        .iter()
        .rev()
        .zip(b[prefix..].iter().rev())
        .take_while(|(x, y)| x == y)
        .count();
    let a = &a[prefix..a.len() - suffix];
    let b = &b[prefix..b.len() - suffix];
    let range = |n: usize| format!("{},{}", prefix + usize::from(n != 0), n);
    // Match Git's postimage for review. Only a binding-scoped context
    // version authorizes sending the selected lines.
    let blob = |text: &str| {
        use sha1::{Digest, Sha1};
        data_encoding::HEXLOWER.encode(
            &Sha1::new()
                .chain_update(format!("blob {}\0", text.len()))
                .chain_update(text.as_bytes())
                .finalize(),
        )
    };
    let from = old.map(blob).unwrap_or_else(|| "0".repeat(40));
    let to = blob(new);
    let index = if report {
        format!("index {from}..{to}\n")
    } else {
        String::new()
    };
    let mut out = format!(
        "diff --git a/{path} b/{path}\n{index}--- {source}\n+++ b/{path}\n@@ -{} +{} @@\n",
        range(a.len()),
        range(b.len())
    );
    for (sign, rows) in [('-', a), ('+', b)] {
        for row in rows {
            out.push(sign);
            out.push_str(row);
            if !row.ends_with('\n') {
                out.push_str("\n\\ No newline at end of file\n");
            }
            if out.len() > if report { 15100 } else { 15000 } {
                return None;
            }
        }
    }
    Some(out)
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

#[test]
fn reports_combine_edits_and_expose_discontinuities_and_overflow() {
    let file = |path: &str, old: &str, new: &str| File {
        path: path.into(),
        identity: String::new(),
        before: Some(Zeroizing::new(old.into())),
        after: Some(Zeroizing::new(new.into())),
    };
    let mut report = Report::default();
    report.record(file("src/a", "first", "second"));
    let final_patch = report.record(file("src/a", "second", "third")).unwrap();
    assert_eq!(final_patch.matches("diff --git").count(), 1);
    assert!(
        final_patch.contains("-first")
            && final_patch.contains("+third")
            && !final_patch.contains("second")
    );
    let partial = report.record(file("src/a", "external", "last")).unwrap();
    assert!(
        partial.starts_with("Partial")
            && partial.contains("-external")
            && !partial.contains("-first")
    );
    let mut report = Report::default();
    let large = "x".repeat(12000);
    for name in ["a", "b"] {
        report.record(file(name, "", &large));
    }
    let overflow = report.record(file("c", "", &large)).unwrap();
    assert!(
        overflow.starts_with("Partial")
            && overflow.contains("diff --git a/a")
            && overflow.len() <= 32768
    );
}
