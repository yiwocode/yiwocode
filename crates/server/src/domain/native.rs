//! Host observations have no authority to create sessions or dispatch a turn.
pub(crate) const CLAUDE_EFFORTS: &[&str] = &["low", "medium", "high", "xhigh", "max"];

/// Optional notifications verified on one live ACP connection. No permissions.
#[derive(Clone, Copy, Default, PartialEq, Eq)]
pub(crate) struct AcpObservations {
    pub tools: bool,
    pub thinking: bool,
    pub context: bool,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum Provider {
    Codex,
    Rpi,
    Claude,
    Pi,
    Agy,
    Grok,
    Acp,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Status {
    Ready,
    Missing,
    MissingModel,
    SignedOut,
    UnsupportedLogin,
    Unsupported,
    Unavailable,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Model {
    pub service_revision: Option<i64>,
    pub id: String,
    pub efforts: Vec<String>,
    pub inputs: Vec<&'static str>,
    pub default_effort: String,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Probe {
    pub profile_revision: Option<i64>,
    pub version: Option<String>,
    pub status: Status,
    pub models: Vec<Model>,
}

#[derive(Clone, PartialEq, Eq)]
pub(crate) struct Profile {
    pub slot: u8,
    pub service_revision: Option<i64>,
    pub revision: i64,
    pub name: String,
    pub model: String,
    pub effort: String,
}

impl Profile {
    pub fn valid(&self) -> bool {
        self.slot <= 2
            && self
                .service_revision
                .is_none_or(|n| (2..=9_007_199_254_740_991).contains(&n))
            && (0..=9_007_199_254_740_991).contains(&self.revision)
            && super::profiles::valid_name(&self.name)
            && safe_label(&self.name)
            && valid_model(&self.model)
            && valid_effort(&self.effort)
    }

    pub fn supported(&self, probe: &Probe) -> bool {
        probe.status == Status::Ready
            && probe.models.iter().any(|model| {
                self.model == model.id
                    && self.service_revision == model.service_revision
                    && model.efforts.contains(&self.effort)
            })
    }

    pub fn matches_selection(&self, saved: &[Self]) -> bool {
        if self.slot == 0 {
            self.revision == 0 && self.name == "Codex"
        } else {
            saved.contains(self)
        }
    }
}

pub(crate) use yiwocode_protocol::native::model_id as valid_model;

pub(crate) fn peer_id(model: &str) -> bool {
    !model.is_empty()
        && model.len() <= 128
        && model
            .bytes()
            .all(|c| c.is_ascii_alphanumeric() || b"._-".contains(&c))
}

/// A text target is a single provider/model pair. Neither component
/// nor the reasoning level may be parsed as a command-line option.
pub(crate) fn rpi_target<'a>(model: &'a str, effort: &str) -> Option<(&'a str, &'a str)> {
    let (provider, id) = yiwocode_protocol::native::provider_model(model)?;
    (valid_effort(effort) && !effort.starts_with('-')).then_some((provider, id))
}

pub(crate) fn valid_effort(effort: &str) -> bool {
    !effort.is_empty()
        && effort.len() <= 32
        && effort
            .bytes()
            .all(|c| c.is_ascii_alphanumeric() || c == b'-')
}

pub(crate) fn safe_label(value: &str) -> bool {
    !value.chars().any(|c| c.is_control() || matches!(c, '\u{061c}'|'\u{200e}'..='\u{200f}'|'\u{202a}'..='\u{202e}'|'\u{2066}'..='\u{2069}'))
}

impl Probe {
    /// Only an acknowledged, binding-local settings change may supply a
    /// model absent from the visible catalog. It grants text input only.
    pub(crate) fn include_codex_selection(&mut self, id: &str, effort: &str, service: i64) {
        if self.status != Status::Ready
            || self.models.is_empty()
            || self
                .models
                .iter()
                .any(|m| m.service_revision.unwrap_or(1) != service)
        {
            return;
        }
        if let Some(existing) = self.models.iter_mut().find(|m| m.id == id) {
            if !existing.efforts.iter().any(|value| value == effort) {
                existing.efforts.push(effort.into());
            }
        } else {
            self.models.push(Model {
                service_revision: (service != 1).then_some(service),
                id: id.into(),
                efforts: vec![effort.into()],
                inputs: vec!["text"],
                default_effort: effort.into(),
            });
        }
    }
}
