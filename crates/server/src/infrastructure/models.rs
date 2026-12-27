//! One deployment selection per single-model adapter. Preserve the selection
//! across discovery, dispatch, workers and history checks for the service lifetime.
use std::{env, sync::OnceLock};

pub(crate) const AGY_ENV: &str = "YIWOCODE_AGY_MODEL";
pub(crate) const GROK_ENV: &str = "YIWOCODE_GROK_MODEL";

fn read(name: &str, default: &str) -> Option<String> {
    let id = env::var_os(name)
        .unwrap_or_else(|| default.into())
        .into_string()
        .ok()?;
    yiwocode_protocol::native::model_id(&id).then_some(id)
}

pub(crate) fn agy() -> Option<&'static str> {
    static ID: OnceLock<Option<String>> = OnceLock::new();
    ID.get_or_init(|| read(AGY_ENV, "gemini-4-neon-low"))
        .as_deref()
}

pub(crate) fn grok() -> Option<&'static str> {
    static ID: OnceLock<Option<String>> = OnceLock::new();
    ID.get_or_init(|| read(GROK_ENV, "grok-4.7")).as_deref()
}

pub(crate) fn claude() -> Option<&'static str> {
    static ID: OnceLock<Option<String>> = OnceLock::new();
    ID.get_or_init(|| {
        let name = if env::var_os("ANTHROPIC_MODEL").is_some() {
            "ANTHROPIC_MODEL"
        } else {
            "ANTHROPIC_DEFAULT_SONNET_MODEL"
        };
        read(name, "claude-sonnet-4-6")
    })
    .as_deref()
}
