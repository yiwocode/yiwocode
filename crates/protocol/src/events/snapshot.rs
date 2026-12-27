//! Session recovery projections. Only Replay validates an entire snapshot against
//! the subscribed stream. Historical attribution is descriptive, never authority.

use super::{ReplayError, check, origin};
use crate::{Id, Text, Timestamp};
use serde::Deserialize;
use serde_json::Value;
use std::collections::HashSet;

/// Authorized member and channel at the time of the operation.
#[derive(Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Actor {
    /// Session-local member reference.
    pub actor_id: Id,
    /// Original web or CLI channel.
    pub client_kind: Text,
}

/// Historical execution configuration.
#[derive(Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Execution {
    /// Selected Pi or RPi model for this turn when explicitly overridden.
    #[serde(default, deserialize_with = "crate::value::present")]
    pub turn_model: Option<Text<128>>,
    /// Original binding.
    pub binding_id: Id,
    /// Provider used then.
    pub provider: Id,
    /// Historical profile.
    pub profile_id: Id,
    /// Immutable profile version.
    pub profile_revision: u64,
}

/// Independently visible historical groups. Never fill gaps from the current binding.
#[derive(Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Attribution {
    /// Authorized initiator, when available.
    #[serde(default, deserialize_with = "crate::value::present")]
    pub actor: Option<Actor>,
    /// Authorized execution details, when available.
    #[serde(default, deserialize_with = "crate::value::present")]
    pub execution: Option<Execution>,
}

/// Binding at the snapshot position.
#[derive(Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct Binding {
    /// Current binding.
    pub binding_id: Id,
    /// Current profile.
    pub profile_id: Id,
    /// Current profile version.
    pub profile_revision: u64,
    /// Authorized execution target when exposed by the server.
    #[serde(default, deserialize_with = "crate::value::present")]
    pub provider: Option<Id>,
    /// Execution host label.
    #[serde(default, deserialize_with = "crate::value::present")]
    pub host: Option<Text<512>>,
    /// Registered directory relative to the host's project parent.
    #[serde(default, deserialize_with = "crate::value::present")]
    pub root: Option<Text<4096>>,
    /// Session model.
    #[serde(default, deserialize_with = "crate::value::present")]
    pub model: Option<Text<512>>,
    /// Session reasoning effort.
    #[serde(default, deserialize_with = "crate::value::present")]
    pub effort: Option<Text<512>>,
}

/// Active turn at the snapshot position.
#[derive(Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct Turn {
    /// Active turn reference.
    pub turn_id: Id,
    /// Explicit platform queue available for this turn and viewer.
    #[serde(default)]
    pub platform_queue: bool,
    /// Optional live actions offered to this viewer for this running turn.
    #[serde(default)]
    pub live_actions: Vec<Text>,
    /// Nonterminal lifecycle state.
    pub state: Text,
    /// Authorized historical origin.
    #[serde(default, deserialize_with = "crate::value::present")]
    pub attribution: Option<Attribution>,
}

/// One authorized timeline item.
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Item {
    /// Owning turn.
    pub turn_id: Id,
    /// Timeline identifier.
    pub item_id: Id,
    /// Item category.
    pub kind: Text,
    /// Authorship role, separate from the initiator.
    #[serde(default, deserialize_with = "crate::value::present")]
    pub role: Option<Text>,
    /// Accumulated user or agent content. Keep out of diagnostics.
    pub text: String,
    /// Authorized historical origin.
    #[serde(default, deserialize_with = "crate::value::present")]
    pub attribution: Option<Attribution>,
}

/// Pending approval projected for this viewer.
#[derive(Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct Approval {
    /// Pending approval.
    pub approval_id: Id,
    /// Target turn.
    pub turn_id: Id,
    /// Current view only. Recheck rights before accepting any decision.
    pub can_respond: bool,
    /// Choices visible only to an eligible responder.
    #[serde(default, deserialize_with = "crate::value::present")]
    pub options: Option<Vec<Text>>,
    /// Authorized operation and scope. Treat native text as untrusted.
    #[serde(default, deserialize_with = "crate::value::present")]
    pub detail: Option<Text>,
}

/// Reply contract for one live native dialog. Confirmation never grants
/// workspace access. Options are exact untrusted labels, not commands.
#[derive(serde::Serialize, Deserialize, PartialEq, Eq)]
#[serde(tag = "kind", rename_all = "camelCase", deny_unknown_fields)]
pub enum ReplyFormat {
    /// Select exactly one offered value.
    Select {
        /// Distinct, single-line choices.
        options: Vec<String>,
    },
    /// Reply with the literal yes or no.
    Confirm,
    /// One line of ordinary text.
    Input,
    /// Editable multiline text.
    Editor,
}

