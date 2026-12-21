//! Server policy shared by the interactive and scripted clients. Project
//! only recognized metadata. Never forward opaque fields to the terminal.
use crate::{Error, auth, wire::Wire};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::{collections::BTreeMap, ffi::OsString, io::Write};
use yiwocode_protocol::checked_json;

pub(crate) const FIELDS: [(&str, &str, &[&str]); 9] = [
    ("activeTurns", "nextAdmission", &[]),
    ("residentAgents", "nextAdmission", &[]),
    ("idleMinutes", "nextIdleCheck", &[]),
    ("disconnect", "lastDisconnect", &["continue", "interrupt"]),
    ("disconnectGraceSeconds", "lastDisconnect", &[]),
    ("approval", "nextApproval", &["wait", "deny"]),
    ("approvalTimeoutMinutes", "nextApproval", &[]),
    (
        "restart",
        "nextRestart",
        &["resumeRecoverable", "historyOnly"],
    ),
    ("history", "fixed", &["longTerm"]),
];

#[derive(Deserialize, Serialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Field {
    pub value: Value,
    pub default: Value,
    pub effective: Value,
    pub activation: String,
    pub editable: bool,
    pub source: String,
    effective_source: String,
    enforced: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub host_max: Option<u16>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub min: Option<u16>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub max: Option<u16>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub choices: Vec<String>,
}

impl Field {
    fn valid(&self, key: &str, activation: &str, allowed: &[&str]) -> bool {
        if self.activation != activation
            || !matches!(self.source.as_str(), "default" | "administrator")
            || self.source == "default" && self.value != self.default
            || !matches!(
                self.effective_source.as_str(),
                "default" | "administrator" | "host" | "inactive"
            )
            || (self.effective_source == "inactive") != self.effective.is_null()
            || self.enforced && self.effective.is_null()
            || self.effective_source == "host"
                && (self.host_max.is_none()
                    || self.effective.as_u64() != self.host_max.map(u64::from))
        {
            return false;
        }
        let mut values = [&self.value, &self.default]
            .into_iter()
            .chain((!self.effective.is_null()).then_some(&self.effective));
        if allowed.is_empty() {
            let (Some(min), Some(max)) = (self.min, self.max) else {
                return false;
            };
            return min > 0
                && min <= max
                && self.choices.is_empty()
                && self.host_max.is_none_or(|host| {
                    matches!(key, "activeTurns" | "residentAgents")
                        && (min..=max).contains(&host)
                        && self.effective.as_u64().is_some_and(|n| n <= host.into())
                })
                && values.all(|v| {
                    v.as_u64()
                        .is_some_and(|n| (u64::from(min)..=u64::from(max)).contains(&n))
                });
        }
        if self.host_max.is_some() || self.min.is_some() || self.max.is_some() {
            return false;
        }
        if key == "history" {
            return !self.editable && self.choices.is_empty() && values.all(|v| v == "longTerm");
        }
        self.choices.len() == allowed.len()
            && allowed.iter().all(|s| self.choices.iter().any(|v| v == s))
            && values.all(|v| v.as_str().is_some_and(|s| allowed.contains(&s)))
    }

    pub fn range(&self) -> String {
        match (self.min, self.max) {
            (Some(min), Some(max)) => format!(
                "{min}..{max}{}",
                self.host_max
                    .map_or_else(String::new, |n| format!("   Host limit {n}"))
            ),
            _ if self.choices.is_empty() => "read only".into(),
            _ => self.choices.join(" / "),
        }
    }

    pub fn projected(&self, change: &Value) -> Result<u64, Error> {
        if change.is_null() {
            return self
                .host_max
                .map(u64::from)
                .or_else(|| self.default.as_u64())
                .ok_or(Error::Protocol);
        }
        let n = change.as_u64().ok_or(Error::Protocol)?;
        Ok(self.host_max.map_or(n, |host| n.min(host.into())))
    }
}

