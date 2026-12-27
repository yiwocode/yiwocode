//! One process-bound, single-use native permission request.
use super::*;
use sha2::{Digest, Sha256};

// Keep only a fingerprint for comparing parsed tool arguments across frames.
fn fingerprint(input: &Value) -> [u8; 32] {
    let serialized = Zeroizing::new(input.to_string());
    Sha256::digest(serialized.as_bytes()).into()
}

const WAKE_LIMIT: &str = "Only one approved wake-up per turn";
const DENIAL: &str = "Denied by user";

/// Opaque handle. Even matching wire IDs cannot cross process instances.
pub struct ClaudePermission(Arc<String>);
impl PartialEq for ClaudePermission {
    fn eq(&self, other: &Self) -> bool {
        Arc::ptr_eq(&self.0, &other.0)
    }
}
impl Eq for ClaudePermission {}

#[derive(PartialEq, Eq)]
enum Decision {
    Pending,
    AllowSent,
    BlockedWake,
    Written,
    Denied,
    Refused,
}

pub(super) struct Tool {
    pub(super) id: String,
    pub(super) name: String,
    input: Option<[u8; 32]>,
    expected: Option<[u8; 32]>,
    ticket: Option<Arc<String>>,
    decision: Decision,
}

impl Tool {
    // Claude can reject a delete before asking permission when the job
    // has already fired. Match both error fields and the confirmed input.
    fn missing_reminder(&self, frame: &Value, block: &Value) -> bool {
        let Some(id) = frame["tool_use_result"]
            .as_str()
            .and_then(|s| s.strip_prefix("Error: No scheduled job with id '"))
            .and_then(|s| s.strip_suffix('\''))
        else {
            return false;
        };
        id.len() == 8
            && id.bytes().all(|b| b.is_ascii_hexdigit())
            && self.input == Some(fingerprint(&json!({"id":id})))
            && frame["tool_result_meta"].is_null()
            && block["is_error"] == true
            && block["content"]
                == format!("<tool_use_error>No scheduled job with id '{id}'</tool_use_error>")
    }

