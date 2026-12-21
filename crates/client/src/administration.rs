//! Scoped administrative reads and single-attempt changes over the authenticated connection.
pub(crate) mod interactive;
use crate::{
    Error,
    sessions::{id, key},
    settings::Settings,
    wire::Wire,
};
use serde_json::{Value, json};
use yiwocode_protocol::checked_json;

pub(crate) enum Directory {
    Users,
    Members(String),
    Devices(String),
    Audit,
}

fn devices(owner: &str) -> Result<String, Error> {
    match owner {
        "self" => Ok("devices".into()),
        user if id(user) => Ok(format!("users/{user}/devices")),
        _ => Err(Error::ScriptUsage),
    }
}

fn role(value: &str) -> bool {
    matches!(value, "Admin" | "Member" | "Viewer")
}

fn scope(value: &str) -> bool {
    matches!(
        value,
        "view" | "execute" | "gitWrite" | "executeAndGitWrite"
    )
}

fn revision(n: u64) -> bool {
    (1..=9_007_199_254_740_991).contains(&n)
}

impl Directory {
    fn cursor(&self, raw: &str) -> bool {
        if matches!(self, Self::Audit) {
            return key(raw) && !matches!(raw, "." | "..");
        }
        id(raw)
    }

    pub fn path(&self, cursor: Option<&str>) -> Result<String, Error> {
        let mut path = match self {
            Self::Users => "users".into(),
            Self::Devices(user) => devices(user)?,
            Self::Members(project) if id(project) => format!("projects/{project}/members"),
            Self::Members(_) => return Err(Error::ScriptUsage),
            Self::Audit => "audit".into(),
        };
        if let Some(after) = cursor {
            if !self.cursor(after) {
                return Err(Error::ScriptUsage);
            }
            path.push_str("?cursor=");
            path.push_str(after);
        }
        Ok(path)
    }

    pub async fn page(
        &self,
        wire: &Wire,
        token: &str,
        cursor: Option<&str>,
    ) -> Result<Value, Error> {
        let raw = wire
            .request(&self.path(cursor)?, None, Some(token), 200)
            .await?;
        self.project(checked_json(&raw)?, &wire.server)
    }

    fn project(&self, mut response: Value, server: &str) -> Result<Value, Error> {
        if response["sharedHostRequiresTrust"] != true {
            return Err(Error::Protocol);
        }
        let mut result = json!({"sharedHostRequiresTrust":true});
        if matches!(self, Self::Members(_)) {
            let acl = response["aclRevision"]
                .as_u64()
                .filter(|n| revision(*n))
                .ok_or(Error::Protocol)?;
            result["aclRevision"] = acl.into();
        }
        let rows = response["items"]
            .as_array_mut()
            .filter(|rows| rows.len() <= 64)
            .ok_or(Error::Protocol)?;
        for row in rows.iter_mut() {
            *row = self.item(row, server)?;
        }
        let full = rows.len() == 64;
        result["items"] = response["items"].take();
        if let Some(next) = response.get("nextCursor") {
            if !full || !next.as_str().is_some_and(|s| self.cursor(s)) {
                return Err(Error::Protocol);
            }
            result["nextCursor"] = next.clone();
        } else if full {
            return Err(Error::Protocol);
        }
        Ok(result)
    }

    // Copy scalar fields individually so additive server fields cannot leak
    // passwords, session contents or nested objects into machine output.
    fn item(&self, row: &Value, server: &str) -> Result<Value, Error> {
        let text = |k: &str| row[k].as_str().ok_or(Error::Protocol);
        let identifier = |k: &str| text(k).ok().filter(|s| id(s)).ok_or(Error::Protocol);
        let flag = |k: &str| row[k].as_bool().ok_or(Error::Protocol);
        let number = |k: &str| row[k].as_u64().ok_or(Error::Protocol);
        match self {
            Self::Users if role(text("role")?) && revision(number("revision")?) => Ok(json!({
                "userId":identifier("userId")?, "username":text("username")?, "role":row["role"],
                "disabled":flag("disabled")?, "revision":row["revision"]
            })),
            Self::Members(_) if scope(text("scope")?) => Ok(json!({
                "userId":identifier("userId")?, "scope":row["scope"]
            })),
            Self::Devices(_) => Ok(json!({
                "loginId":identifier("loginId")?, "deviceId":identifier("deviceId")?,
                "current":flag("current")?, "clientKind":text("clientKind")?,
                "createdAt":number("createdAt")?, "expiresAt":number("expiresAt")?
            })),
            Self::Audit if text("serverId")? == server => {
                let mut out = json!({"eventId":identifier("eventId")?, "requestId":identifier("requestId")?,
                    "recordedAt":number("recordedAt")?, "serverId":server, "actorId":null});
                for k in ["actorId", "deviceId", "targetId", "loginId", "projectId"] {
                    if !row[k].is_null() {
                        out[k] = identifier(k)?.into();
                    }
                }
                for k in ["action", "decision", "reason", "outcome", "clientKind"] {
                    if k == "clientKind" && row.get(k).is_none() {
                        continue;
                    }
                    let code = text(k)?;
                    if !key(code) {
                        return Err(Error::Protocol);
                    }
                    out[k] = code.into();
                }
                Ok(out)
            }
            _ => Err(Error::Protocol),
        }
    }
}

