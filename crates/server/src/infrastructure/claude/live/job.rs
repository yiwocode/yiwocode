//! One approved local shell job, monitor, workflow or subagent. Claude may finish the first answer either
//! side of the notification. A watch may also produce interim replies. Only
//! the final result carries the producer's run identifier.
use super::super::{Phase, identifier};
use super::{
    AsyncWriteExt, ChildStdin, Claude, Error, Event, Path, Result, ToolStage, Value, VecDeque,
    json, results,
};
use crate::domain::display::usage::{Count, Usage};

#[derive(PartialEq, Eq, Default)]
enum Stage {
    #[default]
    Approved,
    Listed,
    Started,
    Running,
    Updated,
    Notified,
    Removed,
    Read,
}

#[derive(Default)]
enum Kind {
    #[default]
    Shell,
    Monitor,
    Workflow(Script),
    Agent(&'static str),
}

#[derive(PartialEq, Eq, Default)]
enum Replies {
    #[default]
    Initial,
    Waiting,
    Final,
}

struct Script {
    source: String,
    description: String,
    name: String,
}

#[derive(Default)]
pub(super) struct Job {
    tool: String,
    kind: Kind,
    child_reply: bool,
    task: String,
    run: String,
    stage: Stage,
    success: bool,
    wire: Vec<u8>,
    sent: usize,
    replies: Replies,
    usage: Option<Usage>,
}
fn request(name: &str, task: &str) -> Vec<u8> {
    let mut bytes=json!({"type":"control_request","request_id":name,"request":{"subtype":name,"task_id":task}}).to_string().into_bytes();
    bytes.push(b'\n');
    bytes
}

impl Job {
    pub(super) fn new(tool: String) -> Self {
        Self {
            tool,
            ..Self::default()
        }
    }
    pub(super) fn workflow(tool: String, input: &Value) -> Result<Self> {
        Ok(Self {
            kind: Kind::Workflow(Script {
                source: input["script"].as_str().ok_or(Error::Identity)?.to_owned(),
                description: input["description"]
                    .as_str()
                    .ok_or(Error::Identity)?
                    .to_owned(),
                name: String::new(),
            }),
            ..Self::new(tool)
        })
    }
    pub(super) fn monitor(tool: String) -> Self {
        Self {
            tool,
            kind: Kind::Monitor,
            ..Self::default()
        }
    }
    pub(super) fn agent(tool: String, model: &'static str) -> Self {
        Self {
            kind: Kind::Agent(model),
            ..Self::new(tool)
        }
    }
    fn task_type(&self) -> &'static str {
        if matches!(self.kind, Kind::Workflow(_)) {
            "local_workflow"
        } else if matches!(self.kind, Kind::Agent(_)) {
            "local_agent"
        } else {
            "local_bash"
        }
    }
    pub(super) fn launched(&mut self, result: &Value) -> Result<()> {
        if self.stage != Stage::Started
            || if let Kind::Agent(model) = self.kind {
                result["agentId"] != self.task
                    || result["resolvedModel"] != model
                    || result["isAsync"] != true
                    || result["status"] != "async_launched"
            } else if let Kind::Workflow(script) = &self.kind {
                result["taskId"] != self.task
                    || result["taskType"] != self.task_type()
                    || result["workflowName"] != script.name
                    || result["summary"] != script.description
                    || result["status"] != "async_launched"
            } else if matches!(self.kind, Kind::Monitor) {
                result["taskId"] != self.task || result["persistent"] != false
            } else {
                result["backgroundTaskId"] != self.task
            }
        {
            return Err(Error::Identity);
        }
        self.stage = Stage::Running;
        Ok(())
    }
    pub(super) fn writing(&self) -> bool {
        self.sent < self.wire.len()
    }
    pub(super) async fn write(&mut self, input: &mut ChildStdin) -> Result<()> {
        let n = input.write(&self.wire[self.sent..]).await?;
        if n == 0 {
            return Err(Error::Identity);
        }
        self.sent += n;
        Ok(())
    }
    pub(super) fn stopped(&self, frame: &Value, session: &str) -> bool {
        frame["type"] == "system"
            && frame["subtype"] == "task_notification"
            && frame["status"] == "stopped"
            && frame["session_id"] == session
            && self.identity(frame)
            && frame["tool_use_id"] == self.tool
    }
    pub(super) fn stop(&self) -> Option<Vec<u8>> {
        matches!(self.stage, Stage::Listed | Stage::Started | Stage::Running)
            .then(|| request("stop_task", &self.task))
    }
    pub(super) fn finished(&self) -> bool {
        self.stage == Stage::Read && self.replies == Replies::Final
    }
    fn identity(&self, frame: &Value) -> bool {
        frame["task_id"] == self.task && frame["run_id"] == self.run
    }
    pub(super) fn consume(
        &mut self,
        rpc: &mut Claude,
        frame: &Value,
        root: &Path,
        pending: &mut VecDeque<Event>,
    ) -> Result<bool> {
        if matches!(self.kind, Kind::Agent(_))
            && frame["type"] == "assistant"
            && !frame["parent_tool_use_id"].is_null()
        {
            if self.stage != Stage::Running
                || frame["session_id"] != rpc.session
                || frame["agent_id"] != self.task
                || frame["parent_tool_use_id"] != self.tool
                || frame["subagent_type"] != "general-purpose"
                || !frame["uuid"].as_str().is_some_and(super::super::uuid)
                || frame["message"]["role"] != "assistant"
                || frame.get("error").is_some()
            {
                return Err(Error::Identity);
            }
            // Only the main reply is visible. The task notification may also
            // include private child output and local transcript paths.
            for block in frame["message"]["content"]
                .as_array()
                .ok_or(Error::Identity)?
            {
                match block["type"].as_str() {
                    Some("text") if block["text"].as_str().is_some_and(|s| !s.is_empty()) => {
                        self.child_reply = true
                    }
                    Some("thinking" | "redacted_thinking") => (),
                    _ => return Err(Error::Identity),
                }
            }
            return Ok(true);
        }
        if frame["type"] == "control_response" {
            let reply = &frame["response"];
            let record = &reply["response"];
            if self.stage != Stage::Removed
                || self.writing()
                || reply["request_id"] != "get_task_output"
                || reply["subtype"] != "success"
                || record["task_id"] != self.task
            {
                return Err(Error::Identity);
            }
            let text = record["output"].as_str().ok_or(Error::Identity)?;
            let bytes = record["total_bytes"].as_u64().ok_or(Error::Identity)?;
            let truncated = record["truncated"].as_bool().ok_or(Error::Identity)?;
            if bytes < text.len() as u64 || (!truncated && bytes != text.len() as u64) {
                return Err(Error::Identity);
            }
            let status = if self.success { "completed" } else { "failed" };
            let suffix = if truncated { " (partial)" } else { "" };
            pending.push_back(Event::Tool {
                ordinal: 1,
                stage: if self.success {
                    ToolStage::Completed(None)
                } else {
                    ToolStage::Failed
                },
                text: format!(
                    "{} {status}{suffix}\n{}",
                    if matches!(self.kind, Kind::Monitor) {
                        "Monitor"
                    } else {
                        "Background command"
                    },
                    results::visible(text, root)
                ),
            });
            self.stage = Stage::Read;
            return Ok(true);
        }
        if frame["type"] != "system" {
            return Ok(false);
        }
        if frame["session_id"] != rpc.session || !frame["parent_tool_use_id"].is_null() {
            return Err(Error::Identity);
        }
        match frame["subtype"].as_str() {
            Some("background_tasks_changed") if self.stage == Stage::Approved => {
                let list = frame["tasks"].as_array().ok_or(Error::Identity)?;
                let [entry] = list.as_slice() else {
                    return Err(Error::Identity);
                };
                if entry["task_type"] != self.task_type()
                    || matches!(self.kind, Kind::Agent(_))
                        && entry["subagent_type"] != "general-purpose"
                    || matches!(&self.kind,Kind::Workflow(s) if entry["description"]!=s.description)
                    || !entry["parent_task_id"].is_null()
                {
                    return Err(Error::Identity);
                }
                self.task = identifier(&entry["task_id"])?.to_owned();
                self.run = identifier(&entry["run_id"])?.to_owned();
                self.stage = Stage::Listed;
            }
            Some("task_started")
                if self.stage == Stage::Listed
                    && self.identity(frame)
                    && frame["tool_use_id"] == self.tool
                    && frame["task_type"] == self.task_type()
                    && (!matches!(self.kind, Kind::Agent(_))
                        || frame["subagent_type"] == "general-purpose"
                            && frame["spawn_depth"] == 1)
                    && (matches!(self.kind, Kind::Workflow(_))
                        || frame["is_backgrounded"] == true) =>
            {
                if let Kind::Workflow(script) = &mut self.kind {
                    if frame["prompt"] != script.source
                        || frame["description"] != script.description
                        || frame.get("is_backgrounded").is_some_and(|v| v != true)
                    {
                        return Err(Error::Identity);
                    }
                    script.name = identifier(&frame["workflow_name"])?.to_owned();
                }
                self.stage = Stage::Started
            }
            Some("task_updated") if self.stage == Stage::Running && self.identity(frame) => {
                self.success = match frame["patch"]["status"].as_str() {
                    Some("completed") => true,
                    Some("failed") => false,
                    _ => return Err(Error::Identity),
                };
                self.stage = Stage::Updated;
            }
            Some("task_notification")
                if self.stage == Stage::Updated
                    && self.identity(frame)
                    && frame["tool_use_id"] == self.tool
                    && frame["status"] == if self.success { "completed" } else { "failed" } =>
            {
                if matches!(self.kind, Kind::Shell | Kind::Monitor) {
                    self.wire = request("get_task_output", &self.task);
                } else if matches!(self.kind, Kind::Agent(_)) && self.success && !self.child_reply {
                    return Err(Error::Identity);
                }
                self.stage = Stage::Notified;
            }
            Some("background_tasks_changed")
                if self.stage == Stage::Notified && frame["tasks"] == json!([]) =>
            {
                if matches!(self.kind, Kind::Agent(_) | Kind::Workflow(_)) {
                    let (stage, text) = if matches!(self.kind, Kind::Workflow(_)) {
                        if self.success {
                            (ToolStage::Completed(None), "Local workflow completed")
                        } else {
                            (ToolStage::Failed, "Local workflow failed")
                        }
                    } else if self.success {
                        (ToolStage::Completed(None), "Subagent completed")
                    } else {
                        (ToolStage::Failed, "Subagent failed")
                    };
                    pending.push_back(Event::Tool {
                        ordinal: 1,
                        stage,
                        text: text.into(),
                    });
                    self.stage = Stage::Read;
                } else {
                    self.stage = Stage::Removed
                }
            }
            Some("init")
                if (matches!(self.stage, Stage::Removed | Stage::Read)
                    || matches!(self.kind, Kind::Monitor) && self.stage == Stage::Running)
                    && self.replies == Replies::Waiting
                    && rpc.completed() =>
            {
                rpc.phase = Phase::Init;
                return Ok(false);
            }
            Some("status" | "ui_invalidate" | "thinking_tokens") => return Ok(false),
            _ => return Err(Error::Identity),
        }
        Ok(true)
    }
    pub(super) fn result(&mut self, rpc: &mut Claude, frame: &Value) -> Result<()> {
        match self.replies {
            Replies::Initial
                if frame["origin"].is_null()
                    && !matches!(self.stage, Stage::Approved | Stage::Listed | Stage::Started) =>
            {
                self.usage = rpc.take_usage();
                self.replies = Replies::Waiting;
            }
            // Only one approved Monitor can run here. Its line notifications
            // have no run ID. Include usage, but never treat one as an exit.
            Replies::Waiting
                if matches!(self.kind, Kind::Monitor)
                    && frame["origin"]
                        == json!({"kind":"task-notification","producer":"session-task"}) =>
            {
                self.usage = self
                    .usage
                    .take()
                    .zip(rpc.take_usage())
                    .map(|(a, b)| sum(a, b));
            }
            Replies::Waiting
                if matches!(self.stage, Stage::Removed | Stage::Read)
                    && frame["origin"]
                        == json!({"kind":"task-notification","producer":"session-task","runId":self.run}) =>
            {
                self.replies = Replies::Final;
                rpc.usage = self
                    .usage
                    .take()
                    .zip(rpc.take_usage())
                    .map(|(first, last)| sum(first, last));
            }
            _ => return Err(Error::Identity),
        }
        Ok(())
    }
}

