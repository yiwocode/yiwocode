//! Read-only control exchange before any user input. Native responses may
//! include account and configuration data. Project only verified fields.
use super::{ClaudeError, Error, MAX_FRAME, Result, Value, json};
use crate::infrastructure::supervisor::Owned;
use tokio::io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader};
use yiwocode_protocol::native::listing::Lookup;
use zeroize::Zeroizing;

use yiwocode_protocol::native::inspection::ClaudeSession;

pub(super) struct Mode<'a> {
    pub session: Option<&'a str>,
    pub prior: Option<(&'a str, &'a std::path::Path)>,
    pub compact: bool,
    pub host: Option<&'a super::mcp::Host>,
}

fn turn_control(choice: Option<&super::Choice>) -> &'static str {
    use super::Choice;
    // The CLI already receives --model. Even setting the same ID through
    // set_model probes Messages before a durable turn exists.
    match choice {
        Some(Choice::PermissionMode(_)) => "set_permission_mode",
        Some(Choice::ThinkingBudget(_)) => "set_max_thinking_tokens",
        Some(Choice::Language(_) | Choice::OutputStyle(_)) => "apply_flag_settings",
        _ => "",
    }
}

#[test]
fn claude_current_model_needs_no_preflight_model_request() {
    use super::Choice;
    let selection = Choice::UseModel("current".into());
    assert_eq!(turn_control(Some(&selection)), "");
    assert_eq!(
        turn_control(Some(&Choice::PermissionMode("plan".into()))),
        "set_permission_mode"
    );
}