    fn timer_limit(&self) -> Result<&'static str> {
        match self.name.as_str() {
            "ScheduleWakeup" => Ok(WAKE_LIMIT),
            "CronCreate" | "CronDelete" | "CronList" => {
                Ok("Timer action blocked (already requested or due). Do not ask again.")
            }
            _ => Err(ClaudeError::State),
        }
    }

    pub(super) fn direct(id: &Value, name: &str, input: &Value) -> Result<Self> {
        if yiwocode_protocol::native::listing::McpTool::parts(name).is_none() || !input.is_object()
        {
            return Err(ClaudeError::Unsupported);
        }
        Ok(Self {
            name: name.into(),
            id: identifier(id)?.into(),
            input: Some(fingerprint(input)),
            expected: None,
            ticket: None,
            decision: Decision::Pending,
        })
    }
    pub(super) fn new(block: &Value) -> Result<Self> {
        let name = identifier(&block["name"])?;
        if (yiwocode_protocol::native::listing::McpTool::parts(name).is_none()
            && !matches!(
                name,
                "Read"
                    | "EnterPlanMode"
                    | "ExitPlanMode"
                    | "Glob"
                    | "Grep"
                    | "TaskCreate"
                    | "TaskList"
                    | "TaskGet"
                    | "TaskUpdate"
                    | "ListAgents"
                    | "ReportFindings"
                    | "ScheduleWakeup"
                    | "CronCreate"
                    | "CronDelete"
                    | "CronList"
                    | "ToolSearch"
                    | "Write"
                    | "NotebookEdit"
                    | "Edit"
                    | "WebFetch"
                    | "WebSearch"
                    | "Workflow"
                    | "Monitor"
                    | "Bash"
                    | "Agent"
                    | "AskUserQuestion"
                    | "StructuredOutput"
            ))
            || !block["input"].as_object().is_some_and(|v| v.is_empty())
        {
            return Err(ClaudeError::Unsupported);
        }
        Ok(Self {
            name: name.into(),
            id: identifier(&block["id"])?.into(),
            input: None,
            expected: None,
            ticket: None,
            decision: Decision::Pending,
        })
    }
    pub(super) fn confirm(&mut self, block: &Value, input: &str) -> Result<()> {
        let mut parsed = yiwocode_protocol::checked_json(input.as_bytes())?;
        // 2.1.353 fills this default between a streamed Edit and the
        // confirmed block. Never normalize an explicit value or broaden it.
        if self.name == "Edit"
            && parsed.is_object()
            && parsed.get("replace_all").is_none()
            && block["input"]["replace_all"] == false
        {
            parsed["replace_all"] = json!(false);
        }
        if !parsed.is_object()
            || block["name"] != self.name
            || block["id"] != self.id
            || block["input"] != parsed
        {
            return Err(ClaudeError::Protocol);
        }
        self.input = Some(self.input_digest(&parsed));
        Ok(())
    }
    fn input_digest(&self, input: &Value) -> [u8; 32] {
        // 2.1.353 fills this documented default at the permission boundary.
        if self.name == "ToolSearch" && input.is_object() && input.get("max_results").is_none() {
            let mut normalized = input.clone();
            normalized["max_results"] = json!(5);
            return fingerprint(&normalized);
        }
        // Monitor also supplies its default only at the permission request.
        // The concrete five-minute timeout must still be shown and approved.
        if self.name == "Monitor" && input.is_object() && input.get("timeout_ms").is_none() {
            let mut normalized = input.clone();
            normalized["timeout_ms"] = json!(300000);
            return fingerprint(&normalized);
        }
        fingerprint(input)
    }
    fn verifies(&self, result: &Value) -> bool {
        let expected = match self.name.as_str() {
            "ToolSearch"
                if result["matches"].is_array() && result["total_deferred_tools"].is_u64() =>
            {
                result["query"].clone()
            }
            "EnterPlanMode" => {
                return result["message"]
                    .as_str()
                    .is_some_and(|s| s.starts_with("Entered plan mode"));
            }
            "ExitPlanMode" => {
                return result.get("plan") == Some(&Value::Null)
                    && result["isAgent"] == false
                    && result["allowedPrompts"].is_null()
                    && result["awaitingLeaderApproval"].is_null();
            }
            "Glob" | "Grep" => {
                return result["filenames"].is_array() && result["numFiles"].is_u64();
            }
            "TaskCreate" | "TaskGet" => return result.get("task").is_some(),
            "TaskUpdate" => return result["success"].is_boolean() && result["taskId"].is_string(),
            "CronCreate" | "CronDelete" => return result["id"].is_string(),
            "CronList" => return result["jobs"].is_array(),
            "ScheduleWakeup" => {
                return result["scheduledFor"].is_u64() && result["wasClamped"] == false;
            }
            "ReportFindings" => return result["findings"].is_array() && result["count"].is_u64(),
            "TaskList" => return result["tasks"].is_array(),
            "ListAgents" => return result["sections"].is_array() && result["listing"].is_string(),
            "Read" if result["type"] == "notebook" && result["file"]["cells"].is_array() => {
                result["file"]["filePath"].clone()
            }
            "NotebookEdit"
                if result["error"] == ""
                    && result["updated_file"].is_string()
                    && result["original_file"].is_string() =>
            {
                json!([result["notebook_path"], result["new_source"]])
            }
            "Read" if result["type"] == "text" && result["file"]["content"].is_string() => {
                result["file"]["filePath"].clone()
            }
            "Edit" if result["userModified"] == false && result["structuredPatch"].is_array() => {
                json!([
                    result["filePath"],
                    result["oldString"],
                    result["newString"],
                    result["replaceAll"]
                ])
            }
            "Write"
                if matches!(result["type"].as_str(), Some("create" | "update"))
                    && result["userModified"] == false =>
            {
                json!([result["filePath"], result["content"]])
            }
            "AskUserQuestion" => json!([result["questions"], result["answers"]]),
            "Agent"
                if result["isAsync"] == true
                    && result["status"] == "async_launched"
                    && identifier(&result["agentId"]).is_ok() =>
            {
                json!([result["description"], result["prompt"]])
            }
            "WebSearch" if result["query"].is_string() => result["query"].clone(),
            "WebFetch"
                if result.as_object().is_some_and(|o| o.len() == 6)
                    && result["code"] == 200
                    && result["codeText"].is_string()
                    && result["durationMs"].is_u64()
                    && result["bytes"].is_u64()
                    && result["result"]
                        .as_str()
                        .is_some_and(|s| !s.trim().is_empty()) =>
            {
                result["url"].clone()
            }
            "Workflow"
                if result["status"] == "async_launched"
                    && result["taskType"] == "local_workflow"
                    && identifier(&result["taskId"]).is_ok()
                    && identifier(&result["runId"]).is_ok()
                    && identifier(&result["workflowName"]).is_ok() =>
            {
                result["summary"].clone()
            }
            "Monitor"
                if identifier(&result["taskId"]).is_ok()
                    && result["persistent"] == false
                    && result.as_object().is_some_and(|obj| obj.len() == 3) =>
            {
                result["timeoutMs"].clone()
            }
            "Bash" if self.expected == Some(fingerprint(&Value::Bool(true))) => {
                return result["stdout"] == ""
                    && result["stderr"] == ""
                    && result["interrupted"] == false
                    && result["isImage"] == false
                    && identifier(&result["backgroundTaskId"]).is_ok()
                    && result["backgroundOutputPath"].is_string();
            }
            "Bash" => {
                return result["stdout"].is_string()
                    && result["stderr"].is_string()
                    && result["interrupted"] == false
                    && result["isImage"] == false
                    && result.get("backgroundTaskId").is_none()
                    && result.as_object().is_some_and(|obj| {
                        obj.keys().all(|k| {
                            matches!(
                                k.as_str(),
                                "stdout"
                                    | "stderr"
                                    | "interrupted"
                                    | "isImage"
                                    | "noOutputExpected"
                            )
                        })
                    });
            }
            name if name.starts_with("mcp__") => {
                return result.as_array().is_some_and(|parts| {
                    !parts.is_empty()
                        && parts
                            .iter()
                            .all(|part| part["type"] == "text" && part["text"].is_string())
                });
            }
            _ => return false,
        };
        self.expected == Some(fingerprint(&expected))
    }
    pub(super) fn confirms_output(&self, value: &Value) -> bool {
        self.name == "StructuredOutput"
            && self.decision == Decision::Written
            && self.input == Some(fingerprint(value))
    }
    // 2.1.353 uses the legacy Task label in the final denial list only.
    pub(super) fn denial_matches(&self, v: &Value) -> bool {
        self.matches(v, &v["tool_input"])
            || self.name == "Agent"
                && v["tool_name"] == "Task"
                && v["tool_use_id"] == self.id
                && self.input == Some(fingerprint(&v["tool_input"]))
    }
    pub(super) fn matches(&self, v: &Value, input: &Value) -> bool {
        v["tool_use_id"] == self.id
            && v["tool_name"] == self.name
            && self.input == Some(self.input_digest(input))
    }
    pub(super) fn unconfirmed(&self) -> bool {
        self.decision == Decision::AllowSent
    }
    pub(super) fn denied(&self) -> bool {
        self.decision == Decision::Denied
    }
}

