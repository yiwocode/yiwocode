//! A native open has a durable attempt and a separate verified result.
//! The service serializes revocation through the bounded write, never
//! through process startup or the response from the native host.
use super::{
    Clock, LoginFlow, PasswordSession,
    projects::{Error, ProjectResult},
    sessions::{Create, Session},
};
use crate::domain::native::{rpi_target, valid_effort, valid_model};

pub(crate) struct Origin {
    pub clear: bool,
    pub position: Option<u32>,
    pub session: crate::domain::authorization::SessionId,
    pub binding: String,
    pub revision: i64,
}

pub(crate) struct Selection {
    pub origin: Option<Origin>,
    pub input: Create,
    pub effort: String,
}

impl Selection {
    pub fn validate(&self) -> ProjectResult<()> {
        let c = &self.input;
        let valid = match c.profile.as_str() {
            "agy" => c.profile_revision.is_some_and(|r| {
                r == 1 || yiwocode_protocol::native::host::AgyAgent::valid_revision(r)
            }),
            "claude" | "grok" => c.profile_revision == Some(1),
            "pi" | "rpi" | "acp" | "codex" | "codex-1" | "codex-2" => c
                .profile_revision
                .is_some_and(|r| (1..=9_007_199_254_740_991).contains(&r)),
            _ => false,
        };
        if self.origin.as_ref().is_some_and(|source| {
            !(matches!(c.profile.as_str(), "codex" | "codex-1" | "codex-2" | "grok")
                && !source.clear
                && source.position.is_none()
                || c.profile == "claude" && source.position.is_none()
                || matches!(c.profile.as_str(), "pi" | "rpi")
                    && !source.clear
                    && source.position != Some(0))
                || !(1..=9_007_199_254_740_991).contains(&source.revision)
                || source.binding.len() != 32
                || !source
                    .binding
                    .bytes()
                    .all(|b| b.is_ascii_hexdigit() && !b.is_ascii_uppercase())
        }) {
            return Err(Error::Invalid);
        }
        if !valid
            || c.overrides.is_some()
            || !c.model.as_deref().is_some_and(|model| {
                if c.profile == "acp" {
                    self.effort == "default" && yiwocode_protocol::native::acp_model(model)
                } else if c.profile == "agy" {
                    valid_model(model) && yiwocode_protocol::native::agy_effort(&self.effort)
                } else if c.profile == "grok" {
                    yiwocode_protocol::native::model_id(model)
                        && yiwocode_protocol::native::grok_effort(&self.effort)
                } else if c.profile == "claude" {
                    yiwocode_protocol::native::model_id(model)
                        && (self.effort == "default"
                            || crate::domain::native::CLAUDE_EFFORTS
                                .contains(&self.effort.as_str()))
                } else if matches!(c.profile.as_str(), "rpi" | "pi") {
                    rpi_target(model, &self.effort).is_some()
                } else {
                    valid_model(model)
                }
            })
            || !valid_effort(&self.effort)
            || c.title.trim().is_empty()
            || c.title.chars().count() > 128
            || c.title.chars().any(char::is_control)
        {
            return Err(Error::Invalid);
        }
        Ok(())
    }
}

pub(crate) enum Plan<T> {
    Existing(Box<Session>),
    New(T),
}

pub(crate) trait CodingStore: super::LoginStore {
    type Target;
    type Process;
    type Attempt;
    type Opened;
    async fn plan(
        &mut self,
        actor: &PasswordSession,
        selection: &Selection,
        clock: &Clock,
    ) -> ProjectResult<Plan<Self::Target>>;
    async fn prepare(target: &Self::Target) -> ProjectResult<Self::Process>;
    async fn begin(
        &mut self,
        actor: &PasswordSession,
        selection: &Selection,
        target: Self::Target,
        process: Self::Process,
        limits: crate::MockLimits,
        clock: &Clock,
    ) -> ProjectResult<Self::Attempt>;
    async fn observe(attempt: Self::Attempt) -> ProjectResult<Self::Opened>;
    async fn bind(
        &mut self,
        actor: &PasswordSession,
        selection: Selection,
        opened: Self::Opened,
        clock: &Clock,
    ) -> ProjectResult<Session>;
    /// Return (visible changes, work still in flight).
    async fn poll_coding(
        &mut self,
        clock: &Clock,
        limits: crate::MockLimits,
    ) -> ProjectResult<(bool, bool)>;
}

impl<S: CodingStore> LoginFlow<S> {
    pub(crate) async fn plan_coding(
        &mut self,
        actor: &PasswordSession,
        selection: &Selection,
    ) -> ProjectResult<Plan<S::Target>> {
        self.require_access(actor, actor.binding)?;
        selection.validate()?;
        self.store.plan(actor, selection, &*self.clock).await
    }
}

#[test]
fn grok_open_validates_explicit_effort_without_changing_other_profiles() {
    use crate::domain::authorization::WorkspaceId;
    let mut selection = Selection {
        origin: None,
        input: Create {
            workspace: WorkspaceId::decode("00000000000000000000000000000002").unwrap(),
            profile: "grok".into(),
            model: Some("grok-4.7".into()),
            profile_revision: Some(1),
            overrides: None,
            title: "Test".into(),
            key: "a".repeat(32),
        },
        effort: "low".into(),
    };
    assert!(selection.validate().is_ok());
    selection.effort = "--help".into();
    assert!(selection.validate().is_err());
    selection.input.profile = "acp".into();
    selection.effort = "low".into();
    assert!(selection.validate().is_err());
}
