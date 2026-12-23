//! Shared, read-only workspace requests for keyboard, one-shot and pipe clients.
mod page;
use crate::{Error, auth, sessions::id, wire::Wire};
pub(crate) use page::{Change, File, Page, Reported, Status};
use serde::Deserialize;
use std::ffi::OsString;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Request {
    pub target: String,
    #[serde(deserialize_with = "named_query")]
    pub query: Query,
}

fn named_query<'de, D: serde::Deserializer<'de>>(d: D) -> Result<Query, D::Error> {
    use serde::de::Error as _;
    #[derive(Deserialize)]
    struct Tag {
        kind: String,
    }
    let raw = Box::<serde_json::value::RawValue>::deserialize(d)?;
    let tag: Tag =
        yiwocode_protocol::http::decode(1, raw.get().as_bytes()).map_err(D::Error::custom)?;
    if tag.kind.is_empty() {
        return Err(D::Error::custom("Empty query kind"));
    }
    yiwocode_protocol::http::decode(1, raw.get().as_bytes()).map_err(D::Error::custom)
}

#[derive(Clone, Deserialize)]
#[serde(tag = "kind", rename_all = "camelCase", deny_unknown_fields)]
pub(crate) enum Query {
    Tree {
        #[serde(default)]
        path: String,
        cursor: Option<String>,
    },
    Read {
        path: String,
        #[serde(default)]
        offset: u64,
    },
    #[serde(skip)]
    Reports,
    #[serde(skip)]
    Report {
        latest: u64,
        seq: u64,
        path: String,
        turn: String,
    },
    Search {
        #[serde(skip)]
        mode: Option<&'static str>,
        #[serde(default)]
        path: String,
        q: String,
        cursor: Option<String>,
    },
    Status {},
    Diff {
        path: String,
        scope: String,
        revision: u64,
    },
    Changes {
        cursor: Option<String>,
    },
}

pub(crate) fn totals(patch: &str) -> (usize, usize) {
    let (mut add, mut remove, mut body) = (0, 0, false);
    for line in patch.lines() {
        if line.starts_with("diff --git ") {
            body = false;
        }
        if line.starts_with("@@ ") {
            body = true;
        }
        if body {
            add += usize::from(line.starts_with('+'));
            remove += usize::from(line.starts_with('-'));
        }
    }
    (add, remove)
}

#[test]
fn diff_counts_only_hunk_bodies() {
    assert_eq!(
        totals(
            "--- a/a\n+++ b/a\n@@ -1 +1 @@\n--- old\n+++ new\ndiff --git a/x b/x\n--- a/x\n+++ b/x\n@@ -1 +1 @@\n+other"
        ),
        (2, 1)
    );
}

pub(crate) fn valid(path: &str) -> bool {
    path.len() <= 4096
        && path.split('/').count() <= 64
        && path.split('/').all(|s| {
            !s.is_empty()
                && !s.ends_with(['.', ' '])
                && !s.contains(['\\', ':', '*', '?', '"', '<', '>', '|'])
                && !s.chars().any(|c| {
                    c.is_control() || matches!(c,'\u{202a}'..='\u{202e}'|'\u{2066}'..='\u{2069}')
                })
        })
}
fn cursor_ok(cursor: &str) -> bool {
    !cursor.is_empty()
        && cursor.len() <= 5462
        && cursor
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_'))
}
pub(crate) fn encode(value: &str) -> String {
    const HEX: &[u8] = b"0123456789ABCDEF";
    let mut out = String::new();
    for b in value.bytes() {
        if b.is_ascii_alphanumeric() || matches!(b, b'-' | b'.' | b'_' | b'~') {
            out.push(b.into());
        } else {
            out.push('%');
            out.push(HEX[usize::from(b >> 4)].into());
            out.push(HEX[usize::from(b & 15)].into());
        }
    }
    out
}
impl Query {
    pub fn root() -> Self {
        Self::Tree {
            path: String::new(),
            cursor: None,
        }
    }
    pub fn route(&self, target: &str) -> Result<String, Error> {
        if !id(target) {
            return Err(Error::FileUsage);
        }
        let base = format!("workspaces/{target}");
        match self {
            Self::Tree { path, cursor } | Self::Search { path, cursor, .. } => {
                let mut args = Vec::new();
                let resource = if let Self::Search { q, mode, .. } = self {
                    if let Some(m) = mode {
                        args.push(format!("mode={m}"));
                    }
                    if q.is_empty() || q.len() > 256 || q.contains('\0') {
                        return Err(Error::FileUsage);
                    }
                    args.push(format!("q={}", encode(q)));
                    "search"
                } else {
                    "tree"
                };
                if !path.is_empty() {
                    if !valid(path) {
                        return Err(Error::FileUsage);
                    }
                    args.push(format!("path={}", encode(path)));
                }
                if let Some(c) = cursor {
                    if !cursor_ok(c) {
                        return Err(Error::FileUsage);
                    }
                    args.push(format!("cursor={c}"));
                }
                args.push("limit=50".to_owned());
                Ok(format!("{base}/{resource}?{}", args.join("&")))
            }
            Self::Read { path, offset } if valid(path) => Ok(format!(
                "{base}/file?path={}&offset={offset}&limit=16384",
                encode(path)
            )),
            Self::Reports | Self::Report { .. } => {
                Ok(format!("sessions/{target}/changes?view=turns"))
            }
            Self::Status {} => Ok(format!("{base}/git/status")),
            Self::Diff { path, scope, .. }
                if valid(path) && matches!(scope.as_str(), "staged" | "worktree") =>
            {
                Ok(format!(
                    "{base}/git/diff?path={}&scope={scope}",
                    encode(path)
                ))
            }
            Self::Changes { cursor } => {
                let mut path = format!("sessions/{target}/changes");
                if let Some(c) = cursor {
                    if !c.bytes().all(|b| b.is_ascii_digit()) || c.parse::<u64>().is_err() {
                        return Err(Error::FileUsage);
                    }
                    path.push_str(&format!("?cursor={c}"));
                }
                Ok(path)
            }
            _ => Err(Error::FileUsage),
        }
    }

