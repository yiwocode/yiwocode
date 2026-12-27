//! Host observations have no authority to create sessions or dispatch a turn.
pub(crate) const GROK_MODEL: &str = "grok-4.7";
pub(crate) const AGY_MODEL: &str = "gemini-4-neon-low";
pub(crate) const CLAUDE_EFFORTS: &[&str] = &["low", "medium", "high", "xhigh", "max"];
pub(crate) const CLAUDE_MODEL: &str = "claude-sonnet-4-6";
pub(crate) const DEEPSEEK_MODEL: &str = "deepseek-v4.1-flash-1214";

pub(crate) fn claude_model(id: &str) -> Option<&'static str> {
    match id {
        CLAUDE_MODEL => Some(CLAUDE_MODEL),
        DEEPSEEK_MODEL => Some(DEEPSEEK_MODEL),
        _ => None,
    }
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
    pub revision: i64,
    pub name: String,
    pub model: String,
    pub effort: String,
}

impl Profile {
    pub fn valid(&self) -> bool {
        self.slot <= 2
            && (0..=9_007_199_254_740_991).contains(&self.revision)
            && super::profiles::valid_name(&self.name)
            && safe_label(&self.name)
            && valid_model(&self.model)
            && valid_effort(&self.effort)
    }

    pub fn supported(&self, probe: &Probe) -> bool {
        probe.status == Status::Ready
            && probe
                .models
                .iter()
                .any(|model| self.model == model.id && model.efforts.contains(&self.effort))
    }

    pub fn matches_selection(&self, saved: &[Self]) -> bool {
        if self.slot == 0 {
            self.revision == 0 && self.name == "Codex"
        } else {
            saved.contains(self)
        }
    }
}

pub(crate) fn valid_model(model: &str) -> bool {
    !model.is_empty()
        && model.len() <= 128
        && model
            .bytes()
            .all(|c| c.is_ascii_alphanumeric() || b"._-".contains(&c))
}

/// A text target is a single provider/model pair. Neither component
/// nor the reasoning level may be parsed as a command-line option.
pub(crate) fn rpi_target<'a>(model: &'a str, effort: &str) -> Option<(&'a str, &'a str)> {
    let (provider, id) = model.split_once('/')?;
    (model.len() <= 128
        && [provider, id]
            .into_iter()
            .all(|part| valid_model(part) && !part.starts_with('-'))
        && valid_effort(effort)
        && !effort.starts_with('-'))
    .then_some((provider, id))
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
