//! Scope ACP observations to a single authorized peer and active session.
use super::{Acp, AcpAccess, Phase, Result};
use crate::domain::display::{
    Measurement,
    context::{ContextReading, ContextUpdate},
    usage::Count,
};
use yiwocode_protocol::capabilities::Offer;

impl Acp {
    /// Recheck host grants even after negotiation. Permission is only a
    /// pending reject-or-cancel interaction. No callback can grant execution.
    pub fn capabilities(&self, access: AcpAccess<'_>) -> Result<Offer> {
        let rights = self.rights(access)?;
        if !matches!(self.phase, Phase::Ready | Phase::Prompt) {
            return Ok(Offer::support(&[], &[]));
        }
        let mut available = vec!["stream"];
        let mut unsupported = vec!["nativeCommands", "input"];
        if rights.history {
            available.extend(["history", "resume"]);
        } else if !self.peer_load {
            unsupported.extend(["history", "resume"]);
        }
        if self.phase == Phase::Prompt {
            if rights.cancel {
                available.push("interrupt");
            }
            if rights.permission && self.pending.is_some() {
                available.push("approval");
            }
            if rights.context && self.context.is_some() {
                available.push("display");
            }
        }
        Ok(Offer::support(&available, &unsupported))
    }

    /// An observed usage_update is context occupancy, not turn consumption.
    /// Apply viewer-specific field permissions in ContextView before sending.
    pub fn context_update(&self, access: AcpAccess<'_>) -> Result<ContextUpdate<'static>> {
        let rights = self.rights(access)?;
        let Some((used, size)) = self
            .context
            .filter(|_| rights.context && self.phase == Phase::Prompt)
        else {
            return Ok(ContextUpdate::Unavailable);
        };
        // V1 cannot attest how occupancy was measured. pi-acp forwards
        // an estimate. Peer-supplied names must not upgrade provenance.
        Ok(ContextUpdate::Reading(ContextReading {
            used: Some(Count {
                tokens: used,
                source: Measurement::Estimated,
            }),
            limit: Some(Count {
                tokens: size,
                source: Measurement::Native,
            }),
            aligned: true,
            complete_partition: false,
            parts: &[],
        }))
    }
}
