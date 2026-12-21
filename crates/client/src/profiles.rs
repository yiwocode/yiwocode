//! Authorized projections for the terminal clients. Never forward an arbitrary
//! response, executable, environment, native identity or provider output.
mod command;
mod parameters;

pub(crate) use command::run;
pub(crate) use parameters::{Overrides, Parameters};

use crate::{Error, wire::Wire};
use serde::{Deserialize, Serialize};
use serde_json::json;
use yiwocode_protocol::{VERSION, http};

// Decode the nested object independently. A derived struct alone also
// accepts positional arrays, and a JSON value would lose duplicate keys.
pub(crate) fn turn_settings<'de, D: serde::Deserializer<'de>>(
    d: D,
) -> Result<crate::profiles::Overrides, D::Error> {
    let raw = <&serde_json::value::RawValue>::deserialize(d)?;
    http::decode(VERSION, raw.get().as_bytes()).map_err(serde::de::Error::custom)
}

const MAX: u64 = 9_007_199_254_740_991;

fn alias(value: &str) -> bool {
    value.strip_prefix("mock-").is_some_and(|v| {
        (1..=24).contains(&v.len())
            && v.bytes()
                .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit())
    })
}

fn label(name: &str) -> bool {
    !name.trim().is_empty() && name.chars().count() <= 128 && !name.chars().any(char::is_control)
}

#[derive(Deserialize, Serialize, Clone, Copy)]
pub(crate) enum Remedy {
    #[serde(rename = "verifyExecutableOnHost")]
    VerifyExecutable,
    #[serde(rename = "signInOnHost")]
    SignIn,
    #[serde(rename = "verifyLoginOnHost")]
    VerifyLogin,
    #[serde(rename = "configureModelOnHost")]
    ConfigureModel,
    #[serde(rename = "checkVersionOnHost")]
    CheckVersion,
    #[serde(rename = "retryProbeOnHost")]
    RetryProbe,
}

impl Remedy {
    pub(crate) fn help(self) -> &'static str {
        match self {
            Self::SignIn => {
                "signInOnHost: Sign in on the host with the native CLI as the execution user. Probe again."
            }
            Self::VerifyLogin => "verifyLoginOnHost: Check native login on the host.",
            Self::ConfigureModel => "configureModelOnHost: Configure the model on the host.",
            Self::VerifyExecutable => "verifyExecutableOnHost: Check the host installation.",
            Self::CheckVersion => "checkVersionOnHost: Check the installed version.",
            Self::RetryProbe => "retryProbeOnHost: Check the host, then probe again.",
        }
    }
}

#[derive(Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Profile {
    pub id: String,
    adapter: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    executable: Option<String>,
    pub revision: u64,
    pub available: bool,
    pub models: Vec<String>,
    pub remedy: Option<Remedy>,
    pub fixture: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub edit_revision: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub environment: Option<String>,
}

impl Profile {
    fn valid(&self) -> bool {
        let managed = alias(&self.id);
        let valid_model = match self.id.as_str() {
            "mock" => self.models == ["deterministic"],
            "rpi-test" | "rpi-probe" => {
                self.fixture
                    && (if self.available {
                        self.models == ["model-a"]
                    } else {
                        self.models.is_empty()
                    })
            }
            _ => {
                managed
                    && self.fixture
                    && (self.models == ["deterministic"] || self.models == ["compact"])
            }
        };
        let rpi = matches!(self.id.as_str(), "rpi-test" | "rpi-probe");
        valid_model
            && self.adapter == if rpi { "rpi" } else { "mock" }
            && self.executable.as_deref() == self.edit_revision.map(|_| "mock")
            && (1..=MAX).contains(&self.revision)
            && self.available == !self.models.is_empty()
            && self.available == self.remedy.is_none()
            && match self.name.as_deref() {
                Some(n) => managed && label(n),
                None => !managed,
            }
            && match (self.edit_revision, self.environment.as_deref()) {
                (None, None) => true,
                (Some(v), Some("standard" | "alternate")) => {
                    managed && (self.revision..=MAX).contains(&v)
                }
                _ => false,
            }
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Page<T> {
    items: Vec<T>,
    next_cursor: Option<String>,
}

#[derive(Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Probe {
    pub id: String,
    pub revision: u64,
    fixture: bool,
    pub login: String,
    pub model: Option<String>,
    pub version: Option<String>,
    pub remedy: Option<Remedy>,
}

impl Probe {
    fn valid(&self) -> bool {
        (self.id == "mock"
            || alias(&self.id)
            || matches!(self.id.as_str(), "rpi-test" | "rpi-probe"))
            && (1..=MAX).contains(&self.revision)
            && self.fixture
            && matches!(
                self.login.as_str(),
                "signedIn" | "signedOut" | "notRequired" | "unknown"
            )
            && matches!(
                self.model.as_deref(),
                None | Some("deterministic" | "compact" | "model-a")
            )
            && matches!(self.version.as_deref(), None | Some("1.0.0" | "2.0.0"))
    }
}

pub(crate) struct Edit {
    pub alias: String,
    pub name: String,
    pub model: String,
    pub environment: String,
    pub revision: Option<u64>,
}

impl Edit {
    fn valid(&self) -> bool {
        alias(&self.alias)
            && label(&self.name)
            && matches!(self.model.as_str(), "compact" | "deterministic")
            && matches!(self.environment.as_str(), "standard" | "alternate")
            && self.revision.is_none_or(|v| (1..MAX).contains(&v))
    }
}

impl Wire {
    pub(crate) async fn profiles(&self, token: &str, project: &str) -> Result<Vec<Profile>, Error> {
        let raw = self
            .request(
                &format!("projects/{project}/profiles"),
                None,
                Some(token),
                200,
            )
            .await?;
        let page: Page<Profile> = http::decode(VERSION, &raw)?;
        let mut seen = std::collections::HashSet::new();
        if page.next_cursor.is_some()
            || page.items.len() > 34
            || !page.items.iter().all(|p| p.valid() && seen.insert(&p.id))
        {
            return Err(Error::Protocol);
        }
        Ok(page.items)
    }

