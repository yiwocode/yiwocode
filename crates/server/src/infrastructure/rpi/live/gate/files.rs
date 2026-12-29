//! Inspect the proposed native operation and compare independent disk evidence.
//! Poll the same inspection after dispatch cancellation points.
use super::{Arc, Call, Event, Result, RpiError, ToolStage, Value, Workspace, safe_label};
use crate::{
    domain::workspace::valid_path,
    infrastructure::coding::changes::{Image, diff},
};
use std::{pin::Pin, time::Duration};
use tokio::time::timeout;
use zeroize::Zeroizing;

pub(super) type Inspection =
    Pin<Box<dyn Future<Output = Result<(Option<Arc<File>>, Event)>> + Send + Sync>>;

pub(super) struct File {
    identity: String,
    path: String,
    before: Option<Zeroizing<String>>,
    after: Option<Zeroizing<String>>,
}

fn path(input: &str) -> Option<&str> {
    // RPi strips @, expands ~, and normalizes Unicode spaces before IO.
    (valid_path(input)
        && !input.starts_with('@')
        && input != "~"
        && !input.starts_with("~/")
        && !input.chars().any(|c| c != ' ' && c.is_whitespace())
        && safe_label(input)
        && input
            .split('/')
            .all(|s| !s.starts_with('.') && s == s.trim()))
    .then_some(input)
}

// RPi prepares shorthand and JSON-encoded edits before calling extensions.
// Retain every other argument so the hook cannot silently change the request.
pub(super) fn prepare_edit(args: &mut Value) {
    let Some(obj) = args.as_object_mut() else {
        return;
    };
    if let Some(edits) = obj.get_mut("edits") {
        if let Some(raw) = edits.as_str()
            && let Ok(value) = yiwocode_protocol::checked_json(raw.as_bytes())
        {
            *edits = value;
        }
        if edits["oldText"].is_string() && edits["newText"].is_string() {
            *edits = Value::Array(vec![edits.take()]);
        }
    }
    if obj.get("oldText").is_some_and(Value::is_string)
        && obj.get("newText").is_some_and(Value::is_string)
    {
        let item =
            serde_json::json!({"oldText": obj.remove("oldText"), "newText":obj.remove("newText")});
        if let Some(items) = obj
            .entry("edits")
            .or_insert_with(|| Value::Array(Vec::new()))
            .as_array_mut()
        {
            items.push(item);
        }
    }
}

fn lf(text: &str) -> String {
    text.replace("\r\n", "\n").replace('\r', "\n")
}

fn edit(original: &str, args: &Value) -> Option<String> {
    let source = original.strip_prefix('\u{feff}').unwrap_or(original);
    let text = Zeroizing::new(lf(source));
    let mut replacements = Vec::new();
    let edits = args["edits"].as_array()?;
    if edits.is_empty() || edits.len() > 64 {
        return None;
    }
    for edit in edits {
        let old = lf(edit["oldText"].as_str()?);
        let new = lf(edit["newText"].as_str()?);
        let at = text.find(&old)?;
        if old.is_empty() || text.rfind(&old)? != at || old == new {
            return None;
        }
        replacements.push((at, at + old.len(), new));
    }
    replacements.sort_unstable();
    // Translate ordered normalized offsets back into original byte positions.
    let mut crlf = source.match_indices("\r\n").map(|(i, _)| i).peekable();
    let mut extra = 0;
    let mut offset = |i: usize| {
        while crlf.next_if(|pos| *pos < i + extra).is_some() {
            extra += 1;
        }
        i + extra
    };
    let mut output = original[..original.len() - source.len()].to_owned();
    let mut last = 0;
    for (at, end, new) in replacements {
        let start = offset(at);
        let unchanged = source.get(last..start)?;
        let newline = source[start..]
            .find('\n')
            .map(|i| i + start)
            .or_else(|| source[..start].rfind('\n'));
        let ending = match newline {
            Some(n) if source[..n].ends_with('\r') => "\r\n",
            None if source.contains('\r') => "\r",
            _ => "\n",
        };
        append(&mut output, unchanged);
        append(&mut output, &new.replace('\n', ending));
        last = offset(end);
    }
    append(&mut output, source.get(last..)?);
    Some(output)
}

fn append(output: &mut String, part: &str) {
    if output.ends_with('\r') && part.starts_with('\n') {
        output.push('\n');
    }
    output.push_str(part);
}