pub(super) fn sum(a: Usage, b: Usage) -> Usage {
    let both = |a: Option<Count>, b: Option<Count>| {
        let mut count = a?;
        count.tokens = count.tokens.checked_add(b?.tokens)?;
        Some(count)
    };
    Usage {
        input: both(a.input, b.input),
        output: both(a.output, b.output),
        cache_read: both(a.cache_read, b.cache_read),
        cache_write: both(a.cache_write, b.cache_write),
        ..Usage::default()
    }
}

#[test]
fn claude_job_rejects_wrong_run_and_unverified_output() {
    let mut watched = Job::monitor("op".into());
    watched.task = "task".into();
    watched.stage = Stage::Started;
    assert!(
        watched
            .launched(&json!({"backgroundTaskId":"task"}))
            .is_err()
    );
    assert!(watched.launched(&json!({"taskId":"other"})).is_err());
    watched
        .launched(&json!({"taskId":"task","persistent":false,"timeoutMs":1000}))
        .unwrap();
    let mut job = Job::new("op".into());
    let sid = "01234567-89ab-4cde-8123-456789abcdef";
    let mut rpc = Claude::new(std::num::NonZeroU64::MIN, sid, true).unwrap();
    let mut pending = VecDeque::new();
    let root = Path::new("/test");
    let mut frame = json!({"type":"system","subtype":"background_tasks_changed","session_id":sid,"tasks":[{"task_id":"task","run_id":"run","task_type":"local_bash"}]});
    assert!(job.consume(&mut rpc, &frame, root, &mut pending).unwrap());
    frame = json!({"type":"system","session_id":sid,"subtype":"task_started","task_id":"task","task_type":"local_bash","is_backgrounded":true,"run_id":"wrong","tool_use_id":"op"});
    assert!(job.consume(&mut rpc, &frame, root, &mut pending).is_err());
    frame["run_id"] = json!("run");
    assert!(job.consume(&mut rpc, &frame, root, &mut pending).unwrap());
    assert!(job.launched(&json!({"backgroundTaskId":"other"})).is_err());
    job.launched(&json!({"backgroundTaskId":"task"})).unwrap();
    assert_eq!(job.stop().unwrap(), request("stop_task", "task"));
    let mut stopped = json!({"type":"system","subtype":"task_notification","status":"stopped","session_id":sid,"task_id":"task","run_id":"run","tool_use_id":"op"});
    assert!(job.stopped(&stopped, sid));
    stopped["tool_use_id"] = json!("wrong");
    assert!(!job.stopped(&stopped, sid));
    let output = json!({"type":"control_response","response":{"request_id":"get_task_output","subtype":"success","response":{"task_id":"task","output":"private","total_bytes":7,"truncated":false}}});
    assert!(job.consume(&mut rpc, &output, root, &mut pending).is_err());
    assert!(pending.is_empty() && !job.finished());
}

