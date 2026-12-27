//! One checked control-channel call. Never send the arguments as a model
//! message or accept an unsolicited result as an approved tool execution.
use super::super::{Phase, Tool};
use super::{
    Choice, ClaudeError, Error, Event, Live, Result, ToolStage, Value, Zeroizing, control, json,
    results,
};

use super::mcp;
use tokio::io::AsyncWriteExt;
use yiwocode_protocol::native::listing::{Listing, McpTool};
const STATUS:&[u8]=b"{\"type\":\"control_request\",\"request_id\":\"verify\",\"request\":{\"subtype\":\"mcp_status\"}}\n";

const ID: &str = "direct";

pub(super) enum Stage {
    Idle,
    Requested(Value),
    Reading(String),
    Reconnecting(mcp::Host),
    Verifying { host: mcp::Host, sent: usize },
    Asked,
    Received { ok: bool, text: String },
}

impl Stage {
    pub(super) fn writing(&self) -> bool {
        matches!(self,Self::Verifying{sent,..} if *sent<STATUS.len())
    }
    pub(super) async fn write(&mut self, input: &mut super::ChildStdin) -> Result<()> {
        let Self::Verifying { sent, .. } = self else {
            return Err(Error::Identity);
        };
        let n = input.write(&STATUS[*sent..]).await?;
        if n == 0 {
            return Err(Error::Identity);
        }
        *sent += n;
        Ok(())
    }
    pub(super) fn received(&self) -> bool {
        matches!(self, Self::Received { .. })
    }
}

pub(super) fn start(name: &str, input: &Value) -> Result<Zeroizing<Vec<u8>>> {
    let mut wire=Zeroizing::new(serde_json::to_vec(&json!({"type":"control_request","request_id":ID,
        "request":{"subtype":"mcp_call","tool":name,"arguments":input,"check_permissions":true,"result_not_for_model":true,"soft_error_result":true}})).map_err(ClaudeError::from)?);
    wire.push(b'\n');
    Ok(wire)
}

fn outcome(frame: &Value, approved: bool) -> Result<(bool, String)> {
    let reply = &frame["response"];
    if !approved {
        if frame["type"] == "control_response"
            && reply["request_id"] == ID
            && reply["subtype"] == "error"
            && reply["error"]
                .as_str()
                .is_some_and(|e| e.eq_ignore_ascii_case("The tool did not run: Denied by user"))
            && reply["response"].is_null()
        {
            return Ok((false, "MCP call denied".into()));
        }
        return Err(Error::Identity);
    }
    let data = control::response(frame, ID)?;
    if data["isError"] == true {
        return Ok((false, "MCP tool reported failure".into()));
    }
    if data.get("isError").is_some_and(|e| e != false) || !reply["error"].is_null() {
        return Err(Error::Identity);
    }
    let content = data["content"].as_array().ok_or(Error::Identity)?;
    let mut parts = Vec::new();
    for value in content {
        if value["type"] != "text" {
            return Err(Error::Identity);
        }
        parts.push(value["text"].as_str().ok_or(Error::Identity)?);
    }
    Ok((true, parts.join("\n")))
}

// The pinned peer omits the body for a successful void method. Always
// require a second, correlated status response before reporting success.
fn reconnected(frame: &Value) -> Result<bool> {
    let data = control::response(frame, ID)?;
    Ok(frame["response"].get("error").is_none()
        && (frame["response"].get("response").is_none() || data == &json!({})))
}
fn resource<'a>(data: &'a Value, uri: &str) -> Result<&'a str> {
    let [entry] = data["contents"]
        .as_array()
        .ok_or(Error::Identity)?
        .as_slice()
    else {
        return Err(Error::Identity);
    };
    if entry["uri"] != uri
        || !matches!(
            entry["mimeType"].as_str(),
            Some("text/plain" | "text/html" | "text/html;profile=mcp-app")
        )
        || !entry["blob"].is_null()
    {
        return Err(Error::Identity);
    }
    entry["text"].as_str().ok_or(Error::Identity)
}

impl Live {
    pub(super) async fn begin_connection(&mut self, text: &str) -> Result<()> {
        let item = self
            .choice
            .as_ref()
            .and_then(Choice::mcp)
            .filter(|item| item.name == text)
            .ok_or(Error::Identity)?;
        let (server, _) = McpTool::parts(&item.name).ok_or(Error::Identity)?;
        let host = mcp::load(&self.workspace, &self.rpc.session)
            .await?
            .filter(|host| host.includes(item))
            .ok_or(Error::Identity)?;
        let request = if matches!(self.choice, Some(Choice::McpRead(_))) {
            let uri = item.resource.as_ref().ok_or(Error::Identity)?;
            self.direct = Stage::Reading(uri.clone());
            json!({"subtype":"mcp_read_resource","serverName":server,"uri":uri})
        } else {
            self.direct = Stage::Reconnecting(host);
            json!({"subtype":"mcp_reconnect","serverName":server})
        };
        let mut wire = serde_json::to_vec(
            &json!({"type":"control_request","request_id":ID,"request":request}),
        )
        .map_err(ClaudeError::from)?;
        wire.push(b'\n');
        self.send(&wire).await?;
        self.pending.push_back(Event::Started(self.turn.clone()));
        Ok(())
    }

