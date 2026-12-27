//! Check what the running peer reports, independently of the earlier host probe.
use super::{Error, Path, Purpose, Result, Value, json};

pub(super) fn verify(
    frame: &Value,
    workspace: &Path,
    model: &str,
    purpose: Purpose,
    shell: bool,
    choice: Option<&super::Choice>,
) -> Result<()> {
    // The local Messages endpoint uses title case only on response messages.
    let response = |id: &Value| {
        id == model || (model == "deepseek-v4.1-flash-1214" && id == "DeepSeek-V4.1-Flash-1214")
    };
    let transfer = purpose == Purpose::Transfer;
    let mode = if matches!(choice, Some(super::Choice::PermissionMode(_))) {
        "plan"
    } else {
        "default"
    };
    let matches = match frame["type"].as_str() {
        Some("system") if frame["subtype"] == "init" => {
            frame["model"] == model
                && frame["apiKeySource"] == super::process::key_source()
                && frame["permissionMode"] == mode
                && !matches!(choice,Some(super::Choice::OutputStyle(style)) if frame["output_style"]!=*style)
                && frame["tools"]
                    == if transfer {
                        json!([])
                    } else if matches!(choice, Some(super::Choice::Delegate(_))) {
                        // 2.1.353 uses Task in init and Agent in the tool calls.
                        json!(["Task"])
                    } else {
                        let mut tools = super::process::tools(purpose, shell, choice);
                        if matches!(choice, Some(super::Choice::OutputFields(_))) {
                            tools.push("StructuredOutput");
                            tools.sort_unstable();
                        }
                        json!(tools)
                    }
                && frame["mcp_servers"]
                    == if let Some(super::Choice::McpTool(item)) = choice {
                        let (server, _) =
                            yiwocode_protocol::native::listing::McpTool::parts(&item.name)
                                .ok_or(Error::Identity)?;
                        json!([{"name":server,"status":"connected","source":"dynamic"}])
                    } else {
                        json!([])
                    }
                && frame["cwd"].as_str().map(Path::new) == Some(workspace)
        }
        Some("system") if frame["subtype"] == "status" && !frame["permissionMode"].is_null() => {
            frame["permissionMode"] == mode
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
    const CLAUDE_MODEL: &str = "claude-sonnet-4-6";
    const DEEPSEEK_MODEL: &str = "deepseek-v4.1-flash-1214";
    let normal = Purpose::Conversation { resume: false };
    let workspace = Path::new("/repo");
    let reply = json!({"type":"assistant","message":{"model":"DeepSeek-V4.1-Flash-1214"}});
    assert!(verify(&reply, workspace, DEEPSEEK_MODEL, normal, true, None).is_ok());
    assert!(verify(&reply, workspace, CLAUDE_MODEL, normal, true, None).is_err());
    let mut init = json!({"type":"system","subtype":"init","cwd":"/repo","tools":["AskUserQuestion","Bash","Edit","Read","Write"],"permissionMode":"default",
        "model":CLAUDE_MODEL,"apiKeySource":"ANTHROPIC_API_KEY","mcp_servers":[]});
    assert!(verify(&init, workspace, CLAUDE_MODEL, normal, true, None).is_ok());
    assert!(
        verify(
            &init,
            workspace,
            CLAUDE_MODEL,
            Purpose::Transfer,
            false,
            None
        )
        .is_err()
    );
    init["tools"] = json!([]);
    assert!(
        verify(
            &init,
            workspace,
            CLAUDE_MODEL,
            Purpose::Transfer,
            false,
            None
        )
        .is_ok()
    );
    assert!(verify(&init, workspace, CLAUDE_MODEL, normal, true, None).is_err());
    let tool = json!({"type":"stream_event","event":{"type":"content_block_start","content_block":{"type":"tool_use"}}});
    assert!(
        verify(
            &tool,
            workspace,
            CLAUDE_MODEL,
            Purpose::Transfer,
            false,
            None
        )
        .is_err()
    );
    init["tools"] = json!(["AskUserQuestion", "Bash", "Edit", "Read", "Write"]);
    init["apiKeySource"] = json!("other");
    for frame in [
        init,
        json!({"type":"stream_event","event":{"type":"message_start","message":{"model":"other"}}}),
        json!({"type":"assistant","message":{"model":"other"}}),
        json!({"type":"result","modelUsage":{(CLAUDE_MODEL):{"canonicalModel":"other","provider":"firstParty"}}}),
        json!({"type":"result","modelUsage":{(CLAUDE_MODEL):{"canonicalModel":CLAUDE_MODEL,"provider":"other"}}}),
    ] {
        assert!(verify(&frame, workspace, CLAUDE_MODEL, normal, true, None).is_err());
    }
}
