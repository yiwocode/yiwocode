//! State for one invocation inside an authorized session stream. The caller
//! owns the contiguous stream cursor, receipt store and atomic reservations.

use super::{Definition, Input, Proof};
use crate::{
    Id, Text, Timestamp, VERSION,
    capabilities::{Origin, Sources},
    checked_json,
    command::Command,
    error::ErrorCode,
    events::{activity_attribution, snapshot::Execution},
};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};

/// Terminal result. Unknown never permits an automatic retry.
#[derive(Deserialize, Serialize, PartialEq)]
#[serde(
    tag = "kind",
    rename_all = "camelCase",
    rename_all_fields = "camelCase",
    deny_unknown_fields
)]
pub enum Outcome {
    /// Authorized read result.
    Data { result_id: Id },
    /// Rechecked effective setting.
    Applied { option_id: Id },
    /// Verified effect, for example an authorized diff or a child result.
    Effect { receipt_id: Id },
    /// Observed process termination.
    Exit { code: i32, receipt_id: Id },
    /// Safe public failure.
    Failed { code: ErrorCode },
    /// Confirmed cancellation.
    Cancelled {},
    /// An effect may have occurred. Reconcile before continuing.
    Unknown { attempt_id: Id },
}

/// One authorized observation. Never synthesize completion from an acknowledgement.
#[derive(Deserialize, Serialize, PartialEq)]
#[serde(
    tag = "kind",
    rename_all = "camelCase",
    rename_all_fields = "camelCase",
    deny_unknown_fields
)]
pub enum Signal {
    /// Native operation has started.
    Started {},
    /// Sanitized output, separate from thinking.
    Output { text: Text<4096> },
    /// An identified tool call.
    ToolStarted { child_id: Id },
    /// An identified subagent invocation.
    AgentStarted { child_id: Id },
    /// A child ended with its own result.
    ChildEnded { child_id: Id, outcome: Outcome },
    /// One ordinary input request.
    Question {
        feature: Id,
        interaction_id: Id,
        prompt: Text<4096>,
    },
    /// Current decision candidates for an approval.
    Approval {
        feature: Id,
        interaction_id: Id,
        options: Vec<Id>,
    },
    /// Observed answer to a request.
    Resolved { interaction_id: Id, response_id: Id },
    /// Native terminal observation.
    Ended { outcome: Outcome },
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Payload {
    binding_id: Id,
    generation: Id,
    operation_id: Id,
    invocation_id: Id,
    revision: u64,
    signal: Signal,
}

enum Pending {
    Question(String),
    Approval(String, Vec<String>),
    Submitted(String),
}

/// A projection for one authorized viewer, bounded by the stream budget.
/// Drop on scope change. Construct again from the accepted request and
/// validated historical descriptor when replaying the original stream.
pub struct Invocation {
    session: String,
    execution: Option<Execution>,
    binding: String,
    generation: String,
    operation: String,
    feature: String,
    proof: Proof,
    acp: bool,
    id: String,
    option: Option<String>,
    seq: u64,
    revision: u64,
    started: bool,
    closed: bool,
    cancelling: bool,
    uncertain_child: bool,
    pending: BTreeMap<String, Pending>,
    children: BTreeSet<String>,
    used: BTreeSet<String>,
}

impl Invocation {
    /// Validate a new invocation. Persist it only after all independent
    /// authorization, approval, resource, state and receipt checks pass.
    pub fn begin<A>(
        command: &Command<A>,
        definition: &Definition<'_>,
        sources: &Sources,
        origin: Origin<'_>,
    ) -> Result<Self, ErrorCode> {
        let action = definition.checked(command, sources, origin)?;
        if !definition.proof.allowed(definition.feature)
            || &action.invocation_id != command.request_id()
            || !definition.accepts(&action.input)
        {
            return Err(ErrorCode::InvalidArgument);
        }
        Ok(Self {
            session: definition.session.into(),
            execution: None,
            binding: definition.binding.into(),
            generation: definition.generation.into(),
            operation: definition.operation.into(),
            feature: definition.feature.into(),
            proof: definition.proof,
            acp: matches!(origin, Origin::Acp(_)),
            id: action.invocation_id.as_str().into(),
            option: match &action.input {
                Input::Configure { option_id } => Some(option_id.as_str().into()),
                _ => None,
            },
            seq: 0,
            revision: command.expected_revision(),
            started: false,
            closed: false,
            cancelling: false,
            uncertain_child: false,
            pending: BTreeMap::new(),
            children: BTreeSet::new(),
            used: BTreeSet::new(),
        })
    }

