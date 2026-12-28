//! Bound native RPCs. Single-response operations have no model turn.
//! Inline reviews use a root turn and a separate worker start.
use super::*;
use yiwocode_protocol::native::shortcuts::codex_argument;

pub(super) struct Operation {
    method: &'static str,
    name: &'static str,
    model: Option<(String, String)>,
    key: String,
    objective: Option<String>,
    started: bool,
    exit: Option<String>,
}

enum Refusal {
    Missing,
    Arguments,
    Rejected,
}

impl Live {
    pub(super) fn operation_refused(&mut self, code: i64) -> Result<Event> {
        let op = self.operation.as_ref().ok_or(CodexError::State)?;
        let cause = match code {
            -32601 => Refusal::Missing,
            -32602 => Refusal::Arguments,
            _ => Refusal::Rejected,
        };
        let reason = match cause {
            Refusal::Missing => "Native method unavailable. Check the host installation",
            Refusal::Arguments => "Native arguments refused. Check the operation inputs",
            Refusal::Rejected => "Operation refused. Check the host feature and permissions",
        };
        let description = format!(
            "Codex /{} · {reason}, recheck /status and retry explicitly.",
            op.name
        );
        self.results
            .extend([Event::Text(description), Event::Failed]);
        self.adapter.responded = true;
        self.adapter.phase = Phase::Closed;
        Ok(Event::Started(op.key.clone()))
    }

    pub(crate) fn model_change(&self) -> Option<&(String, String)> {
        self.operation.as_ref()?.model.as_ref()
    }

    pub(super) fn operation_request(&mut self, arg: &str, key: &str) -> Result<Zeroizing<Vec<u8>>> {
        let (entry, text) = codex_argument(arg).ok_or(CodexError::State)?;
        let method = entry.method;
        let thread = &self.adapter.thread;
        let mut params = json!({});
        if method.starts_with("thread/") || method == "review/start" {
            params["threadId"] = json!(thread);
        }
        let mut model = None;
        match method {
            "thread/settings/update" => {
                let (id, level) = yiwocode_protocol::native::shortcuts::codex_model(text)
                    .ok_or(CodexError::State)?;
                params["model"] = json!(id);
                if level != "default" {
                    params["effort"] = json!(level);
                }
                model = Some((id.into(), level.into()));
            }
            "thread/name/set" => params["name"] = json!(text),
            "thread/goal/set" => {
                params["objective"] = json!(text);
                params["status"] = json!("paused");
            }
            "thread/searchOccurrences" => {
                params["searchTerm"] = json!(text);
                params["limit"] = json!(12);
            }
            "thread/memoryMode/set" => params["mode"] = json!("disabled"),
            "thread/turns/list" => {
                params["itemsView"] = json!("notLoaded");
                params["limit"] = json!(12);
            }
            "thread/realtime/list" => params["limit"] = json!(12),
            "skills/list" | "hooks/list" => params["cwds"] = json!([self.cwd]),
            "review/start" => {
                params["delivery"] = json!("inline");
                params["target"] = if text.is_empty() {
                    json!({"type":"uncommittedChanges"})
                } else {
                    json!({"type":"custom","instructions":text})
                };
            }
            _ => {}
        }
        self.operation = Some(Operation {
            method,
            name: entry.name,
            model,
            key: key.into(),
            objective: (method == "thread/goal/set").then(|| text.into()),
            started: false,
            exit: None,
        });
        Ok(line(json!({"id":4,"method":method,"params":params}))?)
    }

    pub(super) fn operation_result(&mut self, r: &Value) -> Result<Event> {
        let op = self.operation.as_ref().ok_or(CodexError::State)?;
        self.adapter.responded = true;
        if op.method == "review/start" {
            if r["reviewThreadId"] != self.adapter.thread || r["turn"]["status"] != "inProgress" {
                return Err(CodexError::Protocol.into());
            }
            self.adapter.turn = r["turn"]["id"]
                .as_str()
                .filter(|s| identifier(s) && s.len() <= 128)
                .ok_or(CodexError::Protocol)?
                .into();
            self.adapter.phase = Phase::Active;
            return Ok(Event::Started(self.adapter.turn.clone()));
        }
        let text = op
            .display(r, &self.adapter.thread)
            .ok_or(CodexError::Protocol)?;
        self.results
            .extend([Event::Text(text), Event::Completed(None)]);
        self.adapter.phase = Phase::Closed;
        Ok(Event::Started(op.key.clone()))
    }