impl Claude {
    // Project one decision at a time even for a message with parallel tools.
    // Select by invocation ID rather than relying on native request order.
    fn select(&mut self, id: &Value) -> Result<()> {
        if self.phase != Phase::Permission {
            return Err(ClaudeError::State);
        }
        if self.tool.as_ref().is_some_and(|t| id == &t.id) {
            return Ok(());
        }
        let index = self
            .waiting
            .iter()
            .position(|t| id == &t.id)
            .ok_or(ClaudeError::Protocol)?;
        let selected = self.waiting.remove(index);
        if let Some(previous) = self.tool.replace(selected) {
            self.waiting.push(previous);
        }
        Ok(())
    }
    fn advance(&mut self) {
        self.phase = if self.waiting.is_empty() {
            Phase::Ready
        } else {
            if let Some(tool) = self.tool.take() {
                self.settled.push(tool);
            }
            Phase::Permission
        };
    }

    pub(super) fn request(&mut self, v: &Value) -> Result<Option<ClaudeEvent>> {
        let req = &v["request"];
        self.select(&req["tool_use_id"])?;
        let tool = self.tool.as_mut().ok_or(ClaudeError::Protocol)?;
        if self.phase != Phase::Permission
            || tool.name == "StructuredOutput"
            || req["subtype"] != "can_use_tool"
            || !tool.matches(req, &req["input"])
        {
            return Err(ClaudeError::Unsupported);
        }
        let id = Arc::new(identifier(&v["request_id"])?.to_owned());
        if !self.requests.insert(id.as_str().to_owned()) {
            return Err(ClaudeError::Protocol);
        }
        tool.ticket = Some(id.clone());
        self.phase = Phase::Pending;
        Ok(Some(ClaudeEvent::Permission(ClaudePermission(id))))
    }