impl ReplyFormat {
    /// Check a bounded, displayable contract independently of the provider.
    pub fn valid(&self) -> bool {
        let Self::Select { options } = self else {
            return true;
        };
        (1..=64).contains(&options.len())
            && options.iter().map(String::len).sum::<usize>() <= 8192
            && options.iter().all(|s| {
                !s.trim().is_empty() && s.len() <= 4096 && !s.chars().any(char::is_control)
            })
            && options.iter().collect::<HashSet<_>>().len() == options.len()
    }

    /// Validate the answer at submission and again before native delivery.
    pub fn accepts(&self, value: &str) -> bool {
        self.valid()
            && !value.trim().is_empty()
            && value.len() <= 4096
            && !value.contains(['\r', '\0'])
            && match self {
                Self::Select { options } => options.iter().any(|s| s == value),
                Self::Confirm => matches!(value, "yes" | "no"),
                Self::Input => !value.contains('\n'),
                Self::Editor => true,
            }
    }
}

/// Pending ordinary input.
#[derive(Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct Input {
    /// Prompt identifier.
    pub input_id: Id,
    /// Associated turn.
    pub turn_id: Id,
    /// Number of answers required by the native question.
    #[serde(default, deserialize_with = "crate::value::present")]
    pub question_count: Option<u8>,
    /// Optional format for a single interactive question.
    #[serde(default, deserialize_with = "crate::value::present")]
    pub reply_format: Option<ReplyFormat>,
    /// Prompt for display.
    pub prompt: Text,
}

/// Queued work visible to the viewer.
#[derive(Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct QueueEntry {
    /// Entry reference.
    pub entry_id: Id,
    /// Target binding.
    pub binding_id: Id,
    /// Authorized queued message. Keep out of diagnostics.
    #[serde(default, deserialize_with = "crate::value::present")]
    pub text: Option<String>,
    /// Recorded revision.
    pub revision: u64,
    /// Current queue state.
    pub state: Text,
}

/// Projected dispatch attempt.
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Dispatch {
    /// Attempt reference.
    pub attempt_id: Id,
    /// Target binding.
    pub binding_id: Id,
    /// Submitted operation.
    pub operation: Text,
    /// Observed delivery state.
    pub state: Text,
    /// Associated turn.
    #[serde(default, deserialize_with = "crate::value::present")]
    pub turn_id: Option<Id>,
    /// Associated queue entry.
    #[serde(default, deserialize_with = "crate::value::present")]
    pub entry_id: Option<Id>,
}

/// Pending handoff without preview credentials.
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Handoff {
    /// Target profile.
    pub target_profile_id: Id,
    /// Selected transfer mode.
    pub mode: Text,
    /// Current handoff state.
    pub state: Text,
    /// Owner-visible delivery identifier for resolving an uncertain handoff.
    #[serde(default, deserialize_with = "crate::value::present")]
    pub attempt_id: Option<Id>,
    /// Expiry when available.
    #[serde(default, deserialize_with = "crate::value::present")]
    pub expires_at: Option<Timestamp>,
}

/// Validated recovery state exposed through a read-only Replay view.
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Snapshot {
    /// Server identity.
    pub server_id: Id,
    /// Restore generation.
    pub epoch: Id,
    /// Latest project revision that interrupted the owner's execution access.
    #[serde(default)]
    pub draft_reset: u64,
    /// Target session.
    pub session_id: Id,
    /// Last contiguous applied sequence.
    pub through_seq: u64,
    /// Control revision independent of sequence.
    pub revision: u64,
    /// Shared recipient. Check independently authorized prompts before responding.
    #[serde(default)]
    pub shared: bool,
    /// Session lifecycle state.
    pub state: Text,
    /// Current binding, independent of historical items.
    pub binding: Binding,
    /// Current turn when present.
    pub active_turn: Option<Turn>,
    /// Incomplete items.
    pub open_items: Vec<Item>,
    /// Bounded recent history.
    pub recent_items: Vec<Item>,
    /// Visible pending approvals.
    pub approvals: Vec<Approval>,
    /// Visible input prompts.
    pub inputs: Vec<Input>,
    /// Visible queue.
    pub queue: Vec<QueueEntry>,
    /// Dispatch projections at snapshot time.
    pub dispatches: Vec<Dispatch>,
    /// Pending handoff when present.
    pub handoff: Option<Handoff>,
}