    /// Reserve a response or cancellation once under the caller's transaction.
    /// Check decision rights, current pending native state and receipt first.
    /// A lost reply keeps the reservation. Never redispatch on reconnect.
    pub fn reserve<A>(
        &mut self,
        command: &Command<A>,
        definition: &Definition<'_>,
        sources: &Sources,
        origin: Origin<'_>,
    ) -> Result<(), ErrorCode> {
        let action = definition.checked(command, sources, origin)?;
        let request = command.request_id().as_str();
        if self.closed
            || self.uncertain_child
            || self.cancelling
            || self.session != definition.session
            || self.feature != definition.feature
            || self.proof != definition.proof
            || self.acp != matches!(origin, Origin::Acp(_))
            || self.binding != definition.binding
            || self.operation != definition.operation
            || self.generation != definition.generation
            || self.id != action.invocation_id.as_str()
            || request == self.id
            || command.expected_revision() < self.revision
            || self.used.contains(request)
        {
            return Err(ErrorCode::Conflict);
        }
        let control = match action.input {
            Input::Cancel {} => "interrupt",
            Input::Decide { .. } => "approval",
            Input::Answer { .. } => "input",
            _ => return Err(ErrorCode::InvalidArgument),
        };
        if sources.capability(origin, control).effective != crate::capabilities::Decision::Available
        {
            return Err(ErrorCode::UnsupportedCapability);
        }
        let (interaction, feature) = match &action.input {
            Input::Cancel {} => {
                self.used.insert(request.into());
                self.cancelling = true;
                return Ok(());
            }
            Input::Decide {
                interaction_id,
                option_id,
            } => match self.pending.get(interaction_id.as_str()) {
                Some(Pending::Approval(feature, options))
                    if options.iter().any(|v| v == option_id.as_str()) =>
                {
                    (interaction_id, feature)
                }
                _ => return Err(ErrorCode::Conflict),
            },
            Input::Answer {
                interaction_id,
                text,
            } if super::text_ok(text.as_str(), true, 4096) => {
                match self.pending.get(interaction_id.as_str()) {
                    Some(Pending::Question(feature)) => (interaction_id, feature),
                    _ => return Err(ErrorCode::Conflict),
                }
            }
            _ => return Err(ErrorCode::Conflict),
        };
        if sources.capability(origin, feature).effective != crate::capabilities::Decision::Available
        {
            return Err(ErrorCode::UnsupportedCapability);
        }
        self.used.insert(request.into());
        self.pending.insert(
            interaction.as_str().into(),
            Pending::Submitted(request.into()),
        );
        Ok(())
    }

    /// Apply one authorized native.event from a prechecked contiguous stream.
    /// The stream may interleave other events. Reject old sequences and any
    /// ambiguous correlation without advancing. No raw diagnostics on failure.
    pub fn apply(&mut self, bytes: &[u8]) -> Result<Signal, ErrorCode> {
        let invalid = ErrorCode::InvalidArgument;
        let event = checked_json(bytes).map_err(|_| invalid)?;
        let outcome = &event["payload"]["signal"]["outcome"];
        if outcome["kind"] == "failed"
            && (!outcome["code"].is_string() || outcome["code"] == "OUTCOME_UNKNOWN")
        {
            return Err(invalid);
        }
        let seq = event["seq"].as_u64().ok_or(invalid)?;
        let _: Timestamp =
            serde_json::from_value(event["timestamp"].clone()).map_err(|_| invalid)?;
        let execution = activity_attribution(&event)
            .map_err(|_| invalid)?
            .and_then(|v| v.execution);
        if event["version"] != VERSION
            || event["kind"] != "event"
            || event["type"] != "native.event"
            || event["sessionId"] != self.session
            || event["requestId"] != self.id
            || event.get("turnId").is_some()
            || event.get("itemId").is_some()
            || execution.as_ref().is_some_and(|e| {
                e.binding_id.as_str() != self.binding
                    || self.execution.as_ref().is_some_and(|known| known != e)
            })
            || !event["payload"]["signal"]["kind"].is_string()
            || event["payload"]["signal"]
                .get("outcome")
                .is_some_and(|v| !v["kind"].is_string())
        {
            return Err(invalid);
        }
        let p: Payload = serde_json::from_value(event["payload"].clone()).map_err(|_| invalid)?;
        if self.closed
            || seq <= self.seq
            || p.revision < self.revision
            || p.binding_id.as_str() != self.binding
            || p.generation.as_str() != self.generation
            || p.operation_id.as_str() != self.operation
            || p.invocation_id.as_str() != self.id
        {
            return Err(ErrorCode::Conflict);
        }
        self.transition(&p.signal)?;
        if self.execution.is_none() {
            self.execution = execution;
        }
        self.seq = seq;
        self.revision = p.revision;
        Ok(p.signal)
    }