    pub(super) fn review_event(&mut self, method: &str, p: &Value) -> Result<Option<Event>> {
        let op = self.operation.as_mut().ok_or(CodexError::State)?;
        let root = &self.adapter.turn;
        let turn = &p["turn"];
        if op.method != "review/start" || self.adapter.phase != Phase::Active {
            return Err(CodexError::Protocol.into());
        }
        match method {
            "turn/started"
                if !op.started
                    && turn["status"] == "inProgress"
                    && (turn["rootTurnId"] == root.as_str() || turn["id"] == root.as_str()) =>
            {
                op.started = true
            }
            "turn/completed" if turn["id"] == root.as_str() && !self.tools.pending() => {
                self.adapter.phase = Phase::Closed;
                match turn["status"].as_str() {
                    Some("interrupted") => return Ok(Some(Event::Interrupted)),
                    Some("failed") => return Ok(Some(Event::Failed)),
                    Some("completed") if op.started && turn["error"].is_null() => {
                        let text = op.exit.take().ok_or(CodexError::Protocol)?;
                        if !turn["items"].as_array().is_some_and(|items| {
                            items
                                .iter()
                                .any(|i| i["type"] == "agentMessage" && i["text"] == text)
                        }) {
                            return Err(CodexError::Protocol.into());
                        }
                        let totals = crate::infrastructure::coding::NativeTotals::codex(
                            self.adapter.thread_usage(),
                        );
                        self.results.push_back(Event::Completed(totals));
                        return Ok(Some(Event::Text(tools::visible(&text))));
                    }
                    _ => return Err(CodexError::Protocol.into()),
                }
            }
            "item/started" | "item/completed" | "item/agentMessage/delta"
                if p["turnId"] == root.as_str() =>
            {
                if method == "item/completed" && p["item"]["type"] == "exitedReviewMode" {
                    let review = p["item"]["review"]
                        .as_str()
                        .filter(|s| !s.is_empty() && s.len() <= self.adapter.remaining)
                        .ok_or(CodexError::Protocol)?;
                    if op.exit.replace(review.into()).is_some() {
                        return Err(CodexError::Protocol.into());
                    }
                }
            }
            _ => return Err(CodexError::Protocol.into()),
        }
        Ok(None)
    }
}

fn label(v: &Value) -> Option<&str> {
    v.as_str()
        .filter(|s| !s.is_empty() && s.len() <= 96 && safe_label(s))
}

