//! Authorized session operations. Keep each projection within the authenticated
//! invocation. Never reissue writes or expose partially recovered pages.

pub(crate) mod history;
mod recovery;

use crate::{Error, auth, wire::Wire};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::{ffi::OsString, io::Write};

pub(crate) fn id(s: &str) -> bool {
    s.len() == 32
        && s.bytes()
            .all(|b| b.is_ascii_hexdigit() && !b.is_ascii_uppercase())
}

pub(crate) fn key(s: &str) -> bool {
    (1..=128).contains(&s.len())
        && s.bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"_.-".contains(&b))
}

enum Request<'a> {
    Create {
        workspace: &'a str,
        profile: &'a str,
        key: &'a str,
    },
    List,
    Attach(&'a str),
    History(history::Command<'a>),
}

#[derive(Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct Summary {
    id: String,
    workspace_id: String,
    title: String,
    revision: u64,
    last_seq: u64,
    state: String,
    #[serde(default)]
    shared: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    profile_id: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    profile_revision: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    model: Option<String>,
}

impl Summary {
    fn check(&self) -> Result<(), Error> {
        if !id(&self.id)
            || !id(&self.workspace_id)
            || !matches!(self.state.as_str(), "archived" | "active")
            || self.title.chars().count() > 256
            || self.revision > 9_007_199_254_740_991
            || self.last_seq > 9_007_199_254_740_991
        {
            return Err(Error::Protocol);
        }
        Ok(())
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Page {
    items: Vec<Summary>,
    next_cursor: Option<String>,
}

impl Wire {
    pub(crate) async fn sessions(
        &self,
        token: &str,
        prompts: &mut crate::prompt::Prompts,
    ) -> Result<Value, Error> {
        let mut items = Vec::new();
        let mut path = "sessions?limit=100".to_owned();
        let mut seen = std::collections::HashSet::new();
        let mut budget = 4 * 1024 * 1024usize;
        for _ in 0..32 {
            prompts.check().await?;
            let raw = self.request(&path, None, Some(token), 200).await?;
            budget = budget.checked_sub(raw.len()).ok_or(Error::Protocol)?;
            let page: Page = yiwocode_protocol::http::decode(1, &raw)?;
            if page.items.len() > 100 {
                return Err(Error::Protocol);
            }
            for item in &page.items {
                item.check()?;
                if !seen.insert(item.id.clone()) {
                    return Err(Error::Protocol);
                }
            }
            if page.next_cursor.is_some()
                && page.items.last().map(|i| &i.id) != page.next_cursor.as_ref()
            {
                return Err(Error::Protocol);
            }
            items.extend(page.items);
            let Some(cursor) = page.next_cursor else {
                return Ok(json!({"items":items}));
            };
            path = format!("sessions?limit=100&cursor={cursor}");
        }
        Err(Error::Protocol)
    }

    pub(crate) async fn create(
        &self,
        token: &str,
        workspace: &str,
        profile: &str,
        selected: Option<(&str, u64)>,
        key: &str,
    ) -> Result<Value, Error> {
        let mut body = json!({"workspaceId":workspace,"profileId":profile});
        if let Some((model, revision)) = selected {
            body["model"] = json!(model);
            body["profileRevision"] = json!(revision);
        }
        let raw = self
            .exchange(
                "sessions",
                Some(body.to_string()),
                Some(token),
                201,
                Some(key),
            )
            .await?;
        let item: Summary = yiwocode_protocol::http::decode(1, &raw)?;
        item.check()?;
        if item.workspace_id != workspace || item.profile_id.as_deref() != Some(profile) {
            return Err(Error::Protocol);
        }
        if let Some((model, revision)) = selected
            && (item.model.as_deref() != Some(model) || item.profile_revision != Some(revision))
        {
            return Err(Error::Conflict);
        }
        Ok(serde_json::to_value(item)?)
    }
}

pub(crate) fn run(args: impl Iterator<Item = OsString>) -> Result<(), Error> {
    let strings = args
        .map(|a| a.into_string().map_err(|_| Error::SessionUsage))
        .collect::<Result<Vec<_>, _>>()?;
    let args: Vec<_> = strings.iter().map(String::as_str).collect();
    let machine = args.last() == Some(&"--json");
    let args = args.strip_suffix(&["--json"]).unwrap_or(&args);
    let (args, name) = match args {
        [rest @ .., "--server", name] => (rest, Some(*name)),
        _ => (args, None),
    };
    let request = match args {
        [
            "create",
            "--workspace",
            workspace,
            "--profile",
            profile,
            "--key",
            k,
        ] if id(workspace) && key(profile) && key(k) => Request::Create {
            workspace,
            profile,
            key: k,
        },
        ["list"] => Request::List,
        ["attach", session] if id(session) => Request::Attach(session),
        _ => Request::History(history::Command::parse(args)?),
    };
    let result = auth::once(name, async |wire, token, prompts| match request {
        Request::History(op) => op.run(wire, token).await,
        Request::List => wire.sessions(token, prompts).await,
        Request::Create {
            workspace,
            profile,
            key,
        } => wire.create(token, workspace, profile, None, key).await,
        Request::Attach(session) => wire.attach(token, session, prompts).await,
    })?;
    output(&result, machine)
}

pub(crate) fn output(result: &Value, machine: bool) -> Result<(), Error> {
    let mut out = std::io::stdout().lock();
    if machine {
        writeln!(out, "{result}")?;
    } else {
        let pretty = serde_json::to_string_pretty(result)?;
        for line in pretty.lines() {
            let line: String = line.chars().filter(|c| !c.is_control()).collect();
            writeln!(out, "{line}")?;
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn session_client_validates_identifiers_before_composing_routes() {
        assert!(id(&"1".repeat(32)));
        assert!(key("mock") && key("create.1-2_3"));
        for invalid in [
            "",
            "other?path",
            "../secret",
            "x\r\nheader",
            &"a".repeat(129),
        ] {
            assert!(!id(invalid) && !key(invalid));
        }
    }
}
