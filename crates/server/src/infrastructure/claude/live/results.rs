//! Keep permission responses separate from execution evidence. Only an
//! independently verified native file change can populate the diff pane.
use super::*;

impl Live {
    fn ordinal(&mut self) -> Result<u16> {
        self.ordinal = self
            .ordinal
            .checked_add(1)
            .filter(|n| *n <= 64)
            .ok_or(ClaudeError::Limit)?;
        Ok(self.ordinal)
    }

    pub(super) fn tool_event(&mut self, event: ClaudeEvent, frame: &mut Value) -> Result<Event> {
        let success = matches!(event, ClaudeEvent::Written(_));
        let denied = matches!(event, ClaudeEvent::Denied(_));
        match event {
            ClaudeEvent::Stream(StreamEvent::ToolFailed) => {
                let ordinal = self.ordinal()?;
                self.pending.push_back(Event::Tool {
                    ordinal,
                    stage: ToolStage::Failed,
                    text: "Read the current file before changing it.".into(),
                });
                Ok(Event::Tool {
                    ordinal,
                    stage: ToolStage::Started("File change"),
                    text: "Claude Code refused an unread file.\n".into(),
                })
            }
            ClaudeEvent::Permission(id) => {
                let ordinal = self.ordinal()?;
                let name = self.rpc.tool.as_ref().ok_or(Error::Identity)?.name.clone();
                if name == "Bash" && !self.shell {
                    return Err(Error::Identity);
                }
                let stage = match name.as_str() {
                    "Read" => "Read",
                    "Edit" | "Write" => "File change",
                    "Bash" => "Command",
                    "AskUserQuestion" => "Question",
                    _ => return Err(Error::Identity),
                };
                let text = format!("{name} requested\n");
                self.inspection = Some(review::inspect(
                    id,
                    ordinal.into(),
                    self.reader.clone().ok_or(Error::Identity)?,
                    &self.workspace,
                    name,
                    frame["request"]["input"].take(),
                ));
                Ok(Event::Tool {
                    ordinal,
                    stage: ToolStage::Started(stage),
                    text,
                })
            }
            ClaudeEvent::Written(id) | ClaudeEvent::Denied(id) | ClaudeEvent::Failed(id) => {
                let ticket = self
                    .ticket
                    .take()
                    .filter(|t| t.id == id)
                    .ok_or(Error::Identity)?;
                let key = ticket.key;
                let result = &frame["tool_use_result"];
                let (stage, text) = if success {
                    if let Some(file) = ticket.file {
                        let reader = self.reader.clone().ok_or(Error::Identity)?;
                        let text = format!("{} completed · {}", ticket.name, file.path);
                        let mut report = std::mem::take(&mut self.changes);
                        self.proof = Some(tokio::task::spawn_blocking(move || {
                            let file =
                                std::sync::Arc::try_unwrap(file).map_err(|_| Error::Identity)?;
                            file.verify(&reader)?;
                            let patch = report.record(file.into());
                            Ok((report, patch))
                        }));
                        (ToolStage::Completed(None), text)
                    } else if ticket.name == "Bash" {
                        let output = format!(
                            "{}\n{}",
                            result["stdout"].as_str().ok_or(Error::Identity)?,
                            result["stderr"].as_str().ok_or(Error::Identity)?
                        );
                        (
                            ToolStage::Completed(None),
                            format!("Command completed\n{}", visible(&output, &self.workspace)),
                        )
                    } else {
                        (ToolStage::Completed(None), "Answer received".into())
                    }
                } else if denied {
                    (ToolStage::Failed, format!("{} denied", ticket.name))
                } else {
                    let detail = if ticket.name == "Bash" {
                        result
                            .as_str()
                            .map(|v| visible(v, &self.workspace))
                            .unwrap_or_default()
                    } else {
                        String::new()
                    };
                    (
                        ToolStage::Failed,
                        format!("{} failed\n{detail}", ticket.name),
                    )
                };
                self.pending.push_back(Event::Tool {
                    ordinal: self.ordinal,
                    stage,
                    text,
                });
                if self.proof.is_some() {
                    self.pending.push_front(Event::Resolved(key));
                    // The next poll must verify the actual file before confirming a decision.
                    return Ok(Event::Tool {
                        ordinal: self.ordinal,
                        stage: ToolStage::Output,
                        text: "Verifying file\n".into(),
                    });
                }
                Ok(Event::Resolved(key))
            }
            _ => Err(ClaudeError::Protocol.into()),
        }
    }
}

fn visible(output: &str, root: &Path) -> String {
    let redacted = output.replace(root.to_string_lossy().as_ref(), ".");
    let mut text = String::new();
    for ch in redacted.trim_end().chars() {
        if text.len() >= 8000 {
            text.push_str("\n[output truncated]");
            break;
        }
        if ch == '\n' || crate::domain::native::safe_label(ch.encode_utf8(&mut [0; 4])) {
            text.push(ch);
        } else {
            text.extend(ch.escape_debug());
        }
    }
    text
}