    pub(super) fn direct_frame(&mut self, frame: &mut Value) -> Result<Option<Event>> {
        match &self.direct {
            Stage::Reading(uri) => {
                let raw = resource(control::response(frame, ID)?, uri)?;
                self.direct = Stage::Received {
                    ok: true,
                    text: format!("MCP resource · {uri}\n{raw}"),
                };
                Ok(None)
            }
            Stage::Reconnecting(_) => {
                if !reconnected(frame)? {
                    return Err(Error::Identity);
                }
                let Stage::Reconnecting(host) = std::mem::replace(&mut self.direct, Stage::Idle)
                else {
                    return Err(Error::Identity);
                };
                self.direct = Stage::Verifying { host, sent: 0 };
                Ok(None)
            }
            Stage::Verifying { host, sent } if *sent == STATUS.len() => {
                let item = self
                    .choice
                    .as_ref()
                    .and_then(Choice::mcp)
                    .ok_or(Error::Identity)?;
                let state = host.listing(control::response(frame, "verify")?)?;
                if !matches!(state,Listing::Mcp{tools} if tools.contains(item)) {
                    return Err(Error::Identity);
                }
                self.direct = Stage::Received {
                    ok: true,
                    text: format!("MCP reconnected · {} available in this process", item.name),
                };
                Ok(None)
            }
            Stage::Requested(input)
                if frame["type"] == "control_request" && self.rpc.phase == Phase::Init =>
            {
                let Some(Choice::McpCall(item)) = &self.choice else {
                    return Err(Error::Identity);
                };
                let id = &frame["request"]["tool_use_id"];
                self.rpc.tool = Some(Tool::direct(id, &item.name, input)?);
                self.rpc.phase = Phase::Permission;
                let event = self.rpc.request(frame)?.ok_or(Error::Identity)?;
                self.direct = Stage::Asked;
                self.tool_event(event, frame).map(Some)
            }
            Stage::Asked if self.rpc.phase == Phase::Sent => {
                let approved = self.rpc.tool.as_ref().ok_or(Error::Identity)?.unconfirmed();
                let (ok, text) = outcome(frame, approved)?;
                self.direct = Stage::Received { ok, text };
                Ok(None)
            }
            _ => Err(Error::Identity),
        }
    }

    pub(super) fn finish_direct(&mut self) -> Result<Event> {
        let Stage::Received { ok, text } = &self.direct else {
            return Err(Error::Identity);
        };
        let body = results::visible(text, &self.workspace);
        if matches!(
            self.choice,
            Some(Choice::McpRead(_) | Choice::McpReconnect(_))
        ) {
            self.pending.push_back(Event::Completed(None));
            return Ok(Event::Tool {
                ordinal: 1,
                stage: ToolStage::Snapshot("Claude Code"),
                text: body,
            });
        }
        let ticket = self.ticket.take().ok_or(Error::Identity)?;
        self.pending.push_back(Event::Tool {
            ordinal: self.ordinal,
            stage: if *ok {
                ToolStage::Completed(None)
            } else {
                ToolStage::Failed
            },
            text: body,
        });
        self.pending.push_back(if *ok {
            Event::Completed(None)
        } else {
            Event::Failed
        });
        Ok(Event::Resolved(ticket.key))
    }
}

#[test]
fn claude_direct_call_needs_both_a_local_decision_and_its_matching_control_result() {
    let frame = json!({"type":"control_response","response":{"subtype":"success","request_id":ID,"response":{"content":[{"type":"text","text":"ok"}]}}});
    assert_eq!(outcome(&frame, true).unwrap(), (true, "ok".into()));
    assert!(outcome(&frame, false).is_err());
    let mut denied = json!({"type":"control_response","response":{"subtype":"error","request_id":ID,"error":"The tool did not run: Denied by user"}});
    assert!(outcome(&denied, true).is_err());
    assert!(!outcome(&denied, false).unwrap().0);
    denied["response"]["request_id"] = json!("other");
    assert!(outcome(&denied, false).is_err());
    let req: Value = serde_json::from_slice(&start("mcp__a__x", &json!({})).unwrap()).unwrap();
    assert_eq!(req["request"]["check_permissions"], true);
    assert_eq!(req["request"]["result_not_for_model"], true);
}

#[test]
fn claude_reconnect_allows_an_omitted_void_body_only_on_the_matching_success() {
    let mut frame =
        json!({"type":"control_response","response":{"request_id":ID,"subtype":"success"}});
    assert!(reconnected(&frame).unwrap());
    frame["response"]["response"] = json!({"state":"unverified"});
    assert!(!reconnected(&frame).unwrap());
    frame["response"]["response"] = json!({});
    assert!(reconnected(&frame).unwrap());
    frame["response"]["request_id"] = json!("other");
    assert!(reconnected(&frame).is_err());
}

#[test]
fn claude_resource_needs_the_exact_registered_uri_and_inert_text() {
    let uri = "ui://atlas/receipt";
    let mut reply = json!({"contents":[{"uri":uri,"mimeType":"text/plain","text":"ok"}]});
    assert_eq!(resource(&reply, uri).unwrap(), "ok");
    assert!(resource(&reply, "ui://atlas/other").is_err());
    reply["contents"][0]["blob"] = json!("private");
    assert!(resource(&reply, uri).is_err());
}