pub(super) async fn inspect(
    child: &mut Owned,
    model: &str,
    effort: &str,
    resume: Option<bool>,
    context: Lookup,
    choice: Option<&super::Choice>,
    mode: Mode<'_>,
) -> Result<(Vec<String>, Option<ClaudeSession>)> {
    let mut output = BufReader::new(&mut child.output);
    let input = child.input.as_mut().ok_or(ClaudeError::State)?;
    let mut titled = false;
    let mut invalidated = false;
    let mut replay = super::recovery::Replay::default();
    let mut levels = Vec::new();
    let mut details = resume.map(|resumed| ClaudeSession {
        resumed,
        fetch_page: None,
        history_probe: false,
        thinking_off: false,
        session_actions: Vec::new(),
        project_guide: false,
        builtin_skills: Vec::new(),
        fork_pending: false,
        style: String::new(),
        styles: Vec::new(),
        applied_effort: String::new(),
        agents: Vec::new(),
        commands: 0,
        mcp_servers: 0,
        settings: Vec::new(),
        context: None,
        listing: None,
    });
    use super::Choice;
    let change = turn_control(choice);
    let mut plan = false;
    let mut announced = false;
    for (id, subtype) in [
        ("1", "initialize"),
        // The supervisor consumes stdout continuously. It cannot infer how
        // many remote viewers are watching a given durable turn.
        (
            "8",
            if mode.session.is_some() && details.is_none() {
                "set_has_subscribers"
            } else {
                ""
            },
        ),
        ("7", change),
        ("2", "get_settings"),
        ("6", "mcp_set_servers"),
        ("3", "mcp_status"),
        ("4", "get_context_usage"),
        (
            "5",
            match context {
                Lookup::Hooks => "get_hooks_listing",
                Lookup::Cost => "get_session_cost",
                Lookup::Cli | Lookup::Builtins | Lookup::Sdk | Lookup::Host | Lookup::Version => {
                    "get_binary_version"
                }
                Lookup::Models => "list_models",
                Lookup::Styles => "reload_output_styles",
                Lookup::Usage => "get_usage",
                Lookup::Skills => "reload_skills",
                Lookup::Plugins => "reload_plugins",
                Lookup::Permissions => "list_permission_rules",
                _ => "",
            },
        ),
    ] {
        if id == "6" && mode.host.is_none() {
            continue;
        }
        if subtype.is_empty() {
            continue;
        }
        if id == "4"
            && context != Lookup::Context
            && !matches!(choice, Some(super::Choice::AutoCompactTokens(_)))
        {
            continue;
        }
        if details.is_none() && id == "3" && mode.host.is_none() {
            if matches!(choice, Some(super::Choice::AutoCompactTokens(_))) {
                continue;
            }
            break;
        }
        let mut frame =
            json!({"type":"control_request","request_id":id,"request":{"subtype":subtype}});
        if id == "8" {
            frame["request"]["has_subscribers"] = Value::Null;
        }
        if id == "7" {
            match choice {
                Some(Choice::PermissionMode(mode)) => frame["request"]["mode"] = json!(mode),
                Some(Choice::ThinkingBudget(n)) => {
                    frame["request"]["max_thinking_tokens"] = json!(n);
                    frame["request"]["thinking_display"] = json!("omitted");
                }
                Some(Choice::Language(language)) => {
                    frame["request"]["settings"] = json!({"language":language})
                }
                Some(Choice::OutputStyle(style)) => {
                    frame["request"]["settings"] = json!({"outputStyle":style})
                }
                _ => return Err(Error::Identity),
            }
        }
        if let Some(host) = mode.host
            && id == "6"
        {
            frame["request"]["servers"] = host.registration();
        }
        if subtype == "initialize" && matches!(choice, Some(super::Choice::HookEvents(true))) {
            frame["request"]["hooks"] = super::hooks::registration();
        }
        if subtype == "get_usage" {
            // Avoid the optional cross-session transcript scan.
            frame["request"]["skip_behaviors"] = json!(true);
        }
        if subtype == "reload_plugins" {
            frame["request"]["hold_on_cache_impact"] = json!(true);
            frame["request"]["refuse_if_busy"] = json!(true);
        }
        let mut request = serde_json::to_vec(&frame).map_err(ClaudeError::from)?;
        request.push(b'\n');
        input.write_all(&request).await?;
        let record = loop {
            let record = receive(&mut output).await?;
            if record["type"] == "control_response" {
                break record;
            }
            if !invalidated
                && subtype == "initialize"
                && record["type"] == "system"
                && record["subtype"] == "ui_invalidate"
                && mode.session.is_some_and(|s| record["session_id"] == s)
                && record["uuid"].as_str().is_some_and(super::super::uuid)
            {
                invalidated = true;
                continue;
            }
            if (plan || subtype == "set_permission_mode")
                && !announced
                && record["type"] == "system"
                && record["subtype"] == "status"
                && record["permissionMode"] == "plan"
                && record["status"].is_null()
                && mode.session.is_some_and(|s| record["session_id"] == s)
            {
                announced = true;
                continue;
            }
            let (session, root) = mode.prior.ok_or(Error::Identity)?;
            if !titled && super::local::title(&record, session).is_some() {
                titled = true;
                continue;
            }
            replay.accept(&record, session, root, model)?;
        };
        let data = response(&record, id)?;
        if id == "8" {
            if !data.is_null() && data != &json!({}) {
                return Err(Error::Identity);
            }
            continue;
        }
        if subtype == "initialize" {
            levels = advertised(data, model)?;
            let off = can_disable(data, model);
            if let Some(info) = &mut details {
                info.thinking_off = off;
            }
            if !off && matches!(choice, Some(Choice::ThinkingBudget(_))) {
                return Err(Error::Identity);
            }
            if let Some(info) = &mut details {
                info.project_guide = super::local::offered(data, "init");
                info.builtin_skills = yiwocode_protocol::native::turn::SKILLS
                    .iter()
                    .filter(|s| super::local::offered(data, s))
                    .map(|s| (*s).to_owned())
                    .collect();
            }
            if let Some(name) = choice.and_then(Choice::prompt_command)
                && !super::local::offered(data, name)
            {
                return Err(Error::Identity);
            }
            if let Some(Choice::Local(op)) = choice
                && !super::local::offered(data, op.name())
            {
                return Err(Error::Identity);
            }
            if let Some(info) = &mut details
                && info.resumed
            {
                info.session_actions = [
                    "goal",
                    "rename",
                    "color",
                    "recap",
                    "list-agents",
                    "clear",
                    "code-review",
                ]
                .into_iter()
                .filter(|n| super::local::offered(data, n))
                .map(str::to_owned)
                .collect();
            }
            if mode.compact {
                let mut commands = data["commands"]
                    .as_array()
                    .ok_or(Error::Identity)?
                    .iter()
                    .filter(|c| c["name"] == "compact");
                let command = commands.next().ok_or(Error::Identity)?;
                if commands.next().is_some()
                    || command["builtin"] != true
                    || command["hostLineRunsOwn"] != true
                {
                    return Err(Error::Identity);
                }
            }
        } else if subtype == "get_settings" {
            applied(data, model, effort, &levels)?;
        }
        if let Some(host) = mode.host
            && subtype == "mcp_set_servers"
        {
            if !host.registered(data) {
                return Err(Error::Identity);
            }
            continue;
        }
        if subtype == "mcp_status" && (context == Lookup::Mcp || mode.host.is_some()) {
            use yiwocode_protocol::native::listing::Listing;
            let listing = if let Some(host) = mode.host {
                host.listing(data)?
            } else {
                Listing::Mcp { tools: Vec::new() }
            };
            if let Some(item) = choice.and_then(Choice::mcp)
                && !matches!(&listing,Listing::Mcp{tools} if tools.contains(item))
            {
                return Err(Error::Identity);
            }
            if let Some(info) = &mut details {
                info.listing = Some(listing);
            }
        }
        if let Some(choice) = choice {
            let matches = match (choice, subtype) {
                (Choice::UseModel(name), "get_settings") => {
                    name == "current" && model == crate::domain::native::DEEPSEEK_MODEL
                }
                (Choice::PermissionMode(_), "set_permission_mode") => {
                    plan = data["mode"] == "plan";
                    plan
                }
                (Choice::Language(language), "get_settings") => {
                    data["effective"]["language"] == *language
                        && data["effective"]["permissions"]["ask"]
                            == json!(["Read", "Edit", "Write", "Bash", "AskUserQuestion"])
                }
                (Choice::OutputStyle(style), "get_settings") => {
                    data["effective"]["outputStyle"] == *style
                        && data["effective"]["permissions"]["ask"]
                            == json!(["Read", "Edit", "Write", "Bash", "AskUserQuestion"])
                }
                (Choice::McpCall(item) | Choice::McpTool(item), "get_settings") => {
                    data["effective"]["permissions"]["ask"] == json!([item.name])
                }
                (Choice::ToolSet(names), "get_settings") if !names.is_empty() => {
                    data["effective"]["permissions"]["ask"] == json!(names)
                }
                (Choice::WebFetch(_), "get_settings") => {
                    data["effective"]["permissions"]["ask"] == json!(["WebFetch"])
                }
                (Choice::MonitorShell(true), "get_settings") => {
                    data["effective"]["permissions"]["ask"] == json!(["Monitor"])
                }
                (Choice::Delegate(_), "get_settings") => {
                    data["effective"]["permissions"]["ask"] == json!(["Agent"])
                }
                (Choice::Delegate(name) | Choice::Agent(name), "initialize") => data["agents"]
                    .as_array()
                    .is_some_and(|rows| rows.iter().filter(|r| r["name"] == *name).count() == 1),
                (Choice::OutputStyle(style), "initialize") => data["available_output_styles"]
                    .as_array()
                    .is_some_and(|a| a.iter().any(|v| v == style)),
                (Choice::AutoCompactTokens(n), "get_context_usage") => {
                    data["model"] == model
                        && data["isAutoCompactEnabled"] == true
                        && data["maxTokens"] == *n
                }
                _ => true,
            };
            if !matches {
                return Err(Error::Identity);
            }
        }
        if let Some(info) = &mut details {
            observe(info, subtype, data, model)?;
            if context == Lookup::Config && subtype == "get_settings" {
                info.listing = Some(super::listing::project(subtype, data)?);
            }
            if context == Lookup::Commands && subtype == "initialize" {
                info.listing = Some(super::listing::project("commands", data)?);
            }
        }
    }
    // The zero-turn result may follow the last control response. Finish
    // this bounded replay before the first write of any user content.
    while !replay.complete() {
        let (session, root) = mode.prior.ok_or(Error::Identity)?;
        let record = receive(&mut output).await?;
        replay.accept(&record, session, root, model)?;
    }
    if plan != announced || !output.buffer().is_empty() {
        return Err(ClaudeError::Protocol.into());
    }
    if details.as_ref().is_some_and(|v| !v.valid()) {
        return Err(Error::Identity);
    }
    Ok((levels, details))
}

