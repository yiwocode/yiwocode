//! Authorized session operations. Keep each projection within the authenticated
//! invocation. Never reissue writes or expose partially recovered pages.

pub(crate) mod history;
mod recovery;

use crate::{Error, auth, prompt, wire::Wire};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::{ffi::OsString, io::Write};

pub(crate) fn valid_claude_target(model: &str, effort: &str) -> bool {
    yiwocode_protocol::native::model_id(model)
        && matches!(
            effort,
            "default" | "low" | "medium" | "high" | "xhigh" | "max"
        )
}

pub(crate) fn valid_rpi_target(model: &str, effort: &str) -> bool {
    yiwocode_protocol::native::provider_model(model).is_some()
        && (1..=32).contains(&effort.len())
        && !effort.starts_with('-')
        && effort
            .bytes()
            .all(|c| c.is_ascii_alphanumeric() || c == b'-')
}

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
        workspace: Option<&'a str>,
        project: Option<&'a str>,
        title: Option<&'a str>,
        profile: &'a str,
        key: &'a str,
    },
    List,
    Attach(&'a str),
    History(history::Command<'a>),
}

#[derive(Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Summary {
    pub id: String,
    pub workspace_id: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub project_id: Option<String>,
    pub title: String,
    revision: u64,
    pub last_seq: u64,
    pub state: String,
    #[serde(default)]
    pub shared: bool,
    // Activity is a navigation hint. Keep the existing CLI JSON contract.
    #[serde(skip_serializing)]
    pub activity: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) profile_id: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    profile_revision: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    model: Option<String>,
}

impl Summary {
    pub(crate) fn editable(&self) -> bool {
        !self.shared
            && self.state == "active"
            && self
                .profile_id
                .as_deref()
                .is_some_and(|id| !id.is_empty() && id != "rpi-history")
            && self.profile_revision.is_some()
            && self.model.as_ref().is_some_and(|model| !model.is_empty())
    }

    pub(crate) fn retains_draft(&self) -> bool {
        self.editable()
            || (self.state == "archived"
                && !self.shared
                && self.profile_id.as_deref() == Some("acp")
                && self.profile_revision.is_some()
                && self.model.as_ref().is_some_and(|model| !model.is_empty()))
    }

    fn title_for(self, sid: &str, root: Option<&str>) -> Result<String, Error> {
        self.check()?;
        if self.id != sid
            || self.project_id.is_some()
                && root.is_none_or(|value| value != format!("yiwo-{}", self.workspace_id))
        {
            return Err(Error::Protocol);
        }
        let archived_native = self.state == "archived"
            && !self.shared
            && matches!(self.profile_id.as_deref(), Some("acp" | "rpi"))
            && self.profile_revision.is_some()
            && self.model.as_ref().is_some_and(|model| !model.is_empty());
        if !self.editable() && !archived_native {
            return Err(Error::Denied);
        }
        Ok(self.title)
    }

    fn check(&self) -> Result<(), Error> {
        if !id(&self.id)
            || !id(&self.workspace_id)
            || self.project_id.as_deref().is_some_and(|v| !id(v))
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

pub(crate) struct Source<'a> {
    pub snapshot: &'a yiwocode_protocol::events::snapshot::Snapshot,
    pub clear: bool,
    pub position: Option<u32>,
}

pub(crate) struct Selection<'a> {
    pub fork: Option<Source<'a>>,
    pub model: &'a str,
    pub revision: u64,
    pub effort: Option<&'a str>,
}

impl Wire {
    pub(crate) async fn room_title(
        &self,
        token: &str,
        sid: &str,
        root: Option<&str>,
        state: &str,
    ) -> Result<String, Error> {
        let item = self.session_summary(token, sid).await?;
        if item.state != state {
            return Err(Error::Conflict);
        }
        item.title_for(sid, root)
    }

    pub(crate) async fn session_summary(&self, token: &str, sid: &str) -> Result<Summary, Error> {
        if !id(sid) {
            return Err(Error::Protocol);
        }
        let raw = self
            .request(&format!("sessions/{sid}"), None, Some(token), 200)
            .await?;
        let item: Summary = yiwocode_protocol::http::decode(1, &raw)?;
        item.check()?;
        if item.id != sid {
            return Err(Error::Protocol);
        }
        Ok(item)
    }

    pub(crate) async fn sessions(
        &self,
        token: &str,
        prompts: &mut crate::prompt::Prompts,
    ) -> Result<Value, Error> {
        let items = self.session_summaries(token, prompts).await?;
        Ok(json!({"items":items}))
    }

