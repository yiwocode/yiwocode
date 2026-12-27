//! Closed command payloads. All target IDs and paths still require resource checks.

use crate::value::present;
use crate::{Id, Text};
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};

/// An ordered input part. File references are relative to the server workspace.
#[derive(Deserialize, Serialize, PartialEq)]
#[serde(
    tag = "type",
    rename_all = "snake_case",
    rename_all_fields = "camelCase",
    deny_unknown_fields
)]
pub enum Part {
    /// User-authored text.
    Text {
        /// Preserve the original content without interpreting it as metadata.
        text: Text,
    },
    /// Reference to an uploaded image.
    Image {
        /// Attachment to authorize before use.
        attachment_id: Id,
    },
    /// Reference to an uploaded file.
    File {
        /// Attachment to authorize before use.
        attachment_id: Id,
    },
    /// Workspace file reference.
    FileReference {
        /// The server must resolve and verify containment before any file access.
        path: Text,
        /// Required for live dispatch. Legacy preflight accepts an unversioned path.
        #[serde(
            default,
            deserialize_with = "present",
            skip_serializing_if = "Option::is_none"
        )]
        version: Option<Id>,
    },
    /// An inclusive range of lines from one immutable workspace file version.
    LineReference {
        /// Path within the authorized workspace.
        path: Text,
        /// Same opaque version as the whole-file selection.
        version: Id,
        /// First selected line, starting at one.
        start_line: u32,
        /// Last selected line, inclusive.
        end_line: u32,
    },
    /// An explicit menu selection, never parsed from a prompt.
    NativeCommand {
        /// Canonical name without a slash.
        name: Id,
        /// Optional typed argument. Command-specific validation is mandatory.
        #[serde(
            default,
            deserialize_with = "present",
            skip_serializing_if = "Option::is_none"
        )]
        argument: Option<Text<4004>>,
    },
}

/// Payload selected by the v1 operation name. Decode the enclosing [super::Command]
/// to enforce the full contract before passing any fields to an application.
#[derive(Deserialize, Serialize, PartialEq)]
#[serde(
    tag = "type",
    content = "payload",
    rename_all_fields = "camelCase",
    deny_unknown_fields
)]
pub enum Operation {
    /// Negotiated native operation. Requires a current typed descriptor.
    #[serde(rename = "native.action")]
    Native(Box<crate::native::Action>),
    /// Begin a new turn.
    #[serde(rename = "turn.start")]
    Start {
        /// Ordered user input.
        content: Vec<Part>,
        /// Transient parameters subject to the negotiated allowlist.
        #[serde(
            default,
            deserialize_with = "present",
            skip_serializing_if = "Option::is_none"
        )]
        overrides: Option<Map<String, Value>>,
    },
    /// Steer a running turn.
    #[serde(rename = "turn.steer")]
    Steer {
        /// Target turn.
        turn_id: Id,
        /// Additional user input.
        content: Vec<Part>,
    },
    /// Request a native follow-up.
    #[serde(rename = "turn.follow_up")]
    FollowUp {
        /// Target turn.
        turn_id: Id,
        /// Follow-up input.
        content: Vec<Part>,
    },
    /// Interrupt a specific turn.
    #[serde(rename = "turn.interrupt")]
    Interrupt {
        /// Target turn.
        turn_id: Id,
    },
    /// Queue input for the selected binding.
    #[serde(rename = "queue.add")]
    QueueAdd {
        /// Target binding.
        binding_id: Id,
        /// Queued input.
        content: Vec<Part>,
    },
    /// Replace queued input.
    #[serde(rename = "queue.update")]
    QueueUpdate {
        /// Entry to edit.
        entry_id: Id,
        /// Replacement input.
        content: Vec<Part>,
    },
    /// Request cancellation of a queue entry.
    #[serde(rename = "queue.cancel")]
    QueueCancel {
        /// Entry to cancel.
        entry_id: Id,
    },
    /// Answer an approval request.
    #[serde(rename = "approval.respond")]
    ApprovalRespond {
        /// Pending approval.
        approval_id: Id,
        /// Must match one of the pending options.
        decision: Text,
    },
    /// Respond to an ordinary input prompt.
    #[serde(rename = "input.respond")]
    InputRespond {
        /// Pending prompt.
        input_id: Id,
        /// May be empty. Never use this channel for passwords.
        value: String,
    },
    /// Confirm a previously reviewed handoff.
    #[serde(rename = "handoff.confirm")]
    HandoffConfirm {
        /// Recheck the preview owner, device, revision and expiry before consumption.
        preview_id: Id,
    },
    /// Resume the current binding.
    #[serde(rename = "session.resume")]
    Resume {
        /// Target binding.
        binding_id: Id,
    },
    /// Close an uncertain dispatch without replaying it.
    #[serde(rename = "dispatch.resolve")]
    DispatchResolve {
        /// Attempt being reconciled.
        attempt_id: Id,
        /// Must be closeWithoutRetry.
        decision: Text,
        /// Must be explicitly true.
        acknowledge_risk: bool,
    },
}