pub(crate) enum Change {
    Account {
        user: String,
        role: Option<String>,
        revision: u64,
    },
    Member {
        project: String,
        user: String,
        scope: Option<String>,
        revision: u64,
    },
    Revoke {
        owner: String,
        login: String,
    },
    Settings {
        changes: serde_json::Map<String, Value>,
        revision: u64,
    },
}

impl Change {
    pub fn validate(&self, request: &str) -> Result<(), Error> {
        let valid = match self {
            Self::Account {
                user,
                role: desired,
                revision: n,
            } => id(user) && desired.as_deref().is_none_or(role) && revision(*n),
            Self::Member {
                project,
                user,
                scope: desired,
                revision: n,
            } => id(project) && id(user) && desired.as_deref().is_none_or(scope) && revision(*n),
            Self::Revoke { owner, login } => devices(owner).is_ok() && id(login),
            Self::Settings {
                changes,
                revision: n,
            } => {
                revision(*n)
                    && !changes.is_empty()
                    && changes.iter().all(|(k, v)| {
                        crate::settings::FIELDS.iter().any(|(name, _, choices)| {
                            k == name
                                && k != "history"
                                && (v.is_null()
                                    || if choices.is_empty() {
                                        v.as_u64().is_some_and(revision)
                                    } else {
                                        v.as_str().is_some_and(|s| choices.contains(&s))
                                    })
                        })
                    })
            }
        };
        if !valid || !key(request) || request.contains('.') {
            return Err(Error::ScriptUsage);
        }
        Ok(())
    }

    pub async fn apply(
        &self,
        wire: &Wire,
        token: &str,
        request: &str,
        proof: Option<&str>,
    ) -> Result<Value, Error> {
        self.validate(request)?;
        let mut ack = json!({"state":"updated","requestId":request});
        let recent = || proof.ok_or(Error::ScriptUsage);
        match self {
            Self::Account {
                user,
                role,
                revision,
            } => {
                let body = match role {
                    Some(value) => json!({"role":value}),
                    None => json!({"disabled":true}),
                };
                let raw = wire
                    .patch_protected(
                        &format!("users/{user}"),
                        token,
                        *revision,
                        request,
                        recent()?,
                        body.to_string(),
                    )
                    .await?;
                if checked_json(&raw)?["updated"] != true {
                    return Err(Error::Protocol);
                }
            }
            Self::Member {
                project,
                user,
                scope,
                revision,
            } => {
                let path = format!("projects/{project}/members/{user}");
                if let Some(scope) = scope {
                    let raw = wire
                        .put(
                            &path,
                            json!({"scope":scope}).to_string(),
                            token,
                            request,
                            Some(*revision),
                        )
                        .await?;
                    let next = checked_json(&raw)?["aclRevision"]
                        .as_u64()
                        .ok_or(Error::Protocol)?;
                    if next != revision + 1 {
                        return Err(Error::Protocol);
                    }
                    ack["aclRevision"] = next.into();
                } else {
                    wire.delete(&path, token, request, *revision).await?;
                }
            }
            Self::Revoke { owner, login } => {
                wire.revoke_device(
                    &format!("{}/{login}", devices(owner)?),
                    token,
                    request,
                    recent()?,
                )
                .await?
            }
            Self::Settings { changes, revision } => {
                let raw = wire
                    .patch_protected(
                        "settings",
                        token,
                        *revision,
                        request,
                        recent()?,
                        json!({"changes":changes}).to_string(),
                    )
                    .await?;
                let saved = Settings::decode(&raw)?;
                if saved.revision != revision + 1
                    || changes.iter().any(|(name, value)| {
                        saved.items.get(name.as_str()).is_none_or(|field| {
                            if value.is_null() {
                                field.source != "default"
                            } else {
                                field.source != "administrator" || field.value != *value
                            }
                        })
                    })
                {
                    return Err(Error::Protocol);
                }
                return Ok(serde_json::to_value(saved)?);
            }
        }
        Ok(ack)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn directory_filters_unknown_metadata_and_rejects_nested_values() -> Result<(), Error> {
        let mut page = json!({"sharedHostRequiresTrust":true,"secret":"private","items":[{
            "userId":"1".repeat(32),"username":"member","role":"Member","revision":1,"disabled":false,
            "credentials":{"password":"private"}
        }]});
        let result = Directory::Users.project(page.clone(), "server")?;
        assert!(!result.to_string().contains("private"));
        page["items"][0]["username"] = json!({"password":"private"});
        assert!(Directory::Users.project(page, "server").is_err());
        Ok(())
    }
}