    pub(crate) async fn session_summaries(
        &self,
        token: &str,
        prompts: &mut prompt::Prompts,
    ) -> Result<Vec<Summary>, Error> {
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
                return Ok(items);
            };
            path = format!("sessions?limit=100&cursor={cursor}");
        }
        Err(Error::Protocol)
    }

    pub(crate) async fn session_id(
        &self,
        name: &str,
        token: &str,
        prompts: &mut prompt::Prompts,
    ) -> Result<String, Error> {
        if id(name) {
            return Ok(name.into());
        }
        let page = self.sessions(token, prompts).await?;
        let mut matches = page["items"]
            .as_array()
            .ok_or(Error::Protocol)?
            .iter()
            .filter(|row| row["title"] == name);
        let item = matches.next().ok_or(Error::Missing)?;
        if matches.next().is_some() {
            return Err(Error::Ambiguous);
        }
        Ok(item["id"].as_str().ok_or(Error::Protocol)?.into())
    }

    pub(crate) async fn create(
        &self,
        token: &str,
        workspace: &str,
        profile: &str,
        selected: Option<Selection<'_>>,
        title: Option<&str>,
        key: &str,
    ) -> Result<Value, Error> {
        let mut body = json!({"workspaceId":workspace,"profileId":profile});
        if let Some(value) = title {
            body["title"] = json!(value);
        }
        if let Some(selection) = &selected {
            if let Some(Source {
                snapshot: source,
                clear,
                position,
            }) = &selection.fork
            {
                body["forkFrom"] = json!({"sessionId":source.session_id,"bindingId":source.binding.binding_id,"revision":source.revision});
                if let Some(position) = position {
                    body["forkFrom"]["position"] = json!(position);
                }
                if *clear {
                    body["forkFrom"]["clear"] = json!(true);
                }
            }
            body["model"] = json!(selection.model);
            body["profileRevision"] = json!(selection.revision);
            if let Some(effort) = selection.effort {
                body["effort"] = json!(effort);
            }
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
        if item.shared
            || item.state != "active"
            || title.is_some_and(|value| value != item.title)
            || item.workspace_id != workspace
            || item.profile_id.as_deref() != Some(profile)
        {
            return Err(Error::Protocol);
        }
        if let Some(selection) = selected
            && (item.model.as_deref() != Some(selection.model)
                || item.profile_revision != Some(selection.revision))
        {
            return Err(Error::Protocol);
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
    let (args, name_for_server) = match args {
        [rest @ .., "--server", name] => (rest, Some(*name)),
        _ => (args, None),
    };
    let interactive = !machine && prompt::interactive();
    if let ["open", name] = args
        && interactive
    {
        return crate::tui::open(name_for_server, crate::tui::Resource::Session(name));
    }
    let mut words = args.to_vec();
    let generated = if interactive
        && matches!(
            args.first(),
            Some(&("create" | "import" | "archive" | "reopen" | "resume" | "share" | "revoke"))
        )
        && !args.contains(&"--key")
    {
        Some(crate::git::unique()?)
    } else {
        None
    };
    if let Some(key) = &generated {
        words.extend(["--key", key.as_str()]);
    }
    let request = match words.as_slice() {
        ["create", parts @ .., "--key", request] if key(request) => {
            let (parts, title) = match parts {
                [parts @ .., "--title", title]
                    if interactive
                        && !title.trim().is_empty()
                        && title.chars().count() <= 128
                        && !title.chars().any(char::is_control) =>
                {
                    (parts, Some(*title))
                }
                _ => (parts, None),
            };
            let (workspace, project, profile) = match parts {
                ["--workspace", workspace, "--profile", profile] if id(workspace) => {
                    (Some(*workspace), None, *profile)
                }
                [project, "--profile", profile] if interactive && !project.starts_with('-') => {
                    (None, Some(*project), *profile)
                }
                ["--profile", profile] if interactive => (None, None, *profile),
                _ => return Err(Error::SessionUsage),
            };
            if !key(profile) {
                return Err(Error::SessionUsage);
            }
            Request::Create {
                workspace,
                project,
                profile,
                title,
                key: request,
            }
        }
        ["list"] => Request::List,
        ["attach", session] if id(session) || interactive => Request::Attach(session),
        _ => Request::History(history::Command::parse(&words)?),
    };
    let result = auth::once(name_for_server, async |wire, token, prompts| {
        if let Some(id) = generated.as_ref() {
            prompt::show_request(id)?;
        }
        match request {
            Request::History(op) => op.run(wire, token).await,
            Request::List => wire.sessions(token, prompts).await,
            Request::Create {
                workspace,
                project,
                profile,
                title,
                key,
            } => {
                let resolved;
                let workspace = if let Some(id) = workspace {
                    id
                } else {
                    resolved = crate::projects::resolve(wire, token, prompts, project).await?;
                    &resolved.workspace_id
                };
                wire.create(token, workspace, profile, None, title, key)
                    .await
            }
            Request::Attach(session) => {
                let sid = wire.session_id(session, token, prompts).await?;
                wire.attach(token, &sid, prompts).await
            }
        }
    })?;
    if interactive && args == ["list"] {
        return brief(
            &result,
            "title",
            crate::presentation::text("Sessions", "会话"),
        );
    }
    output(&result, machine)
}

pub(crate) fn brief(result: &Value, label: &str, heading: &str) -> Result<(), Error> {
    let mut out = std::io::stdout().lock();
    let rows = result["items"].as_array().ok_or(Error::Protocol)?;
    writeln!(out, "{heading} ({})", rows.len())?;
    for row in rows {
        let name = crate::review::safe_json(&row[label], true)?;
        let id = row["id"].as_str().ok_or(Error::Protocol)?;
        let state = row["state"].as_str().unwrap_or_default();
        let sharing = match row.get("shared").and_then(Value::as_bool) {
            Some(true) => crate::presentation::text("  shared with me", "  他人共享"),
            Some(false) => crate::presentation::text("  owned", "  本人所有"),
            None => "",
        };
        writeln!(out, "  {name}  {id}  {state}{sharing}")?;
    }
    Ok(())
}

pub(crate) fn output(result: &Value, machine: bool) -> Result<(), Error> {
    let mut out = std::io::stdout().lock();
    writeln!(out, "{}", crate::review::safe_json(result, machine)?)?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn switcher_room_title_requires_the_requested_session_and_valid_workspace() {
        let sid = "1".repeat(32);
        let item = |workspace: &str| -> Summary {
            serde_json::from_value(json!({
                "id": sid, "workspaceId": workspace, "title": "修复缓存",
                "revision": 4, "lastSeq": 5, "state": "active",
                "profileId":"rpi","profileRevision":1,"model":"local/fake"
            }))
            .unwrap()
        };
        let workspace = "2".repeat(32);
        assert_eq!(item(&workspace).title_for(&sid, None).unwrap(), "修复缓存");
        let archived = |shared| {
            let mut entry = item(&workspace);
            entry.profile_id = Some("acp".into());
            entry.state = "archived".into();
            entry.shared = shared;
            entry
        };
        let mut restored = archived(false);
        restored.profile_id = Some("rpi".into());
        assert!(!restored.editable());
        assert_eq!(restored.title_for(&sid, None).unwrap(), "修复缓存");
        assert!(!archived(false).editable());
        assert!(archived(false).retains_draft());
        assert!(!archived(true).retains_draft());
        assert_eq!(archived(false).title_for(&sid, None).unwrap(), "修复缓存");
        assert!(matches!(
            archived(true).title_for(&sid, None),
            Err(Error::Denied)
        ));
        let managed = || {
            let mut summary = item(&workspace);
            summary.project_id = Some("3".repeat(32));
            summary
        };
        assert!(managed().title_for(&sid, Some("demo")).is_err());
        assert!(
            managed()
                .title_for(&sid, Some(&format!("yiwo-{workspace}")))
                .is_ok()
        );
        assert!(matches!(
            item(&workspace).title_for(&"3".repeat(32), None),
            Err(Error::Protocol)
        ));
        assert!(matches!(
            item("invalid").title_for(&sid, None),
            Err(Error::Protocol)
        ));
    }

    #[test]
    fn switcher_activity_stays_out_of_the_cli_projection() {
        let mut row = json!({
            "id": "1".repeat(32), "workspaceId": "2".repeat(32), "title": "Review",
            "revision": 1, "lastSeq": 5, "state": "active", "shared":false, "activity":"running"
        });
        let summary: Summary = serde_json::from_value(row.clone()).unwrap();
        assert_eq!(summary.activity.as_deref(), Some("running"));
        row.as_object_mut().unwrap().remove("activity");
        assert_eq!(serde_json::to_value(summary).unwrap(), row);
    }

    #[test]
    fn switcher_rejects_invalid_activity_instead_of_treating_it_as_idle() {
        let row = json!({
            "id": "1".repeat(32), "workspaceId": "2".repeat(32), "title": "Review",
            "revision": 1, "lastSeq": 5, "state": "active", "activity": {"pending":true}
        });
        assert!(serde_json::from_value::<Summary>(row).is_err());
    }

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