pub(crate) fn display(v: &Value) -> String {
    v.as_str().map_or_else(|| v.to_string(), str::to_owned)
}

#[derive(Serialize, PartialEq)]
pub(crate) struct Settings {
    pub revision: u64,
    scope: String,
    pub items: BTreeMap<&'static str, Field>,
}

impl Settings {
    pub fn decode(bytes: &[u8]) -> Result<Self, Error> {
        #[derive(Deserialize)]
        struct Response {
            revision: u64,
            scope: String,
            items: BTreeMap<String, Value>,
        }
        let Response {
            revision,
            scope,
            items: mut raw,
        } = serde_json::from_value(checked_json(bytes)?)?;
        if scope != "server" || !(1..=9_007_199_254_740_991).contains(&revision) {
            return Err(Error::Protocol);
        }
        let mut items = BTreeMap::new();
        for (key, activation, allowed) in FIELDS {
            let field: Field = serde_json::from_value(raw.remove(key).ok_or(Error::Protocol)?)?;
            if !field.valid(key, activation, allowed) {
                return Err(Error::Protocol);
            }
            items.insert(key, field);
        }
        Ok(Self {
            revision,
            scope,
            items,
        })
    }
}

impl Wire {
    pub(crate) async fn settings(&self, token: &str) -> Result<Settings, Error> {
        Settings::decode(&self.request("settings", None, Some(token), 200).await?)
    }
}

pub(crate) fn run(args: impl Iterator<Item = OsString>) -> Result<(), Error> {
    let args = args
        .map(|s| s.into_string().map_err(|_| Error::SettingsUsage))
        .collect::<Result<Vec<_>, _>>()?;
    let args: Vec<_> = args.iter().map(String::as_str).collect();
    let name = match args.strip_suffix(&["--json"]).unwrap_or(&args) {
        [] => None,
        ["--server", name] => Some(*name),
        _ => return Err(Error::SettingsUsage),
    };
    let view = auth::once(name, async |wire, token, _| wire.settings(token).await)?;
    let mut out = std::io::stdout().lock();
    if args.last() == Some(&"--json") {
        writeln!(out, "{}", serde_json::to_string(&view)?)?;
    } else {
        writeln!(
            out,
            "{} {}",
            crate::presentation::text("Server settings   revision", "服务设置   版本"),
            view.revision
        )?;
        for (key, item) in view.items {
            writeln!(
                out,
                "{}",
                ui_format!(
                    "{key}   Saved {} ({})   Effective {} ({})   Default {}   {}   {}",
                    "{key}   保存值 {} ({})   生效值 {} ({})   默认值 {}   {}   {}",
                    display(&item.value),
                    item.source,
                    display(&item.effective),
                    item.effective_source,
                    display(&item.default),
                    item.range(),
                    item.activation
                )
            )?;
        }
    }
    out.flush()?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn settings_check_limits_sources_and_terminal_labels() {
        let mut data = serde_json::json!({"value":4,"default":4,"effective":8,"activation":"nextAdmission","editable":true,"source":"default","effectiveSource":"host","enforced":true,"hostMax":8,"min":1,"max":8});
        let field: Field = serde_json::from_value(data.clone()).unwrap();
        assert!(field.valid("activeTurns", "nextAdmission", &[]));
        assert_eq!(field.projected(&Value::Null).unwrap(), 8);
        assert_eq!(field.projected(&Value::from(4)).unwrap(), 4);
        for (key, v) in [
            ("min", Value::from(9)),
            ("source", Value::from("\x1b[31m")),
            ("effective", Value::from(4)),
            ("activation", Value::from("unknown")),
        ] {
            let old = data[key].take();
            data[key] = v;
            let bad: Field = serde_json::from_value(data.clone()).unwrap();
            assert!(!bad.valid("activeTurns", "nextAdmission", &[]));
            data[key] = old;
        }
    }
}