fn inspect(reader: &Workspace, name: &str, args: &Value) -> Option<(Option<Arc<File>>, String)> {
    let raw = serde_json::to_string(args).ok()?;
    if raw.len() > 15000 || !safe_label(&raw) || !safe_label(name) {
        return None;
    }
    let mut detail = format!("RPi · {name}\n{raw}");
    if matches!(name, "read" | "edit" | "write") {
        let path = path(args["path"].as_str()?)?.to_owned();
        let (identity, before) = reader.approval_source(&path).ok()?;
        let after = match name {
            "read" => {
                before.as_ref()?;
                None
            }
            "write" => Some(Zeroizing::new(args["content"].as_str()?.to_owned())),
            _ => Some(Zeroizing::new(edit(before.as_ref()?, args)?)),
        };
        if let Some(text) = &after {
            if text.len() > crate::domain::attachments::MAX_BYTES || before == after {
                return None;
            }
            let patch = diff(&path, before.as_deref().map(String::as_str), text, false)?;
            if patch.contains(['\r', '\t']) {
                detail.push_str("\nPatch (JSON escaped)\n");
                detail.push_str(&serde_json::to_string(&patch).ok()?);
            } else {
                detail.push('\n');
                detail.push_str(&patch);
            }
            if !detail.split('\n').all(safe_label) {
                return None;
            }
        }
        return Some((
            Some(Arc::new(File {
                identity,
                path,
                before,
                after,
            })),
            detail,
        ));
    }
    match name {
        "bash" if !args["command"].as_str()?.trim().is_empty() => {}
        "grep" | "find" | "ls" => {
            if let Some(p) = args.get("path")
                && p != "."
            {
                path(p.as_str()?)?;
            }
        }
        "mcp" | "codemode" | "tool_search" => {}
        _ if name.starts_with("mcp__") => {}
        _ => return None,
    }
    detail.push_str(
        "\nHost access · Can reach files outside the project, external services and the network.",
    );
    Some((None, detail))
}

pub(super) fn preview(call: &Call, reader: Workspace) -> Inspection {
    let key = call.ordinal.into();
    let operation = call.args.to_string();
    let name = call.name.clone();
    let args = call.args.clone();
    Box::pin(async move {
        let result = timeout(
            Duration::from_secs(1),
            tokio::task::spawn_blocking(move || inspect(&reader, &name, &args)),
        )
        .await??;
        let (file, detail, allow) = match result {
            Some((file, detail)) if detail.len() <= 15000 => (
                file,
                format!("{detail}\nTool results are sent to this model."),
                true,
            ),
            _ => (
                None,
                "RPi · Cannot verify this operation. Deny and request a narrower action."
                    .to_owned(),
                false,
            ),
        };
        Ok((
            file,
            Event::tool_approval(key, detail, allow, operation.as_bytes()),
        ))
    })
}

pub(super) async fn matches(file: Arc<File>, reader: Workspace, completed: bool) -> bool {
    timeout(
        Duration::from_secs(1),
        tokio::task::spawn_blocking(move || {
            let Ok((identity, observed)) = reader.approval_source(&file.path) else {
                return false;
            };
            if completed && file.after.is_some() {
                file.after == observed
            } else {
                file.identity == identity && file.before == observed
            }
        }),
    )
    .await
    .is_ok_and(|v| v.unwrap_or(false))
}

pub(super) fn postimage(
    file: Arc<File>,
    reader: Workspace,
    ordinal: u16,
    stage: ToolStage,
    text: String,
) -> Inspection {
    Box::pin(async move {
        if !matches(file.clone(), reader, true).await {
            return Err(RpiError::Protocol.into());
        }
        Ok((
            Some(file),
            Event::Tool {
                ordinal,
                stage,
                text,
            },
        ))
    })
}
impl File {
    pub(super) fn conflicts(&self, other: &Self) -> bool {
        (self.after.is_some() || other.after.is_some())
            && (self.path == other.path
                || (self.before.is_some() && self.identity == other.identity))
    }

    pub(super) fn image(&self) -> Image {
        Image {
            path: self.path.clone(),
            before: self.before.clone(),
            after: self.after.clone(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn preview_must_use_the_same_path_as_native_tools() {
        assert_eq!(path("人/hello world.txt"), Some("人/hello world.txt"));
        for name in [
            "@file",
            "~/secret",
            "dir/a\u{202f}b",
            "../file",
            "file:///tmp/file",
            ".env",
        ] {
            assert_eq!(path(name), None, "{name}");
        }
    }

    #[test]
    fn edits_require_disjoint_unique_matches_in_the_original() {
        let args = json!({"edits":[{"oldText":"cd","newText":"y"},{"oldText":"ab","newText":"x"}]});
        assert_eq!(edit("abcd", &args).as_deref(), Some("xy"));
        assert!(edit("abcdab", &args).is_none());
        let overlap =
            json!({"edits":[{"oldText":"bc","newText":"y"},{"oldText":"ab","newText":"x"}]});
        assert!(edit("abc", &overlap).is_none());
    }

    #[test]
    fn native_edit_arguments_and_line_endings() {
        let one = json!({"oldText":"a","newText":"b\nc"});
        for mut args in [
            one.clone(),
            json!({"edits":one}),
            json!({"edits":one.to_string()}),
            json!({"edits":[one]}),
        ] {
            prepare_edit(&mut args);
            assert_eq!(args, json!({"edits":[one]}));
            assert_eq!(edit("a\r\n", &args).as_deref(), Some("b\r\nc\r\n"));
            assert_eq!(
                edit("\u{feff}q\r\na\nx", &args).as_deref(),
                Some("\u{feff}q\r\nb\nc\nx")
            );
        }
    }
}
