//! Keep the RPC identity and deadline private to one live SDK invocation.
use super::{Error, Event, Result};
use crate::infrastructure::pi::{DialogKind, Pi, PiDialog, PiEvent, Reply};
use serde_json::Value;
use std::{num::NonZeroU64, time::Instant};
use yiwocode_protocol::events::snapshot::ReplyFormat;

pub(super) struct Dialogs {
    rpc: Pi,
    sequence: u64,
    open: Option<PiDialog>,
    sent: bool,
}

impl Dialogs {
    pub(super) fn new(generation: u64) -> Self {
        Self {
            rpc: Pi::new(NonZeroU64::new(generation).unwrap_or(NonZeroU64::MIN)),
            // Workspace approvals use ordinals 1 through 64.
            sequence: 64,
            open: None,
            sent: false,
        }
    }

    pub(super) fn pending(&self) -> bool {
        self.open.is_some()
    }

    pub(super) fn request(&mut self, request: Value) -> Result<Event> {
        if self.pending() {
            return Err(Error::Protocol);
        }
        if request["type"] != "extension_ui_request"
            || request.get("secret").is_some()
            || request.get("isSecret").is_some()
            || !matches!(
                request["method"].as_str(),
                Some("input" | "select" | "confirm" | "editor")
            )
        {
            return Ok(Event::UnsupportedQuestion);
        }
        let Ok(Some(PiEvent::Dialog(dialog))) = self.rpc.inquiry(&request) else {
            return Ok(Event::UnsupportedQuestion);
        };
        let (kind, format) = match dialog.kind() {
            DialogKind::Select(options) => (
                "Selection",
                ReplyFormat::Select {
                    options: options.clone(),
                },
            ),
            DialogKind::Confirm => ("Confirmation · Reply yes or no", ReplyFormat::Confirm),
            DialogKind::Input => ("Input", ReplyFormat::Input),
            DialogKind::Editor => ("Editor", ReplyFormat::Editor),
        };
        let detail = format!(
            "Pi extension · {kind}\n{}\n{}",
            dialog.title(),
            dialog.detail()
        );
        let timeout = dialog.deadline().saturating_duration_since(Instant::now());
        if !format.valid()
            || matches!(&format, ReplyFormat::Select { options }
                if options.iter().any(|s| !crate::domain::native::safe_label(s)))
            || timeout.as_secs() == 0
            || dialog.title().trim().is_empty()
            || !detail.split('\n').all(crate::domain::native::safe_label)
        {
            return Ok(Event::UnsupportedQuestion);
        }
        self.sequence += 1;
        self.open = Some(dialog);
        Ok(Event::Question {
            key: self.sequence,
            detail,
            count: 1,
            timeout,
            format: Some(format),
        })
    }

    pub(super) fn answer(&mut self, key: u64, value: &str) -> Result<Value> {
        let dialog = self
            .open
            .as_ref()
            .filter(|_| key == self.sequence && !self.sent)
            .ok_or(Error::Protocol)?;
        let reply = match dialog.kind() {
            DialogKind::Confirm => Reply::Confirm(match value {
                "yes" => true,
                "no" => false,
                _ => return Err(Error::Protocol),
            }),
            DialogKind::Input if !ReplyFormat::Input.accepts(value) => return Err(Error::Protocol),
            DialogKind::Editor if !ReplyFormat::Editor.accepts(value) => {
                return Err(Error::Protocol);
            }
            _ => Reply::Text(value),
        };
        let bytes = self
            .rpc
            .answer(dialog, reply)
            .map_err(|_| Error::Protocol)?;
        self.sent = true;
        Ok(serde_json::from_slice(&bytes)?)
    }

    pub(super) fn resolve(&mut self, key: u64) -> Result<Event> {
        if !self.sent || key != self.sequence || self.open.take().is_none() {
            return Err(Error::Protocol);
        }
        self.sent = false;
        Ok(Event::Resolved(key))
    }
}

#[test]
fn dialog_answers_are_single_use_and_never_grant_a_tool() {
    use serde_json::json;
    let mut dialogue = Dialogs::new(1);
    let request = json!({"type":"extension_ui_request","method":"select","title":"Choose","options":["a","b"],"id":"r"});
    let Event::Question {
        key,
        format: Some(format),
        ..
    } = dialogue.request(request.clone()).unwrap()
    else {
        panic!()
    };
    assert!(!format.accepts("unknown"));
    assert!(dialogue.answer(key, "unknown").is_err());
    assert!(dialogue.answer(1, "a").is_err());
    let answer = dialogue.answer(key, "b").unwrap();
    assert_eq!(
        answer,
        json!({"type":"extension_ui_response","id":"r","value":"b"})
    );
    assert!(dialogue.answer(key, "a").is_err());
    assert!(dialogue.resolve(key + 1).is_err());
    assert!(matches!(dialogue.resolve(key), Ok(Event::Resolved(_))));
    assert!(matches!(
        dialogue.request(request),
        Ok(Event::UnsupportedQuestion)
    ));
    let unsafe_option = json!({"type":"extension_ui_request","method":"select","title":"Choose","options":["a\u{202e}b"],"id":"unsafe"});
    assert!(matches!(
        dialogue.request(unsafe_option),
        Ok(Event::UnsupportedQuestion)
    ));
    let secret = json!({"type":"extension_ui_request","method":"input","id":"s","isSecret":true});
    assert!(matches!(
        dialogue.request(secret),
        Ok(Event::UnsupportedQuestion)
    ));
}
