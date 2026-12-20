//! Only the original dialog handle can answer. Repeated native IDs and
//! fire-and-forget UI notifications never create another input owner.
use super::{HashSet, MAX_TEXT, Phase, Pi, PiError, PiEvent, Result, Value, Zeroizing, json, line};
use std::{
    sync::Arc,
    time::{Duration, Instant},
};

/// Supported native dialog shapes. A confirmation is not a platform grant.
pub enum DialogKind {
    Select(Vec<String>),
    Confirm,
    Input,
    Editor,
}

/// One response to an extension. The caller verifies the authorized actor
/// and records the decision before obtaining any response bytes.
pub enum Reply<'a> {
    Text(&'a str),
    Confirm(bool),
    Cancel,
}

/// Opaque host interaction. Treat every label and option as untrusted text.
pub struct PiDialog(Arc<Dialog>);
struct Dialog {
    id: String,
    title: String,
    detail: String,
    kind: DialogKind,
    deadline: Instant,
}

fn text(value: &Value) -> Result<&str> {
    value
        .as_str()
        .filter(|s| s.len() <= 4096)
        .ok_or(PiError::Protocol)
}

impl PiDialog {
    /// Native prompt title, never an authorization decision.
    pub fn title(&self) -> &str {
        &self.0.title
    }
    /// Additional message, placeholder or prefilled editor text.
    pub fn detail(&self) -> &str {
        &self.0.detail
    }
    /// Dialog shape to present to an authorized actor.
    pub fn kind(&self) -> &DialogKind {
        &self.0.kind
    }
    /// Local upper bound. The host must stop waiting by this instant.
    pub fn deadline(&self) -> Instant {
        self.0.deadline
    }
    pub(super) fn encode(&self, reply: Reply<'_>) -> Result<Zeroizing<Vec<u8>>> {
        let mut data = json!({"type":"extension_ui_response","id":self.0.id});
        match (self.kind(), reply) {
            (_, Reply::Cancel) => data["cancelled"] = json!(true),
            (DialogKind::Confirm, Reply::Confirm(v)) => data["confirmed"] = json!(v),
            (DialogKind::Select(options), Reply::Text(v)) if options.iter().any(|s| s == v) => {
                data["value"] = json!(v)
            }
            (DialogKind::Input | DialogKind::Editor, Reply::Text(v)) if v.len() <= MAX_TEXT => {
                data["value"] = json!(v)
            }
            _ => return Err(PiError::State),
        }
        line(data)
    }
}

impl Pi {
    pub(super) fn inquiry(&mut self, v: &Value) -> Result<Option<PiEvent>> {
        let method = v["method"].as_str().ok_or(PiError::Protocol)?;
        let id = text(&v["id"])?;
        if id.is_empty() || id.len() > 128 || id.chars().any(char::is_control) {
            return Err(PiError::Protocol);
        }
        if matches!(method, "setStatus" | "setWidget") {
            if !self.aborting {
                if self.seen.contains(id) {
                    return Err(PiError::Protocol);
                }
                self.extensions
                    .update(id, Self::extension_kind(method)?, v)?;
            }
            return Ok(None);
        }
        if matches!(method, "notify" | "setTitle" | "set_editor_text") {
            return Ok(None);
        }
        if self.aborting
            || self.extensions.contains(id)
            || self.pending.is_some()
            || self.phase == Phase::Settle
            || self.seen.len() >= 128
            || !self.seen.insert(id.into())
        {
            return Err(PiError::Protocol);
        }
        let (kind, field) = match method {
            "select" => {
                let options = v["options"]
                    .as_array()
                    .filter(|items| (1..=64).contains(&items.len()))
                    .ok_or(PiError::Protocol)?;
                let mut distinct = HashSet::new();
                let mut choices = Vec::new();
                for option in options {
                    let label = text(option)?;
                    if label.trim().is_empty() || !distinct.insert(label) {
                        return Err(PiError::Protocol);
                    }
                    choices.push(label.into());
                }
                (DialogKind::Select(choices), "message")
            }
            "confirm" => (DialogKind::Confirm, "message"),
            "input" => (DialogKind::Input, "placeholder"),
            "editor" => (DialogKind::Editor, "prefill"),
            _ => return Err(PiError::Unsupported),
        };
        let timeout = match v.get("timeout") {
            None => 300_000,
            Some(n) => n
                .as_u64()
                .filter(|n| *n > 0)
                .ok_or(PiError::Protocol)?
                .min(300_000),
        };
        let data = Arc::new(Dialog {
            id: id.into(),
            kind,
            title: text(&v["title"])?.into(),
            detail: v
                .get(field)
                .map(text)
                .transpose()?
                .unwrap_or_default()
                .into(),
            deadline: Instant::now() + Duration::from_millis(timeout),
        });
        self.pending = Some(PiDialog(Arc::clone(&data)));
        Ok(Some(PiEvent::Dialog(PiDialog(data))))
    }

    /// Encode once for the current process's live dialog. Invalid, stale or
    /// mismatched replies yield no output. Never retry an uncertain write.
    pub fn answer(&mut self, dialog: &PiDialog, reply: Reply<'_>) -> Result<Zeroizing<Vec<u8>>> {
        self.answer_at(dialog, reply, Instant::now())
    }
    pub(super) fn answer_at(
        &mut self,
        dialog: &PiDialog,
        reply: Reply<'_>,
        now: Instant,
    ) -> Result<Zeroizing<Vec<u8>>> {
        let current = self.pending.as_ref().ok_or(PiError::State)?;
        if !Arc::ptr_eq(&dialog.0, &current.0) || !self.line.is_empty() {
            return Err(PiError::State);
        }
        if now >= dialog.deadline() {
            self.close();
            return Err(PiError::State);
        }
        let bytes = current.encode(reply)?;
        self.pending = None;
        Ok(bytes)
    }
}