impl Snapshot {
    pub(super) fn parse(value: Value) -> Result<Self, ReplayError> {
        // Require explicit nulls for absent objects. Serde otherwise treats
        // missing Option fields as absent and can accept positional arrays.
        check(value.is_object() && value["binding"].is_object())?;
        for name in ["activeTurn", "handoff"] {
            check(
                value
                    .get(name)
                    .is_some_and(|v| v.is_null() || v.is_object()),
            )?;
        }
        if !value["activeTurn"].is_null() {
            origin(&value["activeTurn"])?;
            check(matches!(
                value["activeTurn"]["state"].as_str(),
                Some(
                    "accepted"
                        | "running"
                        | "waiting_approval"
                        | "waiting_input"
                        | "cancelling"
                        | "unknown"
                )
            ))?;
        }
        for name in [
            "openItems",
            "recentItems",
            "approvals",
            "inputs",
            "queue",
            "dispatches",
        ] {
            for row in value[name].as_array().ok_or(ReplayError::Invalid)? {
                check(row.is_object())?;
                match name {
                    "openItems" | "recentItems" => origin(row)?,
                    "queue" => check(matches!(
                        row["state"].as_str(),
                        Some("queued" | "claimed" | "blocked" | "attempting" | "unknown")
                    ))?,
                    "dispatches" => check(matches!(
                        row["state"].as_str(),
                        Some(
                            "attempting"
                                | "dispatched"
                                | "unknown"
                                | "closed"
                                | "completed"
                                | "failed"
                        )
                    ))?,
                    _ => (),
                }
            }
        }
        let snapshot: Self = serde_json::from_value(value).map_err(|_| ReplayError::Invalid)?;
        check(matches!(snapshot.state.as_str(), "active" | "archived"))?;
        if let Some(handoff) = &snapshot.handoff {
            check(
                !snapshot.shared
                    && (handoff.attempt_id.is_none() || handoff.state.as_str() == "unknown"),
            )?;
            check(
                matches!(
                    handoff.state.as_str(),
                    "previewed" | "confirmed" | "unknown"
                ) && matches!(handoff.mode.as_str(), "Empty" | "Summary" | "Full"),
            )?;
        }
        if let Some(turn) = &snapshot.active_turn {
            check(
                !turn.platform_queue
                    || (!snapshot.shared
                        && matches!(
                            turn.state.as_str(),
                            "accepted" | "running" | "waiting_approval" | "waiting_input"
                        )),
            )?;
            let mut actions = HashSet::new();
            check(
                turn.live_actions.is_empty()
                    || (!snapshot.shared
                        && turn.state.as_str() == "running"
                        && turn.live_actions.iter().all(|action| {
                            matches!(action.as_str(), "turn.steer" | "turn.follow_up")
                                && actions.insert(action.as_str())
                        })),
            )?;
        }
        for input in &snapshot.inputs {
            if let Some(format) = &input.reply_format {
                check(input.question_count == Some(1) && format.valid())?;
            }
            if let Some(count) = input.question_count {
                check(
                    !snapshot.shared
                        && (1..=8).contains(&count)
                        && input.prompt.as_str().len() <= 16384
                        && snapshot.active_turn.as_ref().is_some_and(|t| {
                            t.turn_id == input.turn_id && t.state.as_str() == "waiting_input"
                        }),
                )?;
            }
        }
        let mut entries = HashSet::new();
        for entry in &snapshot.queue {
            if let Some(text) = &entry.text {
                check(
                    !snapshot.shared
                        && entry.binding_id == snapshot.binding.binding_id
                        && text.len() <= 4096
                        && !matches!(text.trim(), "" | "/compact"),
                )?;
            }
            check(entries.insert(entry.entry_id.as_str()))?;
        }
        let mut ids = HashSet::new();
        for item in snapshot.open_items.iter().chain(&snapshot.recent_items) {
            check(ids.insert(item.item_id.as_str()))?;
        }
        for approval in &snapshot.approvals {
            check(approval.can_respond == approval.options.is_some())?;
            if let Some(options) = &approval.options {
                let mut unique = HashSet::new();
                check(!options.is_empty() && options.iter().all(|v| unique.insert(v.as_str())))?;
            }
        }
        Ok(snapshot)
    }
}
