//! Keep permission responses separate from execution evidence. Only an
//! independently verified native file change can populate the diff pane.
use super::*;

fn mcp_source(actual: &Value, host: &str, app: bool) -> bool {
    let mut expected = json!({"name":host,"source":"dynamic"});
    if app {
        expected["opens_mcp_app"] = json!(true);
    }
    actual == &expected
}

#[test]
fn claude_mcp_app_flag_requires_a_registered_and_discovered_resource() {
    let plain = json!({"name":"atlas","source":"dynamic"});
    let app = json!({"name":"atlas","source":"dynamic","opens_mcp_app":true});
    assert!(mcp_source(&plain, "atlas", false));
    assert!(mcp_source(&app, "atlas", true));
    assert!(!mcp_source(&app, "other", true));
    assert!(!mcp_source(&app, "atlas", false));
    assert!(!mcp_source(&plain, "atlas", true));
}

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
            ClaudeEvent::InvalidMonitorInput => {
                if !matches!(self.choice, Some(Choice::MonitorShell(true)))
                    || !self.shell
                    || self.job.is_some()
                {
                    return Err(Error::Identity);
                }
                // No approval request occurred. A corrected first proposal can still be reviewed.
                self.observation_ordinal = self
                    .observation_ordinal
                    .checked_add(1)
                    .ok_or(Error::Identity)?;
                Ok(Event::Tool {
                    ordinal:self.observation_ordinal,
                    stage:ToolStage::Snapshot("Claude Code"),
                    text:"Claude Code refused invalid Monitor input before approval. A corrected command still needs approval.".into(),
                })
            }
            ClaudeEvent::InvalidNotebookInput => {
                if !process::tools(self.purpose, self.shell, self.choice.as_ref())
                    .contains(&"NotebookEdit")
                {
                    return Err(Error::Identity);
                }
                let ordinal = self.ordinal()?;
                self.pending.push_back(Event::Tool {
                    ordinal,
                    stage: ToolStage::Failed,
                    text: "Invalid notebook arguments. A corrected edit still requires approval."
                        .into(),
                });
                Ok(Event::Tool {
                    ordinal,
                    stage: ToolStage::Started("File change"),
                    text: "NotebookEdit refused by Claude Code before approval.\n".into(),
                })
            }
            ClaudeEvent::MissingReminder => {
                if !self.timer() {
                    return Err(Error::Identity);
                }
                let ordinal = self.ordinal()?;
                self.pending.push_back(Event::Tool {
                    ordinal,
                    stage: ToolStage::Failed,
                    text: "Claude Code could not find this reminder. Nothing deleted.".into(),
                });
                Ok(Event::Tool {
                    ordinal,
                    stage: ToolStage::Started("Timer"),
                    text: "CronDelete refused by Claude Code before approval.\n".into(),
                })
            }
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
                if !process::tools(self.purpose, self.shell, self.choice.as_ref())
                    .contains(&name.as_str())
                {
                    return Err(Error::Identity);
                }
                let background = self.choice.as_ref().is_some_and(Choice::workflow)
                    || matches!(
                        self.choice,
                        Some(
                            Choice::BackgroundShell(true)
                                | Choice::MonitorShell(true)
                                | Choice::Delegate(_)
                        )
                    );
                if (background || matches!(name.as_str(), "WebFetch" | "WebSearch"))
                    && (ordinal != 1 || !self.rpc.waiting.is_empty())
                {
                    return Err(Error::Identity);
                }
                let stage = match name.as_str() {
                    "Read" => "Read",
                    "ReportFindings" => "Review",
                    "ScheduleWakeup" => "Wake-up",
                    "CronCreate" | "CronDelete" | "CronList" => "Timer",
                    n if super::planning::supported(n) => "Plan mode",
                    n if super::tasks::supported(n) => "Task",
                    "Edit" | "Write" | "NotebookEdit" => "File change",
                    "Agent" if background => "Subagent",
                    "WebSearch" if matches!(&self.choice, Some(Choice::ToolSet(names)) if names.as_slice()==["WebSearch"]) => {
                        "WebSearch"
                    }
                    "WebSearch" => return Err(Error::Identity),
                    n if super::search::supported(n) => "Search",
                    "WebFetch" => "WebFetch",
                    "Workflow" if background => "Local workflow",
                    "Monitor" if background => "Monitor command",
                    "Bash" if background => "Background command",
                    "Bash" => "Command",
                    _ if name.starts_with("mcp__") => {
                        let (host, _) = yiwocode_protocol::native::listing::McpTool::parts(&name)
                            .ok_or(Error::Identity)?;
                        let selected = self
                            .choice
                            .as_ref()
                            .and_then(Choice::mcp)
                            .filter(|item| item.name == name)
                            .ok_or(Error::Identity)?;
                        if !mcp_source(
                            &frame["request"]["mcp_server"],
                            host,
                            selected.resource.is_some(),
                        ) {
                            return Err(Error::Identity);
                        }
                        "MCP"
                    }
                    "AskUserQuestion" => "Question",
                    _ => return Err(Error::Identity),
                };
                if (name == "ScheduleWakeup" && ordinal > 1)
                    || self.timer_requests.blocked(&self.wake, &self.cron, &name)
                {
                    self.blocked_wake = Some(wake::Refusal::new(&mut self.rpc, id)?);
                    return Ok(Event::Tool {
                        ordinal,
                        stage: ToolStage::Started(stage),
                        text: format!("{name} request blocked\n"),
                    });
                }
                let text = format!("{name} requested\n");
                self.inspection = Some(review::inspect(
                    id,
                    ordinal.into(),
                    self.reader.clone().ok_or(Error::Identity)?,
                    &self.workspace,
                    name,
                    frame["request"]["input"].take(),
                    (self.choice.as_ref(), self.planning.active(), &self.cron),
                ));
                Ok(Event::Tool {
                    ordinal,
                    stage: ToolStage::Started(stage),
                    text,
                })
            }
            ClaudeEvent::Written(id) | ClaudeEvent::Denied(id) | ClaudeEvent::Failed(id) => {
                if let Some(blocked) = self.blocked_wake.take() {
                    if !denied || blocked.writing() || blocked.id != id {
                        return Err(Error::Identity);
                    }
                    return Ok(Event::Tool {
                        ordinal: self.ordinal,
                        stage: ToolStage::Failed,
                        text: if self.timer() {
                            "Timer action blocked · Already requested or due".into()
                        } else {
                            "Additional wake-up blocked · One request per turn".into()
                        },
                    });
                }
                let ticket = self
                    .ticket
                    .take()
                    .filter(|t| t.id == id)
                    .ok_or(Error::Identity)?;
                let key = ticket.key;
                let result = &frame["tool_use_result"];
                if let Some(job) = &mut self.job {
                    if !success {
                        return Err(Error::Identity);
                    }
                    job.launched(result)?;
                    self.pending.push_back(Event::Tool {
                        ordinal: self.ordinal,
                        stage: ToolStage::Output,
                        text: if ticket.name == "Monitor" {
                            "Monitor started. Stop interrupts this turn.\n".into()
                        } else {
                            "Running in the background. Stop interrupts this turn.\n".into()
                        },
                    });
                    return Ok(Event::Resolved(key));
                }
                let transition = self.planning.finish(&ticket.name, success)?;
                let (stage, text) = if success {
                    if let Some(file) = ticket.file {
                        let reader = self.reader.clone().ok_or(Error::Identity)?;
                        let text = format!("{} completed · {}", ticket.name, file.path);
                        let notebook =
                            if ticket.name == "NotebookEdit" {
                                Some(file.notebook(
                                    ticket.input.as_ref().ok_or(Error::Identity)?,
                                    result,
                                )?)
                            } else {
                                None
                            };
                        let full_read =
                            ticket.name == "Read" && file.matches_read(&self.workspace, result);
                        let mut report = std::mem::take(&mut self.changes);
                        self.proof = Some(tokio::task::spawn_blocking(move || {
                            let mut file =
                                std::sync::Arc::try_unwrap(file).map_err(|_| Error::Identity)?;
                            file.finish(notebook);
                            file.verify(&reader)?;
                            let read = if full_read {
                                file.verified_read(&reader)
                            } else {
                                None
                            };
                            let patch = report.record(file.into());
                            Ok((report, patch, read))
                        }));
                        (ToolStage::Completed(None), text)
                    } else if let Some(mode) = transition {
                        (ToolStage::Completed(None), mode.into())
                    } else if self.timer() {
                        let text = self.cron.finish(
                            &ticket.name,
                            ticket.input.as_ref().ok_or(Error::Identity)?,
                            result,
                            &mut self.wake,
                        )?;
                        (ToolStage::Completed(None), text)
                    } else if ticket.name == "ScheduleWakeup" {
                        self.wake
                            .schedule(ticket.input.as_ref().ok_or(Error::Identity)?, result)?;
                        (
                            ToolStage::Completed(None),
                            "Wake-up scheduled · Waiting in this turn · Interrupt to cancel".into(),
                        )
                    } else if ticket.name == "ReportFindings" {
                        let text = findings::summary(
                            ticket.input.as_ref().ok_or(Error::Identity)?,
                            result,
                        )
                        .ok_or(Error::Identity)?;
                        (ToolStage::Completed(None), visible(&text, &self.workspace))
                    } else if super::tasks::supported(&ticket.name) {
                        let text = super::tasks::summary(
                            &ticket.name,
                            ticket.input.as_ref().ok_or(Error::Identity)?,
                            result,
                        )
                        .ok_or(Error::Identity)?;
                        (ToolStage::Completed(None), visible(&text, &self.workspace))
                    } else if super::search::supported(&ticket.name) {
                        let text =
                            super::search::summary(&ticket.name, result).ok_or(Error::Identity)?;
                        (ToolStage::Completed(None), visible(&text, &self.workspace))
                    } else if ticket.name.starts_with("mcp__") {
                        let text = result
                            .as_array()
                            .ok_or(Error::Identity)?
                            .iter()
                            .filter_map(|v| v["text"].as_str())
                            .collect::<Vec<_>>()
                            .join("\n");
                        (
                            ToolStage::Completed(None),
                            format!(
                                "{} completed\n{}",
                                ticket.name,
                                visible(&text, &self.workspace)
                            ),
                        )
                    } else if ticket.name == "WebFetch" {
                        let text = result["result"].as_str().ok_or(Error::Identity)?;
                        let bytes = result["bytes"].as_u64().ok_or(Error::Identity)?;
                        (
                            ToolStage::Completed(None),
                            format!(
                                "WebFetch · HTTP 200 · {bytes} bytes\n{}",
                                visible(text, &self.workspace)
                            ),
                        )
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
                } else if !denied && ticket.name == "WebSearch" {
                    (ToolStage::Failed,"WebSearch failed. Check search support on the host model endpoint before making a new request.".into())
                } else if !denied && ticket.name == "WebFetch" {
                    (ToolStage::Failed,"WebFetch failed. Check site availability and native policy before requesting another fetch.".into())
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

pub(super) fn visible(output: &str, root: &Path) -> String {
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
