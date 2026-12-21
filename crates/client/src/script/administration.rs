//! Strict input for one page or one confirmed administration change.
use super::{Error, Text, Value, Wire, json, parse, present_string};
use crate::administration::{Change, Directory};
use serde::Deserialize;
use yiwocode_protocol::http::OverrideFields;

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct List {
    #[serde(default, deserialize_with = "present_string")]
    cursor: Option<String>,
    #[serde(default, deserialize_with = "present_string")]
    project_id: Option<String>,
    #[serde(default, deserialize_with = "present_string")]
    user_id: Option<String>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Account {
    request_id: String,
    confirm: bool,
    recent_auth: Text,
    expected_revision: u64,
    user_id: String,
    #[serde(default, deserialize_with = "present_string")]
    role: Option<String>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Membership {
    request_id: String,
    confirm: bool,
    expected_revision: u64,
    project_id: String,
    user_id: String,
    #[serde(default, deserialize_with = "present_string")]
    scope: Option<String>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Revoke {
    request_id: String,
    confirm: bool,
    recent_auth: Text,
    user_id: String,
    login_id: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Update {
    request_id: String,
    confirm: bool,
    recent_auth: Text,
    expected_revision: u64,
    changes: OverrideFields,
}

pub(super) enum Request {
    Read(Directory, Option<String>),
    Write(Change, String, Option<Text>),
}

impl Request {
    pub fn decode(name: &str, raw: &str) -> Result<Self, Error> {
        let (change, request, confirm, proof) = match name {
            "user-list" | "member-list" | "device-list" | "audit" => {
                let list: List = parse(raw)?;
                let query = match (name, list.project_id, list.user_id) {
                    ("user-list", None, None) => Directory::Users,
                    ("member-list", Some(project), None) => Directory::Members(project),
                    ("device-list", None, Some(user)) => Directory::Devices(user),
                    ("audit", None, None) => Directory::Audit,
                    _ => return Err(Error::ScriptUsage),
                };
                query.path(list.cursor.as_deref())?;
                return Ok(Self::Read(query, list.cursor));
            }
            "user-role" | "user-disable" => {
                let a: Account = parse(raw)?;
                if a.role.is_some() != (name == "user-role") {
                    return Err(Error::ScriptUsage);
                }
                (
                    Change::Account {
                        user: a.user_id,
                        role: a.role,
                        revision: a.expected_revision,
                    },
                    a.request_id,
                    a.confirm,
                    Some(a.recent_auth),
                )
            }
            "member-grant" | "member-remove" => {
                let m: Membership = parse(raw)?;
                if m.scope.is_some() != (name == "member-grant") {
                    return Err(Error::ScriptUsage);
                }
                (
                    Change::Member {
                        project: m.project_id,
                        user: m.user_id,
                        scope: m.scope,
                        revision: m.expected_revision,
                    },
                    m.request_id,
                    m.confirm,
                    None,
                )
            }
            "device-revoke" => {
                let r: Revoke = parse(raw)?;
                (
                    Change::Revoke {
                        owner: r.user_id,
                        login: r.login_id,
                    },
                    r.request_id,
                    r.confirm,
                    Some(r.recent_auth),
                )
            }
            "settings-update" => {
                let u: Update = parse(raw)?;
                (
                    Change::Settings {
                        changes: u.changes.0,
                        revision: u.expected_revision,
                    },
                    u.request_id,
                    u.confirm,
                    Some(u.recent_auth),
                )
            }
            _ => return Err(Error::ScriptUsage),
        };
        if !confirm
            || proof.as_ref().is_some_and(|p| {
                !p.as_str().split_once('.').is_some_and(|(until, secret)| {
                    until.parse::<u64>().is_ok()
                        && secret.len() == 64
                        && secret.bytes().all(|b| b.is_ascii_hexdigit())
                })
            })
        {
            return Err(Error::ScriptUsage);
        }
        change.validate(&request)?;
        Ok(Self::Write(change, request, proof))
    }

    pub async fn run(self, wire: &Wire, token: &str) -> Result<(Value, u8), Error> {
        match self {
            Self::Read(query, cursor) => match query.page(wire, token, cursor.as_deref()).await {
                Ok(page) => Ok((page, 0)),
                Err(Error::Status(400)) => Err(Error::ScriptUsage),
                Err(error) => Err(error),
            },
            Self::Write(change, request, proof) => match change
                .apply(wire, token, &request, proof.as_ref().map(Text::as_str))
                .await
            {
                Ok(value) => Ok((value, 0)),
                Err(Error::Status(400)) => Err(Error::ScriptUsage),
                Err(
                    e @ (Error::Conflict | Error::Denied | Error::RateLimited | Error::Status(404)),
                ) => Err(e),
                Err(_) => Ok((json!({"state":"unknown","requestId":request}), 6)),
            },
        }
    }
}
