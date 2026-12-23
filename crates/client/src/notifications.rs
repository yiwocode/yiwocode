//! Project only recognized inbox metadata onto interactive and redirected output.
use crate::presentation::text as tr;
use crate::{Error, auth, sessions::id, wire::Wire};
use serde::{Deserialize, Serialize};
use std::{collections::HashSet, ffi::OsString, io::Write};
use yiwocode_protocol::checked_json;

#[derive(Clone, Copy, Deserialize, Serialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub(crate) enum Kind {
    Success,
    Failure,
    Approval,
    Input,
    Service,
    Auth,
}

#[derive(Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Alert {
    pub id: String,
    pub kind: Kind,
    pub read: bool,
    recorded_at: u64,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub session_id: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub seq: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub revision: Option<u64>,
}

impl Alert {
    pub fn label(&self) -> &'static str {
        match self.kind {
            Kind::Success => tr("Turn completed", "轮次完成"),
            Kind::Failure => tr("Turn failed or interrupted", "轮次失败或中断"),
            Kind::Input => tr("Input needed", "等待输入"),
            Kind::Approval => tr("Approval needed", "等待审批"),
            Kind::Auth => tr("Login ended. Check devices.", "登录已结束。请检查设备。"),
            Kind::Service => tr("Dispatch outcome unknown", "派发结果未知"),
        }
    }

    fn valid(&self) -> bool {
        id(&self.id)
            && self.recorded_at <= 8_640_000_000_000
            && match self.kind {
                Kind::Auth => {
                    self.session_id.is_none() && self.seq.is_none() && self.revision.is_none()
                }
                _ => {
                    self.session_id.as_deref().is_some_and(id)
                        && matches!(self.seq, Some(1..=9_007_199_254_740_991))
                        && matches!(self.revision, Some(1..=9_007_199_254_740_991))
                }
            }
    }

    pub fn line(&self) -> String {
        format!("{}   {}", self.summary(), self.id)
    }

    pub fn summary(&self) -> String {
        let status = if self.read {
            tr("read", "已读")
        } else {
            tr("unread", "未读")
        };
        format!(
            "{status}   {}   {}",
            self.label(),
            crate::presentation::recorded(self.recorded_at)
        )
    }
}

#[derive(Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Page {
    pub items: Vec<Alert>,
    pub next_cursor: Option<String>,
}

impl Page {
    fn decode(bytes: &[u8]) -> Result<Self, Error> {
        let raw = checked_json(bytes)?;
        if raw.get("nextCursor").is_none() {
            return Err(Error::Protocol);
        }
        let page: Self = serde_json::from_value(raw)?;
        let mut seen = HashSet::new();
        if page.items.len() > 50
            || !page
                .items
                .iter()
                .all(|item| item.valid() && seen.insert(&item.id))
            || page
                .next_cursor
                .as_ref()
                .is_some_and(|key| page.items.last().map(|item| &item.id) != Some(key))
        {
            return Err(Error::Protocol);
        }
        Ok(page)
    }
}

#[derive(Serialize, Deserialize)]
pub(crate) struct Receipt {
    id: String,
    read: bool,
}

impl Wire {
    pub(crate) async fn notifications(
        &self,
        token: &str,
        cursor: Option<&str>,
    ) -> Result<Page, Error> {
        let path = match cursor {
            Some(key) if id(key) => format!("notifications?cursor={key}"),
            Some(_) => return Err(Error::Protocol),
            None => "notifications".into(),
        };
        Page::decode(&self.request(&path, None, Some(token), 200).await?)
    }

    pub(crate) async fn mark_read(&self, token: &str, alert: &str) -> Result<Receipt, Error> {
        if !id(alert) {
            return Err(Error::Protocol);
        }
        // The only operation on this immutable recipient ID is a monotone mark.
        let path = format!("notifications/{alert}/read");
        let result = async {
            let bytes = self
                .exchange(&path, Some(String::new()), Some(token), 200, Some(alert))
                .await?;
            let receipt: Receipt = serde_json::from_value(checked_json(&bytes)?)?;
            if receipt.id != alert || !receipt.read {
                return Err(Error::Protocol);
            }
            Ok(receipt)
        }
        .await;
        match result {
            Ok(_) | Err(Error::Denied | Error::Status(404)) => result,
            Err(e) => Err(Error::ReadUnknown(Box::new(e))),
        }
    }
}

pub(crate) fn run(args: impl Iterator<Item = OsString>) -> Result<(), Error> {
    let args = args
        .map(|s| s.into_string().map_err(|_| Error::NotificationUsage))
        .collect::<Result<Vec<_>, _>>()?;
    let args: Vec<_> = args.iter().map(String::as_str).collect();
    let machine = args.last() == Some(&"--json");
    let args = args.strip_suffix(&["--json"]).unwrap_or(&args);
    let (args, name) = match args {
        [rest @ .., "--server", name] => (rest, Some(*name)),
        _ => (args, None),
    };
    let mut out = std::io::stdout().lock();
    match args {
        ["read", alert] if id(alert) => {
            let result = auth::once(name, async |wire, token, _| {
                wire.mark_read(token, alert).await
            })?;
            if machine {
                writeln!(out, "{}", serde_json::to_string(&result)?)?;
            } else {
                writeln!(out, "{}   {}", tr("Read", "已读"), result.id)?;
            }
        }
        ["list"] | ["list", "--cursor", _] => {
            let cursor = args.get(2).copied();
            if cursor.is_some_and(|s| !id(s)) {
                return Err(Error::NotificationUsage);
            }
            let page = auth::once(name, async |wire, token, _| {
                wire.notifications(token, cursor).await
            })?;
            if machine {
                writeln!(out, "{}", serde_json::to_string(&page)?)?;
            } else {
                for alert in page.items {
                    writeln!(
                        out,
                        "{}   {}",
                        alert.line(),
                        alert.session_id.as_deref().unwrap_or("")
                    )?;
                }
                if let Some(next) = page.next_cursor {
                    writeln!(out, "{}   {next}", tr("Next cursor", "下一页游标"))?;
                }
            }
        }
        _ => return Err(Error::NotificationUsage),
    }
    out.flush()?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn notifications_bound_ids_and_drop_unknown_fields() {
        let mut item =
            json!({"id":"a".repeat(32),"kind":"auth","recordedAt":5,"read":false,"text":"private"});
        let page = |items: serde_json::Value| {
            Page::decode(
                json!({"items":items,"nextCursor":null})
                    .to_string()
                    .as_bytes(),
            )
        };
        let valid = page(json!([item])).unwrap();
        assert!(!serde_json::to_string(&valid).unwrap().contains("private"));
        assert!(page(json!([item, item])).is_err());
        item["sessionId"] = json!("b".repeat(32));
        assert!(page(json!([item])).is_err());
        item["kind"] = json!("input");
        item["revision"] = json!(1);
        item["seq"] = json!(2);
        assert!(page(json!([item])).is_ok());
        item["id"] = json!("\u{1b}unsafe");
        assert!(page(json!([item])).is_err());
    }
}