#[test]
fn claude_agent_never_publishes_child_frames_or_joins_an_unrelated_run() {
    let id = "01234567-89ab-4cde-8123-456789abcdef";
    let mut rpc = Claude::new(std::num::NonZeroU64::MIN, id, true).unwrap();
    let mut job = Job::agent("tool".into(), "model");
    job.stage = Stage::Started;
    job.task = "a".into();
    job.run = "r".into();
    let root = Path::new("atlas");
    let mut pending = VecDeque::new();
    let mut launch =
        json!({"agentId":"a","resolvedModel":"other","status":"async_launched","isAsync":true});
    assert!(job.launched(&launch).is_err());
    launch["resolvedModel"] = json!("model");
    job.launched(&launch).unwrap();
    let mut child = json!({"type":"assistant","subagent_type":"general-purpose","agent_id":"a","session_id":id,"parent_tool_use_id":"other","uuid":id,"message":{"role":"assistant","content":[{"type":"thinking","thinking":"private"}]}});
    assert!(job.consume(&mut rpc, &child, root, &mut pending).is_err());
    child["parent_tool_use_id"] = json!("tool");
    assert!(job.consume(&mut rpc, &child, root, &mut pending).unwrap());
    assert!(!job.child_reply);
    child["message"]["content"] = json!([{"type":"text","text":"tag"}]);
    assert!(job.consume(&mut rpc, &child, root, &mut pending).unwrap());
    assert!(job.child_reply && pending.is_empty());
    assert!(!job.finished());
}

