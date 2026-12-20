//! V1 feature flags for a single current binding. This module does not cache
//! results, probe providers, negotiate parameter ranges or authorize resources.

use crate::command::{Command, Operation, Part};
use crate::{DecodeError, VERSION, error::ErrorCode, json::Checked};
use serde::Serialize;
use serde_json::Value;
use std::collections::BTreeMap;

// Only public v1 names can become effective. Never carry opaque extension names,
// provider output or free-form reason text into a response or diagnostic.
const FLAGS: &[&str] = &[
    "stream",
    "resume",
    "history",
    "interrupt",
    "steer",
    "followUp",
    "queue",
    "approval",
    "input",
    "attachments",
    "toolEvents",
    "subagents",
    "model",
    "reasoning",
    "thinking",
    "sandbox",
    "plan",
    "usage",
    "cost",
    "display",
    "nativeCommands",
];

/// Public, localizable explanation for a disabled feature.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum Reason {
    /// No usable evidence for the current scope.
    NotProbed,
    /// A required login is missing.
    NotLoggedIn,
    /// The current implementation versions do not agree.
    VersionMismatch,
    /// The effective policy denies this feature.
    NotAuthorized,
    /// The feature is unsupported or unrecognized.
    Unsupported,
}

/// Effective flag state. Only Available may satisfy a command requirement.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(tag = "state", rename_all = "camelCase")]
pub enum Decision {
    /// All five sources explicitly support this flag.
    Available,
    /// Evidence is incomplete.
    Unknown {
        /// Safe reason for suppressing the flag.
        reason: Reason,
    },
    /// At least one source denies support.
    Unavailable {
        /// Safe reason for suppressing the flag.
        reason: Reason,
    },
}

const UNKNOWN: Decision = Decision::Unknown {
    reason: Reason::NotProbed,
};

fn flag(value: &Value) -> Result<Decision, DecodeError> {
    let state = value["state"].as_str().ok_or(DecodeError::InvalidPayload)?;
    let reason = match value["reason"].as_str() {
        Some("notLoggedIn") => Reason::NotLoggedIn,
        Some("versionMismatch") => Reason::VersionMismatch,
        Some("notAuthorized") => Reason::NotAuthorized,
        Some("notProbed") => Reason::NotProbed,
        Some("unsupported") => Reason::Unsupported,
        _ if state == "unavailable" => Reason::Unsupported,
        _ => Reason::NotProbed,
    };
    Ok(match state {
        "available" => Decision::Available,
        "unavailable" => Decision::Unavailable { reason },
        "unknown" => Decision::Unknown { reason },
        _ => UNKNOWN,
    })
}