// Never serialize host URLs, command lines, arbitrary config, resource
// contents, realtime data, credentials or unrelated conversation text.
impl Operation {
    fn display(&self, r: &Value, thread: &str) -> Option<String> {
        let object = r.as_object()?;
        let data = || r["data"].as_array();
        let list = |key: &str| -> Option<String> {
            let rows = data()?;
            let names = rows
                .iter()
                .take(12)
                .filter_map(|v| label(&v[key]))
                .collect::<Vec<_>>()
                .join(", ");
            Some(format!("{} shown · {names}", rows.len().min(12)))
        };
        let more = if r["nextCursor"].is_string() { "+" } else { "" };
        Some(match self.method {
            "thread/settings/update" if object.is_empty() => {
                let (id, level) = self.model.as_ref()?;
                format!("Codex · Subsequent turns · {id} · {level}")
            }
            "thread/name/set" if object.is_empty() => "Codex · Thread renamed".into(),
            "thread/memoryMode/set" if object.is_empty() => {
                "Codex · Memory disabled for this thread".into()
            }
            "thread/goal/get" if r.get("goal")?.is_null() => "Codex · No goal".into(),
            "thread/goal/get" | "thread/goal/set" => {
                let goal = &r["goal"];
                let objective = goal["objective"].as_str()?;
                if goal["threadId"] != thread
                    || self
                        .objective
                        .as_ref()
                        .is_some_and(|s| s != objective || goal["status"] != "paused")
                {
                    return None;
                }
                format!(
                    "Codex · Goal ({}) · {}",
                    label(&goal["status"])?,
                    tools::visible(&objective.chars().take(512).collect::<String>())
                )
            }
            "thread/goal/clear" => if r["cleared"].as_bool()? {
                "Codex · Goal cleared"
            } else {
                "Codex · No goal"
            }
            .into(),
            "thread/memory/read" => if r.get("summary")?.is_null() {
                "Codex · No thread memory"
            } else {
                "Codex · Thread memory present"
            }
            .into(),
            "thread/searchOccurrences" => {
                let hits = data()?
                    .iter()
                    .take(12)
                    .map(|hit| {
                        Some(tools::visible(
                            &hit["snippet"]
                                .as_str()?
                                .chars()
                                .take(160)
                                .collect::<String>(),
                        ))
                    })
                    .collect::<Option<Vec<_>>>()?;
                format!("Codex · {}{more} matches\n{}", hits.len(), hits.join("\n"))
            }
            "thread/turns/list" => format!("Codex · Recent turns · {}", list("status")?),
            "thread/attachment/list" => {
                format!("Codex · {}{more} native attachments", data()?.len())
            }
            "thread/backgroundTerminals/list" => {
                format!("Codex · {}{more} background terminals", data()?.len())
            }
            "thread/realtime/list" => format!(
                "Codex · Realtime history · {} · {}{more} events",
                label(&r["coverage"])?,
                data()?.len()
            ),
            "skills/list" | "hooks/list" => {
                let key = if self.method == "skills/list" {
                    "skills"
                } else {
                    "hooks"
                };
                let [project] = data()?.as_slice() else {
                    return None;
                };
                let items = project[key].as_array()?;
                let names = items
                    .iter()
                    .take(16)
                    .map(|v| {
                        if key == "skills" {
                            return Some(label(&v["name"])?.to_owned());
                        }
                        let event = label(&v["eventName"])?;
                        let trust = label(&v["trustStatus"])?;
                        let status = if v["enabled"].as_bool()? {
                            "enabled"
                        } else {
                            "disabled"
                        };
                        Some(format!("{event} ({status}, {trust})"))
                    })
                    .collect::<Option<Vec<_>>>()?
                    .join(", ");
                format!(
                    "Codex · {} {key} · {names} · {} errors",
                    items.len(),
                    project["errors"].as_array()?.len()
                )
            }
            "modelProvider/list" => format!("Codex · Providers · {}", list("id")?),
            "permissionProfile/list" => format!(
                "Codex · Workspace write, no network · Profiles · {}",
                list("id")?
            ),
            "modelProvider/capabilities/read" => format!(
                "Codex · Provider image generation {} · web search {} (disabled in this session)",
                r["imageGeneration"].as_bool()?,
                r["webSearch"].as_bool()?
            ),
            "collaborationMode/list" => format!("Codex · Modes · {}", list("name")?),
            "remoteControl/status/read" => format!(
                "Codex · Remote control {} · Manage on host",
                label(&r["status"])?
            ),
            "plugin/installed" => format!(
                "Codex · {} plugin marketplaces · {} errors",
                r["marketplaces"].as_array()?.len(),
                r["marketplaceLoadErrors"].as_array()?.len()
            ),
            "mcpServerStatus/list" => format!("Codex · MCP servers · {}", list("name")?),
            "experimentalFeature/list" => {
                let available = data()?
                    .iter()
                    .filter(|v| v["stage"] != "removed" && v["enabled"] == true)
                    .filter_map(|v| label(&v["name"]))
                    .take(24)
                    .collect::<Vec<_>>()
                    .join(", ");
                format!("Codex · Enabled features (sample) · {available}")
            }
            _ => return None,
        })
    }
}
