//! One read-only RPC batch. Host replies may arrive in any order. Never
//! select a model in discovery because set_model can persist host defaults.
use super::{Model, Result, RpiError, Value, inspect, rpi_target};
use sha2::{Digest, Sha256};

pub(super) const REQUESTS: &[u8] = br#"{"type":"get_state","id":"1-1"}
{"type":"get_available_models","id":"1-2"}
{"type":"get_available_thinking_levels","id":"1-3"}
"#;

pub(in crate::infrastructure::rpi::live) fn revision(model: &Value) -> Option<i64> {
    let provider = model["provider"].as_str()?;
    let url = model["baseUrl"].as_str().filter(|s| !s.is_empty())?;
    let api = model["api"].as_str().unwrap_or_default();
    let bytes = serde_json::to_vec(&[provider, api, url]).ok()?;
    let digest = Sha256::digest(bytes);
    Some(2 + (u64::from_be_bytes(digest[..8].try_into().ok()?) >> 12) as i64)
}

pub(super) fn inputs(model: &Value) -> Vec<&'static str> {
    let mut supported = vec!["text"];
    if model["input"]
        .as_array()
        .is_some_and(|a| a.iter().any(|v| v == "image"))
    {
        supported.push("image");
    }
    supported
}

// RPi reports levels only for the active model. Its model registry carries
// the per-model overrides. A null mapping disables a level.
fn levels(row: &Value) -> Vec<String> {
    if row["reasoning"] != true {
        return vec!["off".into()];
    }
    let map = &row["thinkingLevelMap"];
    ["off", "minimal", "low", "medium", "high", "xhigh", "max"]
        .into_iter()
        .filter(|&level| match map.get(level) {
            Some(value) => !value.is_null(),
            None => !matches!(level, "xhigh" | "max"),
        })
        .map(str::to_owned)
        .collect()
}

pub(in crate::infrastructure::rpi::live) fn catalog(out: &[u8]) -> Result<Vec<Model>> {
    let mut state = None;
    let mut list = None;
    let mut thinking = None;
    for line in out
        .strip_suffix(b"\n")
        .ok_or(RpiError::Protocol)?
        .split(|b| *b == b'\n')
    {
        let reply = yiwocode_protocol::checked_json(line).map_err(RpiError::from)?;
        let slot = match (reply["id"].as_str(), reply["command"].as_str()) {
            (Some("1-1"), Some("get_state")) => &mut state,
            (Some("1-2"), Some("get_available_models")) => &mut list,
            (Some("1-3"), Some("get_available_thinking_levels")) => &mut thinking,
            _ => return Err(RpiError::Protocol.into()),
        };
        if reply["type"] != "response"
            || !reply["success"].is_boolean()
            || slot.replace(reply).is_some()
        {
            return Err(RpiError::Protocol.into());
        }
    }
    let mut current = inspect(&state.ok_or(RpiError::Protocol)?)?;
    if let Some(reply) = thinking.filter(|r| r["success"] == true) {
        let mut choices = Vec::new();
        for item in reply["data"]["levels"]
            .as_array()
            .ok_or(RpiError::Protocol)?
        {
            let level = item.as_str().ok_or(RpiError::Model)?;
            if rpi_target(&current.id, level).is_none()
                || choices.iter().any(|v| v == level)
                || choices.len() >= 64
            {
                return Err(RpiError::Model.into());
            }
            choices.push(level.to_owned());
        }
        if !choices.contains(&current.default_effort) {
            return Err(RpiError::Model.into());
        }
        current.efforts = choices;
    }
    let mut models = vec![current];
    if let Some(reply) = list.filter(|r| r["success"] == true) {
        for row in reply["data"]["models"]
            .as_array()
            .ok_or(RpiError::Protocol)?
        {
            let (Some(provider), Some(name), Some(service)) =
                (row["provider"].as_str(), row["id"].as_str(), revision(row))
            else {
                continue;
            };
            let id = format!("{provider}/{name}");
            let efforts = levels(row);
            if provider.contains('/')
                || rpi_target(&id, "off").is_none()
                || efforts.is_empty()
                || !row["input"]
                    .as_array()
                    .is_some_and(|a| a.iter().any(|i| i == "text"))
            {
                continue;
            }
            if let Some(prior) = models.iter().find(|m| m.id == id) {
                if prior.service_revision != Some(service) {
                    return Err(RpiError::Model.into());
                }
                continue;
            }
            if models.len() == 512 {
                return Err(RpiError::Limit.into());
            }
            let default_effort = if efforts.contains(&models[0].default_effort) {
                models[0].default_effort.clone()
            } else {
                efforts[0].clone()
            };
            models.push(Model {
                service_revision: Some(service),
                id,
                efforts,
                default_effort,
                inputs: inputs(row),
            });
        }
    }
    Ok(models)
}
