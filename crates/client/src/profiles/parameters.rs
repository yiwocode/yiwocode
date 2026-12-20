//! A turn may override only the two settings supported by the Mock receiver.
use crate::{Error, wire::Wire};
use serde::{Deserialize, Deserializer, Serialize};
use serde_json::json;
use yiwocode_protocol::{VERSION, http};

fn present<'de, D: Deserializer<'de>>(d: D) -> Result<Option<String>, D::Error> {
    String::deserialize(d).map(Some)
}

#[derive(Default, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Overrides {
    #[serde(
        default,
        deserialize_with = "present",
        skip_serializing_if = "Option::is_none"
    )]
    pub model: Option<String>,
    #[serde(
        default,
        deserialize_with = "present",
        skip_serializing_if = "Option::is_none"
    )]
    pub reasoning: Option<String>,
}

impl Overrides {
    pub(crate) fn valid(&self) -> bool {
        matches!(
            self.model.as_deref(),
            None | Some("deterministic" | "compact")
        ) && matches!(self.reasoning.as_deref(), None | Some("low" | "high"))
    }

    pub(crate) fn changed(&self) -> bool {
        self.model.is_some() || self.reasoning.is_some()
    }
}

#[derive(Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Parameters {
    pub model: String,
    pub reasoning: String,
    pub restart_required: bool,
    restart_fields: Vec<String>,
}

impl Wire {
    pub(crate) async fn preview(
        &self,
        token: &str,
        sid: &str,
        settings: &Overrides,
    ) -> Result<Parameters, Error> {
        if !settings.valid() {
            return Err(Error::ProfileUsage);
        }
        let body = json!({"overrides":settings}).to_string();
        let raw = self
            .request(
                &format!("sessions/{sid}/parameters"),
                Some(body),
                Some(token),
                200,
            )
            .await?;
        let p: Parameters = http::decode(VERSION, &raw)?;
        if !matches!(p.model.as_str(), "compact" | "deterministic")
            || !matches!(p.reasoning.as_str(), "low" | "high")
            || p.restart_fields != ["model"]
            || settings.model.as_ref().is_some_and(|v| *v != p.model)
            || settings
                .reasoning
                .as_ref()
                .is_some_and(|v| *v != p.reasoning)
        {
            return Err(Error::Protocol);
        }
        Ok(p)
    }
}