    /// Encode a denial once after fresh host authorization. Write it only to
    /// the originating peer. Disconnect on timeout, cancellation or loss.
    pub fn deny(&mut self, ticket: &ClaudePermission) -> Result<Zeroizing<Vec<u8>>> {
        self.decide(ticket, None, false)
    }

    pub(super) fn block_extra_wake(
        &mut self,
        ticket: &ClaudePermission,
    ) -> Result<Zeroizing<Vec<u8>>> {
        self.decide(ticket, None, true)
    }

    pub(super) fn allow(
        &mut self,
        ticket: &ClaudePermission,
        input: &Value,
    ) -> Result<Zeroizing<Vec<u8>>> {
        self.decide(ticket, Some(input), false)
    }

    fn decide(
        &mut self,
        ticket: &ClaudePermission,
        input: Option<&Value>,
        extra_wake: bool,
    ) -> Result<Zeroizing<Vec<u8>>> {
        let tool = self.tool.as_mut().ok_or(ClaudeError::State)?;
        if self.phase != Phase::Pending
            || !tool
                .ticket
                .as_ref()
                .is_some_and(|v| Arc::ptr_eq(v, &ticket.0))
        {
            return Err(ClaudeError::State);
        }
        let response = if let Some(input) = input {
            let mut original;
            let source = if tool.name == "AskUserQuestion" {
                original = input.clone();
                let Some(answers) = original.as_object_mut().and_then(|a| a.remove("answers"))
                else {
                    return Err(ClaudeError::State);
                };
                let Some(qs) = original["questions"].as_array() else {
                    return Err(ClaudeError::State);
                };
                if !answers.as_object().is_some_and(|a| {
                    a.len() == qs.len()
                        && qs.iter().all(|q| {
                            q["question"]
                                .as_str()
                                .and_then(|k| a.get(k))
                                .is_some_and(Value::is_string)
                        })
                }) {
                    return Err(ClaudeError::State);
                }
                &original
            } else {
                input
            };
            if tool.input != Some(tool.input_digest(source)) {
                return Err(ClaudeError::State);
            }
            tool.expected = match tool.name.as_str() {
                "Agent" => Some(fingerprint(&json!([input["description"], input["prompt"]]))),
                "WebFetch" => Some(fingerprint(&input["url"])),
                "Workflow" => Some(fingerprint(&input["description"])),
                "Monitor" => Some(fingerprint(&input["timeout_ms"])),
                "Bash" if input["run_in_background"] == true => {
                    Some(fingerprint(&Value::Bool(true)))
                }
                "ToolSearch" | "WebSearch" => Some(fingerprint(&input["query"])),
                "NotebookEdit" => Some(fingerprint(&json!([
                    input["notebook_path"],
                    input["new_source"]
                ]))),
                "Read" => Some(fingerprint(&input["file_path"])),
                "Edit" => Some(fingerprint(&json!([
                    input["file_path"],
                    input["old_string"],
                    input["new_string"],
                    input["replace_all"].as_bool().unwrap_or(false)
                ]))),
                "Write" => Some(fingerprint(&json!([input["file_path"], input["content"]]))),
                "AskUserQuestion" => {
                    Some(fingerprint(&json!([input["questions"], input["answers"]])))
                }
                _ => None,
            };
            tool.decision = Decision::AllowSent;
            json!({"behavior":"allow","updatedInput":input,"toolUseID":tool.id})
        } else if extra_wake {
            let reason = tool.timer_limit()?;
            tool.decision = Decision::BlockedWake;
            json!({"behavior":"deny","message":reason,"toolUseID":tool.id})
        } else {
            json!({"behavior":"deny","message":DENIAL,"toolUseID":tool.id})
        };
        let mut bytes = Zeroizing::new(serde_json::to_vec(&json!({"type":"control_response",
            "response":{"subtype":"success","request_id":ticket.0.as_str(),
            "response":response}}))?);
        bytes.push(b'\n');
        self.phase = Phase::Sent;
        Ok(bytes)
    }