fn observe(info: &mut ClaudeSession, subtype: &str, data: &Value, model: &str) -> Result<()> {
    let list = |key: &str| data[key].as_array().ok_or(Error::Identity);
    let count = |key: &str| u32::try_from(list(key)?.len()).map_err(|_| Error::Identity);
    let number = |key: &str| {
        data[key]
            .as_u64()
            .and_then(|n| u32::try_from(n).ok())
            .ok_or(Error::Identity)
    };
    let names = |key: &str, field: &str| {
        list(key)?
            .iter()
            .map(|item| {
                item[field]
                    .as_str()
                    .map(str::to_owned)
                    .ok_or(Error::Identity)
            })
            .collect::<Result<Vec<_>>>()
    };
    match subtype {
        "initialize" => {
            info.style = data["output_style"].as_str().ok_or(Error::Identity)?.into();
            info.styles = list("available_output_styles")?
                .iter()
                .filter_map(|v| v.as_str())
                .filter(|style| yiwocode_protocol::native::turn::STYLES.contains(style))
                .map(str::to_owned)
                .collect();
            info.commands = count("commands")?;
            info.agents = names("agents", "name")?;
        }
        "get_settings" => {
            info.settings = names("sources", "source")?;
            info.applied_effort = data["applied"]["effort"]
                .as_str()
                .ok_or(Error::Identity)?
                .to_owned();
        }
        "mcp_status" => info.mcp_servers = count("mcpServers")?,
        "get_context_usage" if data["model"] == model => {
            info.context = Some(yiwocode_protocol::native::inspection::Context {
                used: number("totalTokens")?,
                limit: number("maxTokens")?,
                auto_compact: data["isAutoCompactEnabled"]
                    .as_bool()
                    .ok_or(Error::Identity)?,
            });
        }
        _ => info.listing = Some(super::listing::project(subtype, data)?),
    }
    Ok(())
}