/// Sanitized feature evidence from one source for the selected versions.
pub struct Offer(BTreeMap<&'static str, Decision>);

impl Offer {
    /// Build one source from verified, local feature evidence. Denials win
    /// over conflicting claims. Omitted and unrecognized flags stay unknown.
    /// This does not authorize an operation or replace the other sources.
    pub fn support(available: &[&str], unsupported: &[&str]) -> Self {
        let mut known = BTreeMap::new();
        for &name in FLAGS {
            if unsupported.contains(&name) {
                known.insert(
                    name,
                    Decision::Unavailable {
                        reason: Reason::Unsupported,
                    },
                );
            } else if available.contains(&name) {
                known.insert(name, Decision::Available);
            }
        }
        Self(known)
    }

    /// Decode a bounded v1 object with a capabilities map. Reject wrong versions,
    /// malformed known flags and duplicate keys. Ignore unknown feature names
    /// and unrelated response fields. Protect raw input and probe diagnostics.
    pub fn decode(version: u64, body: &[u8]) -> Result<Self, DecodeError> {
        if version != VERSION {
            return Err(DecodeError::UnsupportedVersion);
        }
        let Checked(value): Checked =
            serde_json::from_slice(body).map_err(|_| DecodeError::InvalidPayload)?;
        let flags = value["capabilities"]
            .as_object()
            .ok_or(DecodeError::InvalidPayload)?;
        let mut known = BTreeMap::new();
        for &name in FLAGS {
            if let Some(raw) = flags.get(name) {
                known.insert(name, flag(raw)?);
            }
        }
        Ok(Self(known))
    }
}

/// Supply fresh, scope-matched evidence for each check. Discard on changes to
/// server, user, policy, profile or executable version, workspace, model,
/// binding or client version. The client can restrict but cannot grant a flag.
pub struct Sources {
    /// Features enabled by the serving implementation.
    pub server: Offer,
    /// Negotiated adapter or platform support for this operation.
    pub adapter: Offer,
    /// Features supported by the selected model.
    pub model: Offer,
    /// Effective server policy and current user grants.
    pub policy: Offer,
    /// Supported features of the negotiated client version.
    pub client: Offer,
}

/// Failure safe to report without echoing provider or command data.
#[derive(Debug, PartialEq, Eq, thiserror::Error)]
#[error("Unsupported capability")]
pub struct Suppressed(Reason);

impl Suppressed {
    /// Stable public error code for a rejected command.
    pub fn code(&self) -> ErrorCode {
        ErrorCode::UnsupportedCapability
    }

    /// Safe explanation for the first unmet requirement.
    pub fn reason(&self) -> Reason {
        self.0
    }
}

impl Sources {
    /// Intersect known flags. Policy denials take precedence. Explicit
    /// unavailability outweighs unknown support. Missing flags stay off.
    pub fn decision(&self, name: &str) -> Decision {
        if !FLAGS.contains(&name) {
            return UNKNOWN;
        }
        let mut result = Decision::Available;
        for offer in [
            &self.policy,
            &self.server,
            &self.adapter,
            &self.model,
            &self.client,
        ] {
            let current = offer.0.get(name).copied().unwrap_or(UNKNOWN);
            match current {
                Decision::Unavailable { .. } => return current,
                Decision::Unknown { .. } if result == Decision::Available => result = current,
                _ => (),
            }
        }
        result
    }

    fn require(&self, name: &str) -> Result<(), Suppressed> {
        match self.decision(name) {
            Decision::Available => Ok(()),
            Decision::Unavailable { reason } | Decision::Unknown { reason } => {
                Err(Suppressed(reason))
            }
        }
    }

    /// Check optional command features against current evidence before invoking
    /// a handler. Never substitute another operation. Success still requires
    /// authorization, resource checks and validation of actual parameter values.
    pub fn check_command<A>(&self, command: &Command<A>) -> Result<(), Suppressed> {
        use Operation::*;
        let parts = match command.operation() {
            Start { content, overrides } => {
                if let Some(fields) = overrides {
                    for key in fields.keys() {
                        match key.as_str() {
                            "model" | "thinking" | "reasoning" | "sandbox" | "plan" => {
                                self.require(key)?
                            }
                            _ => return Err(Suppressed(Reason::Unsupported)),
                        }
                    }
                }
                content
            }
            Steer { content, .. } => {
                self.require("steer")?;
                content
            }
            FollowUp { content, .. } => {
                self.require("followUp")?;
                content
            }
            QueueAdd { content, .. } | QueueUpdate { content, .. } => {
                self.require("queue")?;
                content
            }
            QueueCancel { .. } => return self.require("queue"),
            Interrupt { .. } => return self.require("interrupt"),
            ApprovalRespond { .. } => return self.require("approval"),
            InputRespond { .. } => return self.require("input"),
            Resume { .. } => return self.require("resume"),
            HandoffConfirm { .. } | DispatchResolve { .. } => return Ok(()),
        };
        if parts
            .iter()
            .any(|part| matches!(part, Part::Image { .. } | Part::File { .. }))
        {
            self.require("attachments")?;
        }
        Ok(())
    }
}
