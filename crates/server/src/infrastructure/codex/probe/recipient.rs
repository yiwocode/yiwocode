//! Reduce host configuration to the intended recipient and model defaults.
//! Keep endpoint details, headers and credentials out of client data.
use super::{CodexError, Model, Value, valid_effort, valid_model};
use sha2::{Digest, Sha256};

pub(crate) struct Recipient {
    pub provider: String,
    pub revision: Option<i64>,
    model: Option<String>,
    effort: Option<String>,
}

impl Recipient {
    pub fn read(result: &Value) -> Result<Self, CodexError> {
        let config = result["config"].as_object().ok_or(CodexError::Protocol)?;
        let field = |k: &str| match config.get(k) {
            None | Some(Value::Null) => Ok(None),
            Some(Value::String(text)) if !text.is_empty() => Ok(Some(text.as_str())),
            _ => Err(CodexError::Protocol),
        };
        let provider = field("model_provider")?.unwrap_or("openai");
        let model = field("model")?;
        let effort = field("model_reasoning_effort")?;
        if !valid_model(provider)
            || model.is_some_and(|m| !valid_model(m))
            || effort.is_some_and(|e| !valid_effort(e))
        {
            return Err(CodexError::Unsupported);
        }
        let entry = &result["config"]["model_providers"][provider];
        // The supervised child receives a fixed environment. Do not
        // inherit a key selected by name from project or provider config.
        if !entry["env_key"].is_null()
            || entry["env_http_headers"]
                .as_object()
                .is_some_and(|o| !o.is_empty())
        {
            return Err(CodexError::Unsupported);
        }
        let url = entry["base_url"]
            .as_str()
            .or(field("openai_base_url")?.filter(|_| provider == "openai"));
        let revision = if provider == "openai" && url.is_none() && entry.is_null() {
            None
        } else {
            let address = url
                .filter(|v| !v.is_empty())
                .ok_or(CodexError::Unsupported)?;
            let mut hash = Sha256::new();
            for value in [
                provider,
                address,
                entry["wire_api"].as_str().unwrap_or_default(),
                entry["project_id"].as_str().unwrap_or_default(),
                entry["location"].as_str().unwrap_or_default(),
            ] {
                hash.update(value.len().to_string().as_bytes());
                hash.update(b":");
                hash.update(value.as_bytes());
            }
            // Gateways may route the same URL by query or header. Only a
            // non-reversible revision is ever exposed to the client.
            for field in ["query_params", "http_headers"] {
                if !entry[field].is_null() {
                    hash.update(field.as_bytes());
                    hash.update(serde_json::to_vec(&entry[field]).map_err(CodexError::Encode)?);
                }
            }
            let digest = hash.finalize();
            Some(
                2 + (u64::from_be_bytes(digest[..8].try_into().map_err(|_| CodexError::Protocol)?)
                    >> 12) as i64,
            )
        };
        Ok(Self {
            provider: provider.to_owned(),
            revision,
            model: model.map(str::to_owned),
            effort: effort.map(str::to_owned),
        })
    }

    pub fn apply(&self, mut models: Vec<Model>) -> Result<Vec<Model>, CodexError> {
        if let Some(id) = &self.model {
            if let Some(i) = models.iter().position(|row| &row.id == id) {
                models[..=i].rotate_right(1);
            } else {
                let default_effort = self.effort.as_deref().unwrap_or("default").to_owned();
                if models.len() >= super::MAX_MODELS {
                    return Err(CodexError::Limit);
                }
                models.insert(
                    0,
                    Model {
                        id: id.clone(),
                        default_effort: default_effort.clone(),
                        efforts: vec![default_effort],
                        inputs: vec!["text"],
                        service_revision: None,
                    },
                );
            }
        }
        let selected = models.first_mut().ok_or(CodexError::Unsupported)?;
        if let Some(level) = &self.effort
            && selected.efforts.contains(level)
        {
            selected.default_effort = level.clone();
        }
        for row in &mut models {
            row.service_revision = self.revision;
        }
        Ok(models)
    }
}