pub(super) async fn receive(output: &mut (impl tokio::io::AsyncBufRead + Unpin)) -> Result<Value> {
    let mut bytes = Zeroizing::new(Vec::new());
    output
        .take(MAX_FRAME as u64)
        .read_until(b'\n', &mut bytes)
        .await?;
    let body = bytes.strip_suffix(b"\n").ok_or(ClaudeError::Protocol)?;
    Ok(yiwocode_protocol::checked_json(body).map_err(ClaudeError::from)?)
}

pub(super) fn response<'a>(frame: &'a Value, id: &str) -> Result<&'a Value> {
    let reply = &frame["response"];
    if frame["type"] != "control_response"
        || reply["subtype"] != "success"
        || reply["request_id"] != id
    {
        return Err(Error::Identity);
    }
    Ok(&reply["response"])
}

fn can_disable(data: &Value, model: &str) -> bool {
    data["models"].as_array().is_some_and(|rows| {
        let mut matches = rows
            .iter()
            .filter(|r| r["value"] == model && r["resolvedModel"] == model);
        matches
            .next()
            .is_some_and(|r| r["supportsThinkingOff"] == true)
            && matches.next().is_none()
    })
}

#[test]
fn claude_thinking_off_requires_a_single_exact_declaration() {
    let row = json!({"value":"chosen","resolvedModel":"chosen","supportsThinkingOff":true});
    assert!(can_disable(&json!({"models":[row]}), "chosen"));
    assert!(!can_disable(&json!({"models":[row,row]}), "chosen"));
    assert!(!can_disable(&json!({"models":[row]}), "other"));
    assert!(!can_disable(
        &json!({"models":[{"value":"chosen","resolvedModel":"chosen"}]}),
        "chosen"
    ));
}