#[test]
fn claude_monitor_line_replies_never_finish_the_job() {
    let sid = "01234567-89ab-4cde-8123-456789abcdef";
    let mut rpc = Claude::new(std::num::NonZeroU64::MIN, sid, true).unwrap();
    let mut watch = Job::monitor("watch".into());
    watch.stage = Stage::Running;
    watch.run = "run".into();
    let line = json!({"origin":{"kind":"task-notification","producer":"session-task"}});
    let final_reply =
        json!({"origin":{"kind":"task-notification","producer":"session-task","runId":"run"}});
    let mut shell = Job::new("op".into());
    shell.stage = Stage::Running;
    for job in [&mut shell, &mut watch] {
        assert!(job.result(&mut rpc, &line).is_err());
        job.result(&mut rpc, &json!({})).unwrap();
    }
    assert!(shell.result(&mut rpc, &line).is_err());
    let mut pending = VecDeque::new();
    for _ in 0..2 {
        rpc.phase = Phase::Complete;
        let init = json!({"type":"system","subtype":"init","session_id":sid});
        assert!(
            !watch
                .consume(&mut rpc, &init, Path::new("."), &mut pending)
                .unwrap()
        );
        assert!(watch.result(&mut rpc, &final_reply).is_err());
        watch.result(&mut rpc, &line).unwrap();
        assert!(!watch.finished());
    }
    watch.stage = Stage::Read;
    assert!(watch.result(&mut rpc,&json!({"origin":{"kind":"task-notification","producer":"session-task","runId":"other"}})).is_err());
    assert!(!watch.finished());
    watch.result(&mut rpc, &final_reply).unwrap();
    assert!(watch.finished());
    assert!(watch.result(&mut rpc, &line).is_err());
}

