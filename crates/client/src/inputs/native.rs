//! Only advertise known safe projections. Invoke a single closed observation.
use super::Room;
use crate::Error;
use serde::Deserialize;
use serde_json::{Value, json};

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct Query {
    pub session_id: String,
    pub binding_id: String,
    pub expected_revision: u64,
    pub request_id: String,
    pub command: String,
}

impl Room<'_> {
    fn projected(&self) -> Value {
        let s = self.state;
        json!({"sessionId":s.session_id,"revision":s.revision,"bindingId":s.binding.binding_id,
        "profileId":s.binding.profile_id,"profileRevision":s.binding.profile_revision,"owner":"adapter"})
    }

    pub(crate) async fn catalog(&self) -> Result<Value, Error> {
        let data = self.call("native", None, None).await?;
        let entries = data["entries"]
            .as_array()
            .filter(|v| v.len() <= 64)
            .ok_or(Error::Protocol)?;
        let mut output = self.projected();
        if data["owner"] != "adapter" {
            return Err(Error::Protocol);
        }
        if data["state"] == "unavailable" && data["reason"] == "unsupported" && entries.is_empty() {
            output["reason"] = json!("unsupported");
        } else if data["state"] != "available" {
            return Err(Error::Protocol);
        }
        output["state"] = data["state"].clone();
        let mut checked = Vec::new();
        for row in entries {
            let name = row["name"]
                .as_str()
                .filter(|v| crate::sessions::key(v) || *v == "/status")
                .ok_or(Error::Protocol)?;
            if !matches!(
                (row["kind"].as_str(), row["status"].as_str()),
                (Some("mcp"), Some("connected"))
                    | (
                        Some("skill" | "hook" | "plugin" | "extension"),
                        Some("enabled")
                    )
                    | (Some("command"), Some("available"))
            ) {
                return Err(Error::Protocol);
            }
            checked.push(json!({"name":name,"kind":row["kind"],"status":row["status"]}));
        }
        output["entries"] = Value::Array(checked);
        Ok(output)
    }

    pub(crate) async fn status(&self, q: &Query) -> Result<Value, Error> {
        if q.command != "/status"
            || q.binding_id != self.state.binding.binding_id.as_str()
            || q.expected_revision != self.state.revision
            || q.session_id != self.session()?
        {
            return Err(Error::Conflict);
        }
        let catalog = self.catalog().await?;
        if !catalog["entries"].as_array().is_some_and(|v| {
            v.iter()
                .any(|r| r["kind"] == "command" && r["name"] == "/status")
        }) {
            return Err(Error::Status(422));
        }
        let body = json!({"command":"/status","requestId":q.request_id,"bindingId":q.binding_id,"expectedRevision":q.expected_revision});
        let data = self.call("native", Some(body.to_string()), None).await?;
        let result = &data["result"];
        if data["owner"] != "adapter"
            || data["command"] != "/status"
            || data["requestId"] != q.request_id
            || result["model"] != "deterministic"
            || !matches!(result["reasoning"].as_str(), Some("low" | "high"))
        {
            return Err(Error::Protocol);
        }
        let mut output = self.projected();
        output["state"] = json!("verified");
        output["requestId"] = json!(q.request_id);
        output["command"] = json!("/status");
        output["result"] = json!({"model":result["model"],"reasoning":result["reasoning"]});
        Ok(output)
    }
}