fn advertised(data: &Value, model: &str) -> Result<Vec<String>> {
    if data["claude_code_version"] != super::process::VERSION
        || data["current_permission_mode"] != "default"
    {
        return Err(Error::Identity);
    }
    let mut selected = data["models"]
        .as_array()
        .ok_or(Error::Identity)?
        .iter()
        .filter(|row| row["value"] == model && row["resolvedModel"] == model);
    let mut levels = vec!["default".to_owned()];
    if let Some(row) = selected.next() {
        if selected.next().is_some() {
            return Err(Error::Identity);
        }
        if row["supportsEffort"] == true {
            for value in row["supportedEffortLevels"]
                .as_array()
                .ok_or(Error::Identity)?
            {
                let level = value.as_str().ok_or(Error::Identity)?;
                if crate::domain::native::CLAUDE_EFFORTS.contains(&level)
                    && !levels.iter().any(|e| e == level)
                {
                    levels.push(level.into());
                }
            }
        }
    }
    Ok(levels)
}

fn applied(data: &Value, model: &str, effort: &str, levels: &[String]) -> Result<()> {
    let settings = &data["applied"];
    if settings["model"] != model
        || !levels.iter().any(|s| s == effort)
        || (effort != "default" && settings["effort"] != effort)
    {
        return Err(Error::Identity);
    }
    Ok(())
}

#[test]
fn claude_controls_require_correlated_settings_and_an_exact_model() {
    let mut frame = json!({"type":"control_response","response":{"request_id":"1","subtype":"success","response":{
        "claude_code_version":"2.1.353","current_permission_mode":"default",
        "models":[{"value":"other","resolvedModel":"other","supportsEffort":true,"supportedEffortLevels":["medium"]},
            {"value":"local","resolvedModel":"local","supportsEffort":true,"supportedEffortLevels":["low","invented","high"]}]
    }}});
    let data = response(&frame, "1").unwrap();
    let levels = advertised(data, "local").unwrap();
    assert_eq!(levels, ["default", "low", "high"]);
    assert!(response(&frame, "2").is_err());
    let chosen = json!({"applied":{"model":"local","effort":"low"}});
    assert!(applied(&chosen, "local", "low", &levels).is_ok());
    assert!(applied(&chosen, "local", "high", &levels).is_err());
    assert!(applied(&chosen, "other", "low", &levels).is_err());
    assert!(applied(&chosen, "local", "invented", &levels).is_err());
    frame["response"]["response"]["current_permission_mode"] = json!("other");
    assert!(advertised(response(&frame, "1").unwrap(), "local").is_err());
}

/// Register one subdirectory in this process only. Do not import local
/// instructions, plugins or skills. The project remains the authorization root.
pub(super) async fn register(
    child: &mut Owned,
    reader: super::Workspace,
    root: &std::path::Path,
    name: String,
) -> Result<()> {
    let (reader, name, held) = tokio::task::spawn_blocking(move || {
        let held = reader.subdirectory(&name, None)?;
        Ok::<_, Error>((reader, name, held))
    })
    .await??;
    let selected = root.join(&name);
    let path = selected.to_str().ok_or(Error::Identity)?;
    let frame = json!({"type":"control_request","request_id":"register","request":{
        "subtype":"register_repo_root","directory":path,"reload_claude_md":false,
        "reload_plugins":false,"reload_skills":false}});
    let mut wire = Zeroizing::new(serde_json::to_vec(&frame).map_err(ClaudeError::from)?);
    wire.push(b'\n');
    child
        .input
        .as_mut()
        .ok_or(Error::Identity)?
        .write_all(&wire)
        .await?;
    let mut output = BufReader::new(&mut child.output);
    let reply = receive(&mut output).await?;
    if response(&reply, "register")?["directory"] != path || !output.buffer().is_empty() {
        return Err(Error::Identity);
    }
    tokio::task::spawn_blocking(move || reader.subdirectory(&name, Some(&held))).await??;
    Ok(())
}