    pub(super) fn outcome(&mut self, frame: &Value) -> Result<Option<ClaudeEvent>> {
        let msg = &frame["message"];
        if self.phase == Phase::Permission {
            self.select(&msg["content"][0]["tool_use_id"])?;
        }
        let tool = self.tool.as_mut().ok_or(ClaudeError::Protocol)?;
        let [block] = msg["content"]
            .as_array()
            .ok_or(ClaudeError::Protocol)?
            .as_slice()
        else {
            return Err(ClaudeError::Protocol);
        };
        if msg["role"] != "user"
            || block["type"] != "tool_result"
            || block["tool_use_id"] != tool.id
        {
            return Err(ClaudeError::Protocol);
        }
        if self.phase == Phase::Permission && tool.name == "StructuredOutput" {
            if self.output.is_none()
                || !self.waiting.is_empty()
                || block.get("is_error").is_some_and(|v| v != false)
                || block["content"] != "Structured output provided successfully"
                || frame["tool_use_result"] != block["content"]
            {
                return Err(ClaudeError::Protocol);
            }
            tool.decision = Decision::Written;
            self.phase = Phase::Result;
            return Ok(None);
        }
        // The CLI can refuse malformed input before asking for permission.
        // Match both native error fields and the exact call metadata. Never
        // echo the model or validator payload or fill in a missing argument.
        if self.phase == Phase::Permission
            && matches!(tool.name.as_str(), "Monitor" | "NotebookEdit")
            && block["is_error"] == true
            && frame["tool_result_meta"]
                == json!([{"id":tool.id,"remedy":{"kind":"advice_to_claude"},"input_invalid":true}])
            && block["content"].as_str().is_some_and(|s| {
                s.starts_with(&format!(
                    "<tool_use_error>InputValidationError: {} ",
                    tool.name
                )) && s.ends_with("</tool_use_error>")
            })
            && frame["tool_use_result"]
                .as_str()
                .is_some_and(|s| s.starts_with("InputValidationError: [") && s.ends_with(']'))
        {
            let event = if tool.name == "Monitor" {
                ClaudeEvent::InvalidMonitorInput
            } else {
                ClaudeEvent::InvalidNotebookInput
            };
            tool.decision = Decision::Refused;
            self.advance();
            return Ok(Some(event));
        }
        if self.phase == Phase::Permission && tool.name == "CronDelete" {
            if !tool.missing_reminder(frame, block) {
                return Err(ClaudeError::Protocol);
            }
            tool.decision = Decision::Refused;
            self.advance();
            return Ok(Some(ClaudeEvent::MissingReminder));
        }
        if self.phase == Phase::Permission {
            if block["is_error"] != true
                || frame["tool_result_meta"]
                    != json!([{"id":tool.id,"file_refusal":{"reason":"not_read"}}])
            {
                return Err(ClaudeError::Protocol);
            }
            tool.decision = Decision::Refused;
            self.advance();
            return Ok(Some(ClaudeEvent::Stream(StreamEvent::ToolFailed)));
        }
        let id = tool.ticket.take().ok_or(ClaudeError::Protocol)?;
        if tool.unconfirmed() {
            let result = &frame["tool_use_result"];
            if block["is_error"] == true {
                if !block["content"].is_string() || tool.name == "AskUserQuestion" {
                    return Err(ClaudeError::Protocol);
                }
                tool.decision = Decision::Refused;
                self.advance();
                return Ok(Some(ClaudeEvent::Failed(ClaudePermission(id))));
            }
            if block.get("is_error").is_some_and(|v| v != false)
                || !tool.verifies(result)
                || (tool.name == "WebSearch" && !search_receipt(result, &block["content"]))
                || (tool.name == "WebFetch" && block["content"] != result["result"])
                || (tool.name.starts_with("mcp__") && block["content"] != *result)
            {
                return Err(ClaudeError::Protocol);
            }
            tool.decision = Decision::Written;
            self.advance();
            return Ok(Some(ClaudeEvent::Written(ClaudePermission(id))));
        }
        let reason = if tool.decision == Decision::BlockedWake {
            tool.timer_limit()?
        } else {
            DENIAL
        };
        if block["is_error"] != true || block["content"] != reason {
            return Err(ClaudeError::Protocol);
        }
        tool.decision = Decision::Denied;
        self.advance();
        Ok(Some(ClaudeEvent::Denied(ClaudePermission(id))))
    }
}