    pub async fn load(&self, wire: &Wire, token: &str, target: &str) -> Result<Page, Error> {
        let path = self.route(target)?;
        let data = wire.request(&path, None, Some(token), 200).await?;
        self.decode(&data)
    }
}

// JSON escapes C0, but DEL, C1 and Unicode direction controls must also
// stay inert when a JSON consumer happens to be a terminal.
pub(crate) fn safe_json(value: &serde_json::Value, machine: bool) -> Result<String, Error> {
    let json = if machine {
        serde_json::to_string(value)?
    } else {
        serde_json::to_string_pretty(value)?
    };
    let mut out = String::with_capacity(json.len());
    for ch in json.chars() {
        if ch != '\n'
            && (ch.is_control()
                || matches!(ch,'\u{061c}'|'\u{200e}'..='\u{200f}'|'\u{2028}'..='\u{202e}'|'\u{2066}'..='\u{206f}'))
        {
            out.push_str(&format!("\\u{:04x}", ch as u32));
        } else {
            out.push(ch);
        }
    }
    Ok(out)
}

pub(crate) fn run(args: impl Iterator<Item = OsString>) -> Result<(), Error> {
    let args = args
        .map(|a| a.into_string().map_err(|_| Error::FileUsage))
        .collect::<Result<Vec<_>, _>>()?;
    let words: Vec<_> = args.iter().map(String::as_str).collect();
    let machine = words.last() == Some(&"--json");
    let args = words.strip_suffix(&["--json"]).unwrap_or(&words);
    let (args, server) = match args {
        [rest @ .., "--server", name] => (rest, Some(*name)),
        _ => (args, None),
    };
    let (kind, target, rest) = match args {
        [kind, target, rest @ ..] if id(target) => (*kind, Some(*target), rest),
        [kind, rest @ ..] if *kind != "changes" && !machine && crate::prompt::interactive() => {
            (*kind, None, rest)
        }
        _ => return Err(Error::FileUsage),
    };
    let (rest, cursor) = match rest {
        [opts @ .., "--cursor", c] if matches!(kind, "tree" | "search" | "changes") => {
            (opts, Some((*c).to_owned()))
        }
        _ => (rest, None),
    };
    let mut query = match (kind, rest) {
        ("tree", [] | ["--folder"]) => Query::Tree {
            path: String::new(),
            cursor,
        },
        ("search", [] | ["--folder"]) => Query::Search {
            mode: None,
            path: String::new(),
            q: String::new(),
            cursor,
        },
        ("read", []) => Query::Read {
            path: String::new(),
            offset: 0,
        },
        ("read", ["--offset", offset]) => Query::Read {
            path: String::new(),
            offset: offset.parse().map_err(|_| Error::FileUsage)?,
        },
        ("changes", []) => Query::Changes { cursor },
        ("status", []) => Query::Status {},
        ("diff", [scope, revision]) if matches!(*scope, "worktree" | "staged") => Query::Diff {
            path: String::new(),
            scope: (*scope).to_owned(),
            revision: revision.parse().map_err(|_| Error::FileUsage)?,
        },
        _ => return Err(Error::FileUsage),
    };
    let value = auth::once(server, async |wire, token, prompts| {
        let project;
        let target = if let Some(id) = target {
            id
        } else {
            project = crate::projects::resolve(wire, token, prompts, None).await?;
            &project.workspace_id
        };
        match &mut query {
            Query::Read { path, .. } | Query::Diff { path, .. } => {
                *path = prompts
                    .path(
                        crate::presentation::text("Review input: ", "文件路径："),
                        machine,
                    )
                    .await?
                    .to_string()
            }
            Query::Tree { path, .. } | Query::Search { path, .. } if !rest.is_empty() => {
                *path = prompts
                    .path(
                        crate::presentation::text("Relative directory: ", "相对目录："),
                        machine,
                    )
                    .await?
                    .to_string()
            }
            _ => (),
        }
        if let Query::Search { q, .. } = &mut query {
            *q = prompts.ask("Review input: ").await?.to_string();
        }
        let page = query.load(wire, token, target).await?;
        prompts.check().await?;
        Ok(serde_json::to_value(page)?)
    })?;
    use std::io::Write;
    writeln!(std::io::stdout().lock(), "{}", safe_json(&value, machine)?)?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn review_query_is_encoded_once() {
        assert_eq!(encode("文/%+&#"), "%E6%96%87%2F%25%2B%26%23");
        assert!(!valid("a/../x"));
        assert!(!cursor_ok("x&path=x"));
        let value = serde_json::json!({"text":"\u{9b}\u{202e}\u{1b}\n"});
        let encoded = safe_json(&value, true).unwrap();
        assert!(!encoded.chars().any(char::is_control));
        assert_eq!(
            serde_json::from_str::<serde_json::Value>(&encoded).unwrap(),
            value
        );
    }
}
