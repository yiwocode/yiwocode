//! ACP tool notifications describe peer work. Never grant a reverse request
//! or copy titles, arguments, output, paths or remote identifiers to clients.
use super::{AcpError, Result, Value, id};
use crate::infrastructure::coding::ToolStage;
use std::collections::HashMap;

struct Call {
    ordinal: u16,
    settled: bool,
}

#[derive(Default)]
pub(super) struct Calls {
    ids: HashMap<String, Call>,
    pub event: Option<(u16, ToolStage)>,
}

impl Calls {
    pub fn observed(&self) -> bool {
        !self.ids.is_empty()
    }

    pub fn unfinished(&self) -> bool {
        self.ids.values().any(|item| !item.settled)
    }

    pub fn interrupt(&mut self) {
        for call in self.ids.values_mut() {
            call.settled = true;
        }
    }

    pub fn receive(&mut self, update: &Value, start: bool) -> Result<()> {
        let key = id(&update["toolCallId"])?;
        let name = match update["kind"].as_str() {
            Some("read") => "ACP read",
            Some("edit") => "ACP edit",
            Some("search") => "ACP search",
            Some("execute") => "ACP execute",
            _ => "ACP tool",
        };
        if start {
            let ordinal = u16::try_from(self.ids.len() + 1).map_err(|_| AcpError::Limit)?;
            if ordinal > 256 {
                return Err(AcpError::Limit);
            }
            if self.ids.contains_key(key) {
                return Err(AcpError::Protocol);
            }
            self.ids.insert(
                key.into(),
                Call {
                    ordinal,
                    settled: false,
                },
            );
        }
        let call = self.ids.get_mut(key).ok_or(AcpError::Protocol)?;
        if call.settled {
            return Err(AcpError::Protocol);
        }
        let stage = match update.get("status") {
            Some(Value::String(s)) if s == "completed" => {
                call.settled = true;
                if start {
                    ToolStage::Snapshot(name)
                } else {
                    ToolStage::Completed(None)
                }
            }
            Some(Value::String(s)) if s == "failed" => {
                call.settled = true;
                if start {
                    ToolStage::FailedSnapshot(name)
                } else {
                    ToolStage::Failed
                }
            }
            status => {
                match status {
                    None | Some(Value::Null) => (),
                    // An in-progress operation can pause for permission.
                    // Neither notification settles it or grants the request.
                    Some(Value::String(s)) if matches!(s.as_str(), "pending" | "in_progress") => (),
                    _ => return Err(AcpError::Protocol),
                }
                if !start {
                    return Ok(());
                }
                ToolStage::Started(name)
            }
        };
        self.event = Some((call.ordinal, stage));
        Ok(())
    }
}