// Compare the structured links with the actual tool message. The model's
// final prose and a zero process status cannot establish a successful lookup.
fn search_receipt(result: &Value, content: &Value) -> bool {
    use crate::domain::native::safe_label;
    let (Some(query), Some(items), Some(body)) = (
        result["query"].as_str(),
        result["results"].as_array(),
        content.as_str(),
    ) else {
        return false;
    };
    if query.is_empty() || !body.contains(query) || result["searchCount"].as_u64() != Some(1) {
        return false;
    }
    let mut seen = false;
    for section in items {
        if section.is_string() {
            continue;
        }
        let Some(links) = section["content"].as_array() else {
            return false;
        };
        if seen
            || identifier(&section["tool_use_id"]).is_err()
            || !body.contains(&section["content"].to_string())
        {
            return false;
        }
        seen = true;
        for link in links {
            let (Some(title), Some(url)) = (link["title"].as_str(), link["url"].as_str()) else {
                return false;
            };
            if title.trim().is_empty()
                || !safe_label(title)
                || !safe_label(url)
                || url.contains(char::is_whitespace)
                || !url
                    .strip_prefix("https://")
                    .or_else(|| url.strip_prefix("http://"))
                    .is_some_and(|s| !s.is_empty())
            {
                return false;
            }
        }
    }
    seen
}

#[test]
fn claude_web_search_correlates_query_and_returned_links() {
    let links = json!([{"title":"Example","url":"https://example.com/"}]);
    let mut result = json!({"query":"example domains","results":[{"tool_use_id":"search","content":links},"summary"],"searchCount":1});
    let message = json!(format!("example domains\nLinks: {links}"));
    let mut tool = Tool::new(&json!({"name":"WebSearch","id":"call","input":{}})).unwrap();
    tool.expected = Some(fingerprint(&result["query"]));
    assert!(tool.verifies(&result) && search_receipt(&result, &message));
    assert!(!search_receipt(&result, &json!("example domains")));
    result["query"] = json!("another");
    assert!(!tool.verifies(&result));
    result["query"] = json!("example domains");
    result["results"][0]["content"][0]["url"] = json!("https://other.example/");
    assert!(!search_receipt(&result, &message));
    result["results"] = json!(["search failed"]);
    assert!(!search_receipt(&result, &message));
}

