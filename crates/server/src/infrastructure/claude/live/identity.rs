//! Check what the running peer reports, independently of the earlier host probe.
use super::{Error, Path, Purpose, Result, Value, json};

pub(super) fn verify(
    frame: &Value,
    workspace: &Path,
    model: &str,
    purpose: Purpose,
    shell: bool,
) -> Result<()> {
    // The local Messages endpoint uses title case only on response messages.
    let response = |id: &Value| {
        id == model
            || (model == crate::domain::native::DEEPSEEK_MODEL && id == "DeepSeek-V4.1-Flash-1214")
    };
    let transfer = purpose == Purpose::Transfer;
    let matches = match frame["type"].as_str() {
        Some("system") if frame["subtype"] == "init" => {
            frame["model"] == model
                && frame["apiKeySource"] == "ANTHROPIC_API_KEY"
                && frame["permissionMode"] == "default"
                && frame["tools"]
                    == if transfer {
                        json!([])
                    } else {
                        json!(
                            super::process::tools(purpose, shell)
                                .split(',')
                                .collect::<Vec<_>>()
                        )
                    }
                && frame["mcp_servers"] == json!([])
                && frame["cwd"].as_str().map(Path::new) == Some(workspace)
        }
        Some("stream_event")
            if transfer
                && frame["event"]["type"] == "content_block_start"
                && frame["event"]["content_block"]["type"] == "tool_use" =>
        {
            false
        }
        Some("stream_event") if frame["event"]["type"] == "message_start" => {
            response(&frame["event"]["message"]["model"])
        }
        Some("assistant") => response(&frame["message"]["model"]),
        Some("result") => frame["modelUsage"].as_object().is_some_and(|models| {
            models.len() == 1
                && models
                    .get(model)
                    .is_some_and(|v| v["canonicalModel"] == model && v["provider"] == "firstParty")
        }),
        _ => true,
    };
    if matches {
        Ok(())
    } else {
        Err(Error::Identity)
    }
}

#[test]
fn reject_contradictory_native_identity() {
    use crate::domain::native::{CLAUDE_MODEL, DEEPSEEK_MODEL};
    let normal = Purpose::Conversation { resume: false };
    let workspace = Path::new("/repo");
    let reply = json!({"type":"assistant","message":{"model":"DeepSeek-V4.1-Flash-1214"}});
    assert!(verify(&reply, workspace, DEEPSEEK_MODEL, normal, true).is_ok());
    assert!(verify(&reply, workspace, CLAUDE_MODEL, normal, true).is_err());
    let mut init = json!({"type":"system","subtype":"init","cwd":"/repo","tools":["AskUserQuestion","Bash","Edit","Read","Write"],"permissionMode":"default",
        "model":CLAUDE_MODEL,"apiKeySource":"ANTHROPIC_API_KEY","mcp_servers":[]});
    assert!(verify(&init, workspace, CLAUDE_MODEL, normal, true).is_ok());
    assert!(verify(&init, workspace, CLAUDE_MODEL, Purpose::Transfer, false).is_err());
    init["tools"] = json!([]);
    assert!(verify(&init, workspace, CLAUDE_MODEL, Purpose::Transfer, false).is_ok());
    assert!(verify(&init, workspace, CLAUDE_MODEL, normal, true).is_err());
    let tool = json!({"type":"stream_event","event":{"type":"content_block_start","content_block":{"type":"tool_use"}}});
    assert!(verify(&tool, workspace, CLAUDE_MODEL, Purpose::Transfer, false).is_err());
    init["tools"] = json!(["AskUserQuestion", "Bash", "Edit", "Read", "Write"]);
    init["apiKeySource"] = json!("other");
    for frame in [
        init,
        json!({"type":"stream_event","event":{"type":"message_start","message":{"model":"other"}}}),
        json!({"type":"assistant","message":{"model":"other"}}),
        json!({"type":"result","modelUsage":{(CLAUDE_MODEL):{"canonicalModel":"other","provider":"firstParty"}}}),
        json!({"type":"result","modelUsage":{(CLAUDE_MODEL):{"canonicalModel":CLAUDE_MODEL,"provider":"other"}}}),
    ] {
        assert!(verify(&frame, workspace, CLAUDE_MODEL, normal, true).is_err());
    }
}
