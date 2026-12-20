//! Steer can only target the running inference step of this exact adapter.
//! A receipt reports native handling, never completion or a platform queue item.
use super::{NonZeroU64, Phase, Pi, PiError, PiEvent, Result, Value, json, line};
use std::sync::Arc;
use zeroize::Zeroize;

/// Opaque selection. Other adapters, including ones with the same local
/// generation number, cannot accept it. This is not an authorization grant.
pub struct SteerTarget(Arc<()>);

/// Disposition of the one outstanding native steer command.
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum SteerResult {
    /// Pi accepted this input into its steering queue.
    Queued,
    /// An input handler consumed the message.
    Handled,
    /// Explicit refusal. Never automatically change the delivery route.
    Rejected,
}

#[derive(Default)]
pub(super) struct Steering {
    step: Arc<()>,
    serial: u8,
    pending: bool,
    queued: bool,
}

impl Pi {
    /// Enable only for a host that can fence the live peer and serialize
    /// the final state check with its write. Raw Pi RPC has no target field.
    /// Otherwise use Pi::new, which disables steering.
    pub fn with_steering(generation: NonZeroU64) -> Self {
        Self {
            steering: Some(Steering::default()),
            ..Self::new(generation)
        }
    }

    /// Select one active inference step. Refuse an incomplete observation,
    /// an unresolved dialog, concurrent steering or a stopping peer.
    pub fn steer_target(&self) -> Result<SteerTarget> {
        let state = self.steering.as_ref().ok_or(PiError::Unsupported)?;
        if !matches!(
            self.phase,
            Phase::FirstMessage | Phase::Message | Phase::Streaming
        ) || self.aborting
            || self.pending.is_some()
            || !self.line.is_empty()
            || state.pending
            || state.queued
            || state.serial == u8::MAX
        {
            return Err(PiError::State);
        }
        Ok(SteerTarget(Arc::clone(&state.step)))
    }

    /// After host reauthorization and a durable attempt, submit one bounded
    /// frame synchronously to the same live run. The host must enforce a
    /// deadline and close on missing response. Never retry an uncertain write.
    pub fn steer(
        &mut self,
        target: &SteerTarget,
        text: &str,
        write: impl FnOnce(&[u8]) -> std::io::Result<()>,
    ) -> Result<()> {
        let active = self.steer_target()?;
        if !Arc::ptr_eq(&target.0, &active.0) || !super::valid_text(text) {
            return Err(PiError::State);
        }
        let state = self.steering.as_mut().ok_or(PiError::Unsupported)?;
        let serial = state.serial.checked_add(1).ok_or(PiError::Limit)?;
        let bytes = line(
            json!({"type":"steer","id":format!("{}-steer-{serial}",self.generation),"message":text}),
        )?;
        state.serial = serial;
        state.pending = true;
        state.step = Arc::new(());
        if let Err(error) = write(&bytes) {
            self.close();
            return Err(PiError::SteerWrite(error));
        }
        Ok(())
    }

    pub(super) fn steer_response(&mut self, v: &Value) -> Result<Option<PiEvent>> {
        let state = self.steering.as_mut().ok_or(PiError::Protocol)?;
        if !state.pending || v["id"] != format!("{}-steer-{}", self.generation, state.serial) {
            return Err(PiError::Protocol);
        }
        let result = match v["success"].as_bool() {
            Some(false) if v["error"].is_string() && v.get("data").is_none() => {
                SteerResult::Rejected
            }
            Some(true) if v.get("error").is_none() => match v["data"]["disposition"].as_str() {
                Some("queued") => SteerResult::Queued,
                Some("handled") => SteerResult::Handled,
                _ => return Err(PiError::Protocol),
            },
            _ => return Err(PiError::Protocol),
        };
        state.pending = false;
        state.queued = result == SteerResult::Queued;
        Ok(Some(PiEvent::Steer(result)))
    }

    pub(super) fn pending_steer(&self) -> bool {
        self.steering.as_ref().is_some_and(|s| s.pending)
    }

    pub(super) fn continue_after_steer(&mut self) -> Result<()> {
        let state = self
            .steering
            .as_mut()
            .filter(|s| s.queued)
            .ok_or(PiError::Protocol)?;
        if self.aborting || self.outcome != Some(super::Outcome::Completed) {
            return Err(PiError::Protocol);
        }
        state.queued = false;
        self.text.as_mut_str().zeroize();
        self.text.clear();
        self.outcome = None;
        self.phase = Phase::Message;
        Ok(())
    }
}