#[test]
fn shell_success_needs_an_unambiguous_result() {
    let tool = Tool::new(&json!({"id":"cmd","name":"Bash","input":{}})).unwrap();
    let mut result = json!({"stdout":"ok","stderr":"","interrupted":false,"isImage":false});
    assert!(tool.verifies(&result));
    result["exitCode"] = json!(2);
    assert!(!tool.verifies(&result));
}

#[test]
fn claude_agent_alias_is_only_valid_in_the_final_denial() {
    let mut t = Tool::new(&json!({"id":"call","name":"Agent","input":{}})).unwrap();
    let input = json!({"prompt":"tag","description":"test","subagent_type":"general-purpose"});
    t.input = Some(fingerprint(&input));
    let mut receipt = json!({"tool_name":"Task","tool_use_id":"call","tool_input":input});
    assert!(!t.matches(&receipt, &input));
    assert!(t.denial_matches(&receipt));
    receipt["tool_input"]["prompt"] = json!("other");
    assert!(!t.denial_matches(&receipt));
    receipt["tool_input"] = input;
    receipt["tool_use_id"] = json!("other");
    assert!(!t.denial_matches(&receipt));
}

#[test]
fn claude_monitor_rejects_unapproved_lifetime_or_persistence() {
    let mut tool = Tool::new(&json!({"name":"Monitor","id":"watch","input":{}})).unwrap();
    let result = json!({"taskId":"b123","persistent":false,"timeoutMs":30000});
    assert!(!tool.verifies(&result));
    tool.expected = Some(fingerprint(&json!(30000)));
    assert!(tool.verifies(&result));
    for (key, value) in [
        ("taskId", json!("")),
        ("persistent", json!(true)),
        ("timeoutMs", json!(30001)),
        ("other", json!(true)),
    ] {
        let mut bad = result.clone();
        bad[key] = value;
        assert!(!tool.verifies(&bad));
    }
}

#[test]
fn claude_monitor_binds_only_the_documented_default_timeout() {
    let tool = Tool::new(&json!({"name":"Monitor","id":"watch","input":{}})).unwrap();
    let input = json!({"description":"test","command":"echo ok"});
    let mut current = input.clone();
    current["timeout_ms"] = json!(300000);
    assert_eq!(tool.input_digest(&input), tool.input_digest(&current));
    for value in [Value::Null, json!(300001), json!(5000), json!("300000")] {
        current["timeout_ms"] = value;
        assert_ne!(tool.input_digest(&input), tool.input_digest(&current));
    }
    current["timeout_ms"] = json!(300000);
    current["command"] = json!("echo other");
    assert_ne!(tool.input_digest(&input), tool.input_digest(&current));
}

#[test]
fn claude_fetch_requires_the_exact_approved_page_and_successful_receipt() {
    let mut tool = Tool::new(&json!({"name":"WebFetch","id":"call","input":{}})).unwrap();
    let url = "https://example.com/";
    let mut result = json!({"bytes":577,"durationMs":100,"code":200,"codeText":"OK","result":"Example","url":url});
    assert!(!tool.verifies(&result));
    tool.expected = Some(fingerprint(&json!(url)));
    assert!(tool.verifies(&result));
    for (key, bad) in [
        ("code", json!(302)),
        ("code", json!(500)),
        ("url", json!("https://other.org/")),
        ("bytes", json!(-1)),
        ("result", json!("")),
        ("headers", json!({})),
    ] {
        let original = result.clone();
        result[key] = bad;
        assert!(!tool.verifies(&result));
        result = original;
    }
}