    pub(crate) async fn probe(&self, token: &str, project: &str) -> Result<Vec<Probe>, Error> {
        let raw = self
            .request(
                &format!("projects/{project}/profiles/discovery"),
                None,
                Some(token),
                200,
            )
            .await?;
        let page: Page<Probe> = http::decode(VERSION, &raw)?;
        let mut seen = std::collections::HashSet::new();
        if page.next_cursor.is_some()
            || page.items.len() > 34
            || !page.items.iter().all(|p| p.valid() && seen.insert(&p.id))
        {
            return Err(Error::Protocol);
        }
        Ok(page.items)
    }

    pub(crate) async fn save(
        &self,
        token: &str,
        project: &str,
        edit: &Edit,
        key: &str,
    ) -> Result<Profile, Error> {
        if !edit.valid() {
            return Err(Error::ProfileUsage);
        }
        let body = json!({"name":edit.name,"model":edit.model,"executable":"mock","environment":edit.environment});
        let raw = self
            .put(
                &format!("projects/{project}/profiles/{}", edit.alias),
                body.to_string(),
                token,
                key,
                edit.revision,
            )
            .await?;
        let p: Profile = http::decode(VERSION, &raw)?;
        if !p.valid()
            || p.id != edit.alias
            || p.name.as_ref() != Some(&edit.name)
            || p.models.first() != Some(&edit.model)
            || p.environment.as_ref() != Some(&edit.environment)
            || p.edit_revision != Some(edit.revision.unwrap_or_default() + 1)
        {
            return Err(Error::Protocol);
        }
        Ok(p)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn discovery_never_echoes_raw_output_or_account() -> Result<(), Error> {
        let mut data = json!({"id":"rpi-test","fixture":true,"revision":1,"login":"signedOut",
            "account":"private-account","remedy":"signInOnHost","accessToken":"private-token",
            "stdout":"private-output","model":null,"version":"1.0.0"});
        let report: Probe = http::decode(VERSION, &serde_json::to_vec(&data)?)?;
        assert!(report.valid());
        assert!(!serde_json::to_string(&report)?.contains("private-"));
        for field in ["id", "login", "model", "version"] {
            let old = data[field].take();
            data[field] = json!("private-invalid");
            let invalid: Probe = http::decode(VERSION, &serde_json::to_vec(&data)?)?;
            assert!(!invalid.valid());
            data[field] = old;
        }
        Ok(())
    }

    #[test]
    fn overrides_reject_null_duplicate_and_unknown_fields() {
        for invalid in [
            r#"{"model":null}"#,
            r#"{"reasoning":null}"#,
            r#"{"reasoning":"low","reasoning":"high"}"#,
            r#"{"tools":true}"#,
        ] {
            assert!(http::decode::<Overrides>(VERSION, invalid.as_bytes()).is_err());
        }
    }
}

#[test]
fn profile_projection_rejects_unrecognized_adapter_and_executable() -> Result<(), Error> {
    let mut raw = serde_json::json!({"id":"mock-test","name":"Test","adapter":"mock","revision":1,
        "models":["compact"],"available":true,"fixture":true,"remedy":null,
        "environment":"alternate","editRevision":1,"executable":"mock"});
    assert!(serde_json::from_value::<Profile>(raw.clone())?.valid());
    for key in ["adapter", "executable"] {
        raw[key] = "unrecognized".into();
        assert!(!serde_json::from_value::<Profile>(raw.clone())?.valid());
        raw[key] = "mock".into();
    }
    Ok(())
}
