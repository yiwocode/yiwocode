//! One-shot history operations shared by the command and keyboard clients.
//! Only project public metadata, never raw native records or launch options.
use super::{Error, Value, Wire, id, json, key};
use serde::{Deserialize, Serialize};

const MAX: u64 = 9_007_199_254_740_991;

pub(crate) fn member(s: &str) -> bool {
    (1..=128).contains(&s.len())
        && s.bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-'))
}
fn selector(s: &str) -> bool {
    s.len() == 64
        && s.bytes()
            .all(|b| b.is_ascii_hexdigit() && !b.is_ascii_uppercase())
}

#[derive(Deserialize, Serialize)]
pub(crate) struct History {
    pub id: String,
    pub source: String,
    pub state: String,
    pub fixture: bool,
    #[serde(flatten, skip_serializing_if = "Option::is_none")]
    pub preview: Option<Preview>,
}

#[derive(Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Preview {
    pub title: String,
    pub updated_at: u64,
    pub root: String,
    pub note: String,
    pub model: String,
    pub session_id: Option<String>,
}
#[derive(Deserialize, Serialize)]
pub(crate) struct Histories {
    pub items: Vec<History>,
}
#[derive(Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Import {
    pub session_id: String,
    item_count: u64,
}
#[derive(Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct View {
    pub user_id: String,
    pub(crate) scope: String,
    pub(crate) approve: bool,
}
#[derive(Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Members {
    #[serde(default)]
    pub imported: bool,
    pub acl_revision: u64,
    pub items: Vec<View>,
}

#[derive(Clone)]
pub(crate) enum Change {
    Archive,
    Reopen,
    Resume,
    Share(String),
    Revoke(String),
}

impl Change {
    pub(crate) fn name(&self) -> &'static str {
        match self {
            Self::Archive => "archive",
            Self::Reopen => "reopen",
            Self::Resume => "resume",
            Self::Share(_) => "share",
            Self::Revoke(_) => "revoke",
        }
    }
    pub(crate) fn member(&self) -> Option<&str> {
        match self {
            Self::Share(s) | Self::Revoke(s) => Some(s),
            _ => None,
        }
    }
}

