//! One ordered RPC source per submission. A display observation never owns
//! an interaction handle and never produces a native reply.
use super::{Phase, Pi, PiError, Result, Value, Zeroizing};
use crate::domain::display::{Content, Item, Kind};
use sha2::{Digest, Sha256};
use std::collections::HashMap;

#[derive(Default)]
pub(super) struct Entries {
    bytes: usize,
    receipts: HashMap<String, [u8; 32]>,
    keys: Vec<(Kind, String)>,
    items: Vec<Item>,
}

/// A complete, untrusted, host-only view of the current submission. The
/// host must bind it to the original operation and deliver privately after
/// authorization. Discard on authority loss or process replacement.
pub struct PiExtensions<'a> {
    pub generation: u64,
    pub serial: u64,
    pub items: &'a [Item],
}

impl Pi {
    /// Persistent text methods only. Pi 1.10.0 RPC never sends custom
    /// footer or component-factory content. Report Unsupported for those.
    pub fn extension_kind(method: &str) -> Result<Kind> {
        match method {
            "setStatus" => Ok(Kind::Status),
            "setWidget" => Ok(Kind::Widget),
            _ => Err(PiError::Unsupported),
        }
    }

    /// Read after a successful feed in original stdout order. None means
    /// no display or an invalidated source. Empty items represent a clear.
    pub fn extensions(&self) -> Option<PiExtensions<'_>> {
        if self.aborting
            || matches!(self.phase, Phase::Fresh | Phase::Detached | Phase::Closed)
            || self.extensions.receipts.is_empty()
        {
            return None;
        }
        Some(PiExtensions {
            generation: self.generation.get(),
            serial: self.extensions.receipts.len() as u64,
            items: &self.extensions.items,
        })
    }
}

impl Entries {
    pub(super) fn contains(&self, id: &str) -> bool {
        self.receipts.contains_key(id)
    }

    pub(super) fn update(&mut self, id: &str, kind: Kind, v: &Value) -> Result<()> {
        let bytes = Zeroizing::new(serde_json::to_vec(v)?);
        let digest: [u8; 32] = Sha256::digest(&*bytes).into();
        if let Some(old) = self.receipts.get(id) {
            return if old == &digest {
                Ok(())
            } else {
                Err(PiError::Protocol)
            };
        }
        if self.receipts.len() >= 1024 {
            return Err(PiError::Limit);
        }
        let (field, name, text) = match kind {
            Kind::Status => (
                "statusKey",
                "status",
                v.get("statusText")
                    .map(|s| s.as_str().map(str::to_owned).ok_or(PiError::Protocol))
                    .transpose()?,
            ),
            Kind::Widget => ("widgetKey", "widget", widget(v)?),
            _ => return Err(PiError::Unsupported),
        };
        let native = v[field]
            .as_str()
            .filter(|k| k.len() <= 128 && !k.trim().is_empty() && !k.chars().any(char::is_control))
            .ok_or(PiError::Protocol)?;
        // Keep the native name private and never recycle a slot after a clear.
        let slot = if let Some(index) = self
            .keys
            .iter()
            .position(|(k, s)| *k == kind && s == native)
        {
            index
        } else {
            if self.keys.len() >= 128 {
                return Err(PiError::Limit);
            }
            self.keys.push((kind, native.to_owned()));
            self.keys.len() - 1
        };
        let key = format!("ext.pi.{name}.{slot}");
        if let Some(index) = self.items.iter().position(|i| i.key == key) {
            let removed = self.items.remove(index);
            self.bytes = self
                .bytes
                .checked_sub(removed.checked_size().ok_or(PiError::State)?)
                .ok_or(PiError::State)?;
        }
        if let Some(text) = text.filter(|text| !text.trim().is_empty()) {
            let item = Item {
                key,
                content: Content::Text { kind, text },
            };
            // Unsupported text clears only this entry. Never retain a stale
            // safe value in its place or stop an unrelated active dialog.
            if let Some(size) = item.checked_size() {
                if self.bytes + size > 64 * 1024 {
                    return Err(PiError::Limit);
                }
                self.bytes += size;
                self.items.push(item);
            }
        }
        self.receipts.insert(id.into(), digest);
        Ok(())
    }
}

fn widget(v: &Value) -> Result<Option<String>> {
    if let Some(p) = v.get("widgetPlacement")
        && !matches!(p.as_str(), Some("aboveEditor" | "belowEditor"))
    {
        return Err(PiError::Protocol);
    }
    let Some(lines) = v.get("widgetLines") else {
        return Ok(None);
    };
    let lines = lines.as_array().ok_or(PiError::Protocol)?;
    if lines.len() > 256 {
        return Err(PiError::Limit);
    }
    let mut text = String::new();
    for (i, line) in lines.iter().enumerate() {
        if i != 0 {
            text.push('\n')
        }
        text.push_str(line.as_str().ok_or(PiError::Protocol)?);
    }
    Ok(Some(text))
}