#[test]
fn claude_workflow_correlates_script_receipt_and_final_run() {
    let sid = "01234567-89ab-4cde-8123-456789abcdef";
    let mut rpc = Claude::new(std::num::NonZeroU64::MIN, sid, true).unwrap();
    let mut events = VecDeque::new();
    let mut job = Job::workflow(
        "op".into(),
        &json!({"script":"return 1","description":"sample"}),
    )
    .unwrap();
    let mut receive = |job: &mut Job, mut frame: Value| {
        frame["type"] = json!("system");
        frame["session_id"] = json!(sid);
        job.consume(&mut rpc, &frame, Path::new("/test"), &mut events)
    };
    let item =
        json!({"task_type":"local_workflow","task_id":"id","run_id":"run","description":"sample"});
    assert!(
        receive(
            &mut job,
            json!({"subtype":"background_tasks_changed","tasks":[item]})
        )
        .unwrap()
    );
    let mut start = item;
    start["subtype"] = json!("task_started");
    start["workflow_name"] = json!("one");
    start["tool_use_id"] = json!("op");
    start["prompt"] = json!("return 2");
    assert!(receive(&mut job, start.clone()).is_err());
    start["prompt"] = json!("return 1");
    assert!(receive(&mut job, start).unwrap());
    let mut receipt = json!({"status":"async_launched","taskId":"id","taskType":"local_workflow","summary":"sample","workflowName":"other","runId":"wf_inner"});
    assert!(job.launched(&receipt).is_err());
    receipt["workflowName"] = json!("one");
    job.launched(&receipt).unwrap();
    assert_eq!(job.stop().unwrap(), request("stop_task", "id"));
    assert!(receive(&mut job,json!({"subtype":"task_updated","task_id":"id","run_id":"run","patch":{"status":"completed"}})).unwrap());
    let mut note = json!({"subtype":"task_notification","task_id":"id","run_id":"wrong","tool_use_id":"op","status":"completed"});
    assert!(receive(&mut job, note.clone()).is_err());
    note["run_id"] = json!("run");
    assert!(receive(&mut job, note).unwrap());
    assert!(!job.writing());
    assert!(
        receive(
            &mut job,
            json!({"subtype":"background_tasks_changed","tasks":[]})
        )
        .unwrap()
    );
    assert!(!job.finished());
    assert_eq!(events.len(), 1);
}
