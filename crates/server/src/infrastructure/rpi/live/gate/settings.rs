//! Copy only supported native preferences. Never inherit package, credential,
//! prompt or tool discovery policy from the rest of the host file.
use super::{Path, Result, Value, installed, json, operator};
use yiwocode_protocol::native::defaults::{DeliveryMode, TurnDefaults};

pub(super) fn read(agent: &Path) -> Result<(Value, Value)> {
    let path = agent.join("settings.json");
    let config = if path.try_exists()? {
        installed::config(&path)?
    } else {
        Value::Null
    };
    let mut settings = json!({});
    if let Some(value) = config["codemode"]["inlineBudget"].as_u64() {
        settings["codemode"]["inlineBudget"] = json!(value);
    }
    if config["codemode"]["mode"] == "only" {
        settings["codemode"]["mode"] = json!("only");
    }
    for (group, keys) in [
        (
            "retry",
            &["maxRetries", "baseDelayMs", "maxAgentDelayMs"][..],
        ),
        ("compaction", &["reserveTokens", "keepRecentTokens"][..]),
    ] {
        settings[group]["enabled"] = json!(config[group]["enabled"].as_bool().unwrap_or(true));
        for &key in keys {
            if let Some(value) = config[group][key].as_u64() {
                settings[group][key] = json!(value);
            }
        }
    }
    for key in ["steeringMode", "followUpMode"] {
        if matches!(config[key].as_str(), Some("all" | "one-at-a-time")) {
            settings[key] = config[key].clone();
        }
    }
    Ok((config, settings))
}

pub(in super::super) fn defaults() -> Option<(TurnDefaults, Vec<&'static str>)> {
    let agent = operator()?;
    let (config, settings) = read(&agent).ok()?;
    let installed::Selection {
        tools: selected,
        mcp,
        ..
    } = installed::selection(&agent, &config).ok()?;
    let mut workspace: Vec<_> = ["read", "edit", "write", "bash", "ls", "find", "grep"]
        .into_iter()
        .filter(|&n| selected.iter().any(|s| s == n))
        .collect();
    if mcp {
        workspace.push("mcp");
    }
    let mode = |key: &str| {
        if settings[key] == "all" {
            DeliveryMode::All
        } else {
            DeliveryMode::OneAtATime
        }
    };
    Some((
        TurnDefaults {
            retry: settings["retry"]["enabled"] == true,
            auto_compact: settings["compaction"]["enabled"] == true,
            steer: mode("steeringMode"),
            follow_up: mode("followUpMode"),
            host_tools: vec![],
        },
        workspace,
    ))
}

/// Only operator-named tools may extend the standard workspace set.
/// An empty list is an explicit request for no tools.
pub(super) fn tools(config: &Value) -> Result<Vec<String>> {
    let defaults = ["read", "bash", "edit", "write"];
    let Some(choices) = config.get("defaultTools") else {
        return Ok([
            "read", "write", "edit", "bash", "ls", "grep", "find", "mcp", "mcp__*",
        ]
        .map(String::from)
        .into());
    };
    let choices = choices.as_array().ok_or(super::RpiError::State)?;
    let mut names = Vec::new();
    let mut modifiers = Vec::new();
    for value in choices {
        let text = value.as_str().ok_or(super::RpiError::State)?;
        if let Some(tool) = text.strip_prefix(['+', '-']) {
            modifiers.push((text.starts_with('+'), tool));
        } else {
            names.push(text);
        }
    }
    if names.is_empty() && !modifiers.is_empty() {
        names.extend(defaults);
    }
    for (add, name) in modifiers {
        if add {
            if !names.contains(&name) {
                names.push(name);
            }
        } else {
            names.retain(|&n| n != name);
        }
    }
    Ok(names
        .into_iter()
        .filter(|name| {
            matches!(
                *name,
                "read"
                    | "write"
                    | "edit"
                    | "bash"
                    | "ls"
                    | "grep"
                    | "find"
                    | "mcp"
                    | "mcp__*"
                    | "tool_search"
                    | "codemode"
            ) || (name.starts_with("mcp__")
                && name.len() <= 128
                && name
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b"._-".contains(&b)))
        })
        .map(String::from)
        .collect())
}

#[test]
fn explicit_tools_take_precedence_and_never_interpolate_cli_arguments() {
    assert_eq!(
        tools(&json!({"defaultTools":["+codemode","-bash","+mcp__s__t","mcp__x,write"]})).unwrap(),
        ["codemode", "mcp__s__t"]
    );
    assert_eq!(
        tools(&json!({"defaultTools":["+tool_search","-write"]})).unwrap(),
        ["read", "bash", "edit", "tool_search"]
    );
    assert!(tools(&json!({"defaultTools":[]})).unwrap().is_empty());
}