    fn transition(&mut self, signal: &Signal) -> Result<(), ErrorCode> {
        use Signal::*;
        let conflict = ErrorCode::Conflict;
        match signal {
            Started {} if !self.started => self.started = true,
            Ended { outcome } if self.can_finish(outcome) => self.closed = true,
            _ if !self.started => return Err(conflict),
            Output { .. } => (),
            AgentStarted { child_id } | ToolStarted { child_id } => {
                self.fresh(child_id)?;
                self.children.insert(child_id.as_str().into());
            }
            ChildEnded { child_id, outcome } => {
                if !self.children.remove(child_id.as_str()) {
                    return Err(conflict);
                }
                self.uncertain_child |= matches!(outcome, Outcome::Unknown { .. });
            }
            Question {
                feature,
                interaction_id,
                ..
            } if matches!(
                feature.as_str(),
                "input.answer"
                    | "extension.ui.input"
                    | "extension.ui.editor"
                    | "item.tool.requestUserInput"
            ) =>
            {
                self.fresh(interaction_id)?;
                self.pending.insert(
                    interaction_id.as_str().into(),
                    Pending::Question(feature.as_str().into()),
                );
            }
            Approval {
                feature,
                interaction_id,
                options,
            } if matches!(
                feature.as_str(),
                "approval.command"
                    | "approval.file"
                    | "approval.network"
                    | "approval.patch"
                    | "approval.permissions"
                    | "approval.plan"
                    | "approval.tool"
                    | "item.commandExecution.requestApproval"
                    | "item.fileChange.requestApproval"
                    | "item.permissions.requestApproval"
                    | "extension.ui.confirm"
                    | "extension.ui.select"
            ) =>
            {
                let values: BTreeSet<_> = options.iter().map(|v| v.as_str().to_owned()).collect();
                if options.len() != values.len() || !(1..=64).contains(&options.len()) {
                    return Err(conflict);
                }
                self.fresh(interaction_id)?;
                self.pending.insert(
                    interaction_id.as_str().into(),
                    Pending::Approval(feature.as_str().into(), values.into_iter().collect()),
                );
            }
            Resolved {
                interaction_id,
                response_id,
            } => {
                let response = response_id.as_str();
                if response == self.id {
                    return Err(conflict);
                }
                match self.pending.get(interaction_id.as_str()) {
                    Some(Pending::Submitted(id)) if id == response => (),
                    Some(Pending::Approval(..) | Pending::Question(_))
                        if self.used.insert(response.into()) => {}
                    _ => return Err(conflict),
                }
                self.pending.remove(interaction_id.as_str());
            }
            _ => return Err(conflict),
        }
        Ok(())
    }

    fn fresh(&mut self, id: &Id) -> Result<(), ErrorCode> {
        if id.as_str() == self.id || !self.used.insert(id.as_str().into()) {
            return Err(ErrorCode::Conflict);
        }
        Ok(())
    }

    fn can_finish(&self, outcome: &Outcome) -> bool {
        if matches!(outcome, Outcome::Unknown { .. }) {
            return true;
        }
        if self.uncertain_child || !self.children.is_empty() {
            return false;
        }
        if matches!(outcome, Outcome::Failed { .. } | Outcome::Cancelled {}) {
            return true;
        }
        if !self.started || !self.pending.is_empty() {
            return false;
        }
        match (self.proof, outcome) {
            (Proof::Applied, Outcome::Applied { option_id }) => {
                self.option.as_deref() == Some(option_id.as_str())
            }
            (Proof::Data, Outcome::Data { .. })
            | (Proof::Exit, Outcome::Exit { .. })
            | (Proof::Effect, Outcome::Effect { .. }) => true,
            _ => false,
        }
    }
}