pub(super) enum Command<'a> {
    Discover(&'a str),
    Import(&'a str, &'a str, &'a str, &'a str),
    Members(&'a str),
    Change(&'a str, Change, u64, &'a str),
}
impl<'a> Command<'a> {
    pub(super) fn parse(args: &[&'a str]) -> Result<Self, Error> {
        match args {
            ["histories", project] if id(project) => Ok(Self::Discover(project)),
            [
                "import",
                project,
                entry,
                "--workspace",
                workspace,
                "--key",
                k,
            ] if id(project) && id(workspace) && selector(entry) && key(k) => {
                Ok(Self::Import(project, entry, workspace, k))
            }
            ["members", sid] if id(sid) => Ok(Self::Members(sid)),
            [action, sid, targets @ .., "--revision", rev, "--key", k] if id(sid) && key(k) => {
                let change = match (*action, targets) {
                    ("archive", []) => Change::Archive,
                    ("reopen", []) => Change::Reopen,
                    ("resume", []) => Change::Resume,
                    ("share", [s]) if member(s) => Change::Share((*s).into()),
                    ("revoke", [s]) if member(s) => Change::Revoke((*s).into()),
                    _ => return Err(Error::SessionUsage),
                };
                let revision = rev
                    .parse::<u64>()
                    .ok()
                    .filter(|n| (1..MAX).contains(n))
                    .ok_or(Error::SessionUsage)?;
                Ok(Self::Change(sid, change, revision, k))
            }
            _ => Err(Error::SessionUsage),
        }
    }
    pub(super) async fn run(self, wire: &Wire, token: &str) -> Result<Value, Error> {
        Ok(match self {
            Self::Discover(project) => serde_json::to_value(wire.histories(token, project).await?)?,
            Self::Import(project, entry, workspace, k) => serde_json::to_value(
                wire.import(token, project, entry, workspace, k, None)
                    .await?,
            )?,
            Self::Members(sid) => serde_json::to_value(wire.members(token, sid).await?)?,
            Self::Change(sid, change, revision, k) => {
                wire.change_session(token, sid, &change, revision, k)
                    .await?
            }
        })
    }
}

impl Wire {
    pub(crate) async fn histories(&self, token: &str, project: &str) -> Result<Histories, Error> {
        let raw = self
            .request(
                &format!("projects/{project}/histories"),
                None,
                Some(token),
                200,
            )
            .await?;
        let list: Histories = yiwocode_protocol::http::decode(1, &raw)?;
        let mut seen = std::collections::HashSet::new();
        if list.items.len() > 48
            || list.items.iter().any(|h| {
                let valid = match (&h.preview, h.source.as_str(), h.fixture) {
                    (None, "fixture-a" | "fixture-b", true) => list.items.len() <= 4,
                    (Some(p), "rpi" | "claude", false) => {
                        p.session_id.is_none() && h.state != "unsupported" && !p.title.is_empty()
                    }
                    (Some(p), "acp", false) => {
                        p.session_id.as_deref().is_some_and(id)
                            && h.state == "unsupported"
                            && !p.title.is_empty()
                    }
                    _ => false,
                };
                !valid
                    || !selector(&h.id)
                    || !seen.insert(&h.id)
                    || !matches!(
                        h.state.as_str(),
                        "available" | "external" | "unverified" | "unsupported"
                    )
            })
        {
            return Err(Error::Protocol);
        }
        Ok(list)
    }

    pub(crate) async fn import(
        &self,
        token: &str,
        project: &str,
        entry: &str,
        workspace: &str,
        k: &str,
        source: Option<&str>,
    ) -> Result<Import, Error> {
        let raw = self
            .put(
                &format!("projects/{project}/histories/{entry}"),
                json!({"workspaceId":workspace}).to_string(),
                token,
                k,
                None,
            )
            .await?;
        let receipt: Import = yiwocode_protocol::http::decode(1, &raw)?;
        if !id(&receipt.session_id) || !(1..=20).contains(&receipt.item_count) {
            return Err(Error::Protocol);
        }
        let raw = self
            .request(
                &format!("sessions/{}", receipt.session_id),
                None,
                Some(token),
                200,
            )
            .await?;
        let detail: super::Summary = yiwocode_protocol::http::decode(1, &raw)?;
        detail.check()?;
        if detail.id != receipt.session_id
            || detail.workspace_id != workspace
            || !import_profile(source, detail.profile_id.as_deref())
            || detail.shared
        {
            return Err(Error::Protocol);
        }
        Ok(receipt)
    }

    pub(crate) async fn members(&self, token: &str, sid: &str) -> Result<Members, Error> {
        let raw = self
            .request(&format!("sessions/{sid}/members"), None, Some(token), 200)
            .await?;
        let list: Members = yiwocode_protocol::http::decode(1, &raw)?;
        let mut seen = std::collections::HashSet::new();
        if !(1..=MAX).contains(&list.acl_revision)
            || list.items.len() > 100
            || list.items.iter().any(|v| {
                !member(&v.user_id)
                    || !seen.insert(&v.user_id)
                    || v.scope != "control" && (v.scope != "view" || v.approve)
            })
        {
            return Err(Error::Protocol);
        }
        Ok(list)
    }

    pub(crate) async fn change_session(
        &self,
        token: &str,
        sid: &str,
        change: &Change,
        revision: u64,
        k: &str,
    ) -> Result<Value, Error> {
        if !(1..MAX).contains(&revision) {
            return Err(Error::Conflict);
        }
        let next = revision + 1;
        if let Some(target) = change.member() {
            if !member(target) {
                return Err(Error::SessionUsage);
            }
            let path = format!("sessions/{sid}/members/{target}");
            if matches!(change, Change::Revoke(_)) {
                self.delete(&path, token, k, revision).await?;
                return Ok(json!({"revoked":true}));
            }
            let raw = self
                .put(
                    &path,
                    json!({"scope":"view","approve":false}).to_string(),
                    token,
                    k,
                    Some(revision),
                )
                .await?;
            let data: Value = yiwocode_protocol::http::decode(1, &raw)?;
            if data["aclRevision"] != next {
                return Err(Error::Protocol);
            }
            return Ok(json!({"aclRevision":next}));
        }
        let raw = self
            .put(
                &format!("sessions/{sid}/state"),
                json!({"action":change.name()}).to_string(),
                token,
                k,
                Some(revision),
            )
            .await?;
        let data: Value = yiwocode_protocol::http::decode(1, &raw)?;
        let state = if matches!(change, Change::Archive) {
            "archived"
        } else {
            "active"
        };
        if data["revision"] != next || data["state"] != state {
            return Err(Error::Protocol);
        }
        Ok(json!({"state":state,"revision":next}))
    }
}

#[test]
fn invalid_session_routes_and_keys_are_rejected_before_login() {
    let sid = "e".repeat(32);
    for target in ["..", "a/b", "member?", "a\r\n", ""] {
        assert!(Command::parse(&["share", &sid, target, "--revision", "1", "--key", "k"]).is_err());
    }
    assert!(
        Command::parse(&[
            "import",
            &sid,
            &"A".repeat(64),
            "--workspace",
            &sid,
            "--key",
            "k"
        ])
        .is_err()
    );
    assert!(Command::parse(&["resume", &sid, "--revision", "0", "--key", "k"]).is_err());
}

fn import_profile(source: Option<&str>, profile: Option<&str>) -> bool {
    matches!(
        (source, profile),
        (None, Some("rpi-history" | "rpi" | "claude"))
            | (Some("fixture-a" | "fixture-b"), Some("rpi-history"))
            | (Some("rpi"), Some("rpi"))
            | (Some("claude"), Some("claude"))
    )
}
#[test]
fn history_import_checks_the_selected_source() {
    assert!(import_profile(Some("claude"), Some("claude")));
    for other in ["rpi", "rpi-history", "acp", "other"] {
        assert!(!import_profile(Some("claude"), Some(other)));
        assert!(!import_profile(Some(other), Some("claude")));
    }
}
