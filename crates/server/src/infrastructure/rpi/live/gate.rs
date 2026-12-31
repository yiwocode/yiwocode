//! RPi's tool_call hook owns the pending call until the matching RPC
//! response. An extension answer cannot release an approval.
mod files;
mod installed;
pub(super) mod settings;
use super::{Event, Result, RpiError, Value, data};
use crate::domain::native::safe_label;
use crate::infrastructure::{
    coding::{ToolStage, changes::Report},
    pi::live::dialogs::Dialogs,
    roots::inputs::Workspace,
};
use serde_json::json;
use std::{
    collections::{BTreeMap, VecDeque},
    env, fs, io,
    os::unix::fs::symlink,
    path::{Path, PathBuf},
    process::Command,
    sync::Arc,
};

struct Private(PathBuf);
impl Drop for Private {
    fn drop(&mut self) {
        // Only the scratch directory and its links, never their targets.
        let _ = fs::remove_dir_all(&self.0);
    }
}

// Independent of the parallel batch size and the total wire byte budget.
const MAX_TOOL_CALLS: u16 = 1024;

struct Call {
    ordinal: u16,
    name: String,
    args: Value,
    decision: Option<bool>,
    file: Option<Arc<files::File>>,
}

pub(super) struct Gate {
    display: Option<crate::infrastructure::pi::extensions::Entries>,
    revision: u16,
    _dir: Private,
    pub(super) bash: bool,
    tag: String,
    names: Vec<String>,
    calls: BTreeMap<String, Call>,
    ordinal: u16,
    changes: Report,
    waiting: Option<(String, String, bool)>,
    dialogs: Dialogs,
    dialog_id: Option<String>,
    events: VecDeque<Event>,
    inspection: Option<files::Inspection>,
    cancellation: Option<std::pin::Pin<Box<dyn Future<Output = bool> + Send + Sync>>>,
    pub(super) reader: Option<Workspace>,
}

fn operator() -> Option<PathBuf> {
    env::var_os("RPI_CODING_AGENT_DIR")
        .map(PathBuf::from)
        .or_else(|| env::var_os("HOME").map(|h| PathBuf::from(h).join(".rpi/agent")))
        .filter(|p| p.is_absolute() && p.is_dir())
}
impl Gate {
    pub(super) fn configure(cmd: &mut Command, parent: &Path, probe: bool) -> Result<Option<Self>> {
        let Some(agent) = operator() else {
            return Ok(None);
        };
        data::verify_owner(parent)?;
        let mut nonce = [0; 16];
        getrandom::fill(&mut nonce).map_err(io::Error::other)?;
        let tag = format!("yiwo-{:032x}", u128::from_ne_bytes(nonce));
        // Native skill locations can include the scratch path. Keep the
        // approval challenge independent of any model-visible identifier.
        getrandom::fill(&mut nonce).map_err(io::Error::other)?;
        let path = parent.join(format!("yiwo-{:032x}", u128::from_ne_bytes(nonce)));
        data::create_directory(&path)?;
        let dir = Private(path.clone());
        // Keep native output spools inside this launch's private directory.
        let temp = path.join("tmp");
        data::create_directory(&temp)?;
        cmd.arg("--agent-dir")
            .arg(&path)
            .env("TMPDIR", &temp)
            .env("TMP", &temp)
            .env("TEMP", &temp);
        for name in ["auth.json", "models.json", "mcp.json"] {
            let source = agent.join(name);
            if source.try_exists()? {
                symlink(source, path.join(name))?;
            }
        }
        let (config, settings) = if probe {
            (
                Value::Null,
                json!({"compaction":{"enabled":false},"retry":{"enabled":false}}),
            )
        } else {
            settings::read(&agent)?
        };
        fs::write(path.join("settings.json"), settings.to_string())?;
        let bash = if probe {
            cmd.arg("--no-mcp");
            false
        } else {
            installed::configure(cmd, &agent, &path, &config)?
        };
        let gate = path.join("approvals");
        data::create_directory(&gate)?;
        fs::write(
            gate.join("rpi-extension.json"),
            r#"{"wasm":"approval.wasm","rpiAbi":1,"capabilities":["ui"]}"#,
        )?;
        fs::write(
            gate.join("approval.wasm"),
            include_str!("approval.wat").replace("yiwo-@TAG@", &tag),
        )?;
        if probe {
            cmd.args(["--tools", "read"]);
        }
        cmd.arg("-e").arg(&gate);
        let mut gate = Self::new(dir, tag);
        gate.bash = bash;
        Ok(Some(gate))
    }

    pub(super) fn scratch(&self) -> &Path {
        &self._dir.0
    }

    fn new(dir: Private, tag: String) -> Self {
        Self {
            _dir: dir,
            bash: false,
            display: Some(Default::default()),
            revision: 0,
            tag,
            names: Vec::new(),
            calls: BTreeMap::new(),
            ordinal: 0,
            changes: Report::default(),
            waiting: None,
            dialogs: Dialogs::rpi(),
            dialog_id: None,
            events: VecDeque::new(),
            inspection: None,
            cancellation: None,
            reader: None,
        }
    }

    pub(super) fn ready(&self, v: &Value) -> bool {
        v["type"] == "extension_ui_request"
            && v["method"] == "notify"
            && v["message"]
                .as_str()
                .and_then(|m| m.strip_prefix(&self.tag))
                .and_then(|m| m.strip_prefix(':'))
                .and_then(|m| yiwocode_protocol::checked_json(m.as_bytes()).ok())
                .is_some_and(|m: Value| {
                    m["event"] == "session_start" && m["payload"]["type"] == "session_start"
                })
    }

    pub(super) fn idle(&self) -> bool {
        self.calls.is_empty()
            && self.waiting.is_none()
            && !self.dialogs.pending()
            && self.events.is_empty()
            && self.inspection.is_none()
            && self.cancellation.is_none()
    }

    pub(super) async fn poll(&mut self) -> Result<Option<Event>> {
        if let Some(inspect) = &mut self.inspection {
            let (file, mut event) = inspect.await?;
            if let (Some(proposed), Event::Approval { allow, detail, .. }) = (&file, &mut event)
                && self.granted().any(|earlier| earlier.conflicts(proposed))
            {
                *allow = false;
                *detail="RPi · This call conflicts with another approved file operation. Deny and request a separate step.".to_owned();
            }
            self.inspection = None;
            if let Event::Approval { allow, .. } = &event {
                let (_, id, enabled) = self.waiting.as_mut().ok_or(RpiError::State)?;
                *enabled = *allow;
                self.calls.get_mut(id).ok_or(RpiError::State)?.file = file.clone();
            }
            let patch = if let (Some(file), Event::Tool { ordinal, .. }) = (file, &event) {
                self.changes.record(file.image()).map(|text| Event::Diff {
                    revision: u32::from(*ordinal),
                    text,
                })
            } else {
                None
            };
            self.events.push_back(event);
            self.events.extend(patch);
        }
        Ok(self.events.pop_front())
    }

    pub(super) fn reading(&self) -> Option<(u16, Vec<crate::domain::display::Item>)> {
        if self.revision == 0 {
            return None;
        }
        let mut items = self
            .display
            .as_ref()
            .map_or_else(Vec::new, |entries| entries.items().to_vec());
        for item in &mut items {
            item.key = item.key.replacen("ext.pi.", "ext.rpi.", 1);
        }
        Some((self.revision, items))
    }

    // Passive messages can precede the handshake or arrive while a tool
    // decision is pending. Only the launch-bound marker belongs to setup.
    pub(super) fn passive(&mut self, frame: &mut Value) -> bool {
        if frame["type"] != "extension_ui_request"
            || !matches!(
                frame["method"].as_str(),
                Some(
                    "notify"
                        | "setTitle"
                        | "setStatus"
                        | "setWidget"
                        | "set_editor_text"
                        | "usageReport"
                )
            )
            || self.ready(frame)
        {
            return false;
        }
        let Some(display) = &mut self.display else {
            return true;
        };
        self.revision += 1;
        if self.revision >= 768 || frame.to_string().contains(&self.tag) {
            self.display = None;
            return true;
        }
        // RPi represents a removed value or an omitted placement with null.
        for key in ["statusText", "widgetLines", "widgetPlacement"] {
            if frame[key].is_null()
                && let Some(object) = frame.as_object_mut()
            {
                object.remove(key);
            }
        }
        if frame["method"] == "usageReport" {
            // This is an extension's report, never authoritative billing.
            // Do not relay arbitrary account fields or provider JSON.
            let data = &frame["data"];
            let mut line = String::from("Usage report");
            for key in [
                "tokens",
                "inputTokens",
                "outputTokens",
                "totalTokens",
                "requests",
            ] {
                if let Some(n) = data[key].as_u64() {
                    line.push_str(&format!(" · {key} {n}"));
                }
            }
            if line == "Usage report" {
                let count = data.as_array().map_or(1, Vec::len);
                line.push_str(&format!(" · {count} entries"));
            }
            *frame = json!({"type":"extension_ui_request","method":"setStatus","statusKey":"usageReport","statusText":line,"id":frame["id"]});
        }
        if display.display(frame).is_err() {
            self.display = None;
        }
        true
    }

    pub(super) fn extension(&mut self, frame: Value) -> Result<()> {
        if self.waiting.is_some() || self.dialogs.pending() {
            return Err(RpiError::Protocol.into());
        }
        if frame["title"] != self.tag {
            self.dialog_id = frame["id"].as_str().map(str::to_owned);
            let event = self
                .dialogs
                .request(frame)
                .map_err(|_| RpiError::Protocol)?;
            self.events.push_back(event);
            return Ok(());
        }
        let id = frame["id"]
            .as_str()
            .filter(|s| super::super::identifier(s))
            .ok_or(RpiError::Protocol)?;
        let message = frame["message"].as_str().ok_or(RpiError::Protocol)?;
        let data: Value =
            yiwocode_protocol::checked_json(message.as_bytes()).map_err(RpiError::from)?;
        let payload = &data["payload"];
        let key = payload["toolCallId"].as_str().ok_or(RpiError::Protocol)?;
        let call = self.calls.get(key).ok_or(RpiError::Protocol)?;
        if frame["method"] != "confirm"
            || data["event"] != "tool_call"
            || payload["type"] != "tool_call"
            || payload["toolName"] != call.name
            || payload["input"] != call.args
            || call.decision.is_some()
        {
            return Err(RpiError::Protocol.into());
        }
        self.waiting = Some((id.to_owned(), key.to_owned(), false));
        self.inspection = Some(files::preview(
            call,
            self.reader.clone().ok_or(RpiError::State)?,
        ));
        Ok(())
    }

    fn granted(&self) -> impl Iterator<Item = &Arc<files::File>> {
        self.calls
            .values()
            .filter(|c| c.decision == Some(true))
            .filter_map(|c| c.file.as_ref())
    }

    // RPi preflights a parallel batch before executing any of it. A denial
    // or a dialog answer can also release an earlier approved operation.
    pub(super) fn check_batch(&self) -> impl Future<Output = bool> + Send + Sync + use<> {
        let batch: Vec<_> = self.granted().cloned().collect();
        let reader = self.reader.clone();
        async move {
            for file in batch {
                let Some(reader) = reader.clone() else {
                    return false;
                };
                if !files::matches(file, reader, false).await {
                    return false;
                }
            }
            true
        }
    }

    pub(super) fn check(&self, key: u64) -> impl Future<Output = bool> + Send + Sync + use<> {
        let batch = self.check_batch();
        let pending = self
            .waiting
            .as_ref()
            .filter(|(_, _, enabled)| *enabled)
            .and_then(|(_, id, _)| self.calls.get(id))
            .filter(|c| u64::from(c.ordinal) == key)
            .zip(self.reader.clone())
            .map(|(call, w)| (call.file.clone(), w));
        async move {
            if !batch.await {
                return false;
            }
            match pending {
                Some((Some(file), w)) => files::matches(file, w, false).await,
                Some((None, _)) => true,
                None => false,
            }
        }
    }

    pub(super) fn decision(&mut self, key: u64, allow: bool) -> Result<Value> {
        let (id, call, enabled) = self.waiting.take().ok_or(RpiError::State)?;
        let call = self.calls.get_mut(&call).ok_or(RpiError::State)?;
        if u64::from(call.ordinal) != key || allow && !enabled || call.decision.is_some() {
            return Err(RpiError::State.into());
        }
        call.decision = Some(allow);
        self.events.push_back(Event::Resolved(key));
        Ok(json!({"type":"extension_ui_response","id":id,"confirmed":allow}))
    }

    pub(super) fn answer(&mut self, key: u64, value: &str) -> Result<Value> {
        let response = self
            .dialogs
            .answer(key, value)
            .map_err(|_| RpiError::Protocol)?;
        self.events
            .push_back(self.dialogs.resolve(key).map_err(|_| RpiError::Protocol)?);
        self.dialog_id = None;
        Ok(response)
    }

    pub(super) fn defer_cancellation(
        &mut self,
        frame: &Value,
    ) -> Result<zeroize::Zeroizing<Vec<u8>>> {
        let id = frame["id"]
            .as_str()
            .filter(|id| super::super::identifier(id))
            .ok_or(RpiError::Protocol)?;
        let response = json!({"type":"extension_ui_response","id":id,"cancelled":true});
        let mut line =
            zeroize::Zeroizing::new(serde_json::to_vec(&response).map_err(RpiError::from)?);
        line.push(b'\n');
        self.cancellation = Some(Box::pin(self.check_batch()));
        Ok(line)
    }

    pub(super) async fn check_cancellation(&mut self) -> Result<()> {
        if let Some(check) = &mut self.cancellation {
            if !check.await {
                return Err(RpiError::State.into());
            }
            self.cancellation = None;
        }
        Ok(())
    }

    pub(super) fn cancel(&mut self) -> Option<Value> {
        let id = if let Some((id, _, _)) = self.waiting.take() {
            self.inspection = None;
            id
        } else {
            let id = self.dialog_id.take()?;
            self.dialogs = Dialogs::rpi();
            id
        };
        Some(json!({"type":"extension_ui_response","id":id,"cancelled":true}))
    }

    pub(super) fn inventory(&self) -> (&[String], bool) {
        let pending = self.waiting.as_ref().is_some_and(|(_, key, enabled)| {
            *enabled
                && self
                    .calls
                    .get(key)
                    .is_some_and(|c| c.name == "mcp" || c.name.starts_with("mcp__"))
        });
        (&self.names, pending)
    }

    fn remember(names: &mut Vec<String>, name: &str) {
        if names.len() < 64
            && name.starts_with("mcp__")
            && name.len() <= 128
            && name.len() > 5
            && name
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.'))
            && !names.iter().any(|n| n == name)
        {
            names.push(name.to_owned());
        }
    }

    pub(super) fn catalog(&mut self, message: &Value) {
        Self::update(&mut self.names, message);
    }

    fn update(names: &mut Vec<String>, message: &Value) {
        if message["role"] != "system" {
            return;
        }
        if let Some(tools) = message["toolsRemoved"].as_array() {
            names.retain(|name| !tools.iter().any(|tool| tool["name"] == name.as_str()));
        }
        if let Some(tools) = message["toolsAdded"].as_array() {
            for tool in tools {
                if let Some(name) = tool["name"].as_str() {
                    Self::remember(names, name);
                }
            }
        }
    }

    pub(super) fn observe(&mut self, frame: &Value) -> Result<()> {
        if frame["type"] == "message_end" {
            self.catalog(&frame["message"]);
        }
        let Some(id) = frame["toolCallId"].as_str() else {
            return Ok(());
        };
        if frame["type"] == "tool_execution_start" {
            let name = frame["toolName"].as_str().ok_or(RpiError::Protocol)?;

            self.ordinal = self
                .ordinal
                .checked_add(1)
                .filter(|n| *n <= MAX_TOOL_CALLS)
                .ok_or(RpiError::Limit)?;
            let ordinal = self.ordinal;
            if let Some(parent) = frame.get("parentToolCallId") {
                let parent = parent
                    .as_str()
                    .and_then(|id| self.calls.get(id))
                    .ok_or(RpiError::Protocol)?;
                if parent.name != "codemode" || parent.decision != Some(true) {
                    return Err(RpiError::Protocol.into());
                }
            }
            let label = match name {
                "tool_search" => "Tool search",
                "codemode" => "Code execution",
                "read" => "File read",
                "write" | "edit" => "File change",
                "bash" => "Command",
                "ls" | "find" | "grep" => "Search",
                _ => "MCP tool",
            };
            let mut args = frame["args"].clone();
            if name == "edit" {
                files::prepare_edit(&mut args);
            }
            let call = Call {
                ordinal,
                name: name.into(),
                args,
                file: None,
                decision: None,
            };
            if self.calls.insert(id.into(), call).is_some() {
                return Err(RpiError::Protocol.into());
            }
            self.events.push_back(Event::Tool {
                ordinal,
                stage: ToolStage::Started(label),
                text: String::new(),
            });
        } else if frame["type"] == "tool_execution_end" {
            let call = self.calls.remove(id).ok_or(RpiError::Protocol)?;
            let ok = frame["isError"] == false;
            if ok && call.decision != Some(true) {
                return Err(RpiError::Protocol.into());
            }
            let ordinal = call.ordinal;
            let result = &frame["result"];
            let mut text = String::new();
            for item in result["content"].as_array().ok_or(RpiError::Protocol)? {
                if let Some(value) = item["text"].as_str() {
                    text.extend(value.chars().map(|c| {
                        if c == '\n' || safe_label(c.encode_utf8(&mut [0; 4])) {
                            c
                        } else {
                            ' '
                        }
                    }));
                }
            }
            if text.len() > 16384 {
                text.truncate(text.floor_char_boundary(16384));
                text.push_str("\n[output truncated]");
            }
            let code = result["structuredContent"]["exit_code"]
                .as_i64()
                .and_then(|i| i32::try_from(i).ok());
            let stage = if ok {
                ToolStage::Completed(code)
            } else {
                ToolStage::Failed
            };
            if let Some(file) = call.file.filter(|_| ok) {
                self.inspection = Some(files::postimage(
                    file,
                    self.reader.clone().ok_or(RpiError::State)?,
                    ordinal,
                    stage,
                    text,
                ));
            } else {
                self.events.push_back(Event::Tool {
                    ordinal,
                    stage,
                    text,
                });
            }
        }
        Ok(())
    }
}

#[test]
fn replay_declarations_without_promoting_failed_lookups() {
    let mut names = Vec::new();
    let tool = json!({"name":"mcp__fixture__receipt"});
    let add = json!({"role":"system","toolsAdded":[tool]});
    Gate::update(&mut names, &add);
    Gate::update(
        &mut names,
        &json!({"role":"assistant","toolsAdded":[{"name":"mcp__invented"}]}),
    );
    assert_eq!(names, ["mcp__fixture__receipt"]);
    Gate::update(&mut names, &json!({"role":"system","toolsRemoved":[tool]}));
    assert!(names.is_empty());
    Gate::update(&mut names, &add);
    assert_eq!(names, ["mcp__fixture__receipt"]);
}

#[tokio::test]
async fn late_abort_reply_survives_cancelled_polls_and_short_writes() {
    use crate::infrastructure::roots::Parent;
    use futures_util::FutureExt;
    use tokio::io::{AsyncReadExt, AsyncWriteExt, duplex};
    let base = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../../build/tmp")
        .join(format!("late-{}", std::process::id()));
    fs::create_dir_all(base.join("allowed/project")).unwrap();
    fs::create_dir(base.join("data")).unwrap();
    let parent = Parent::open(&base.join("allowed"), &base.join("data")).unwrap();
    let mut gate = Gate::new(Private(base), "hook".into());
    gate.reader = Some(Workspace {
        identity: parent.identify("project").unwrap(),
        parent,
        root: "project".into(),
        managed: None,
    });
    let args = json!({"path":"first","content":"v"});
    gate.observe(
        &json!({"type":"tool_execution_start","toolCallId":"first","toolName":"write","args":args}),
    )
    .unwrap();
    let payload = json!({"event":"tool_call","payload":{"type":"tool_call","toolCallId":"first","toolName":"write","input":args}});
    gate.extension(
        json!({"method":"confirm","title":"hook","id":"one","message":payload.to_string()}),
    )
    .unwrap();
    assert!(matches!(
        gate.poll().await.unwrap(),
        Some(Event::Tool { .. })
    ));
    assert!(matches!(
        gate.poll().await.unwrap(),
        Some(Event::Approval { allow: true, .. })
    ));
    gate.decision(1, true).unwrap();
    assert!(matches!(
        gate.poll().await.unwrap(),
        Some(Event::Resolved(1))
    ));
    let (mut live, mut peer) = super::tests::peer();
    live.tools = Some(gate);
    live.turn = "turn".into();
    live.rpc.abort_requested = true;
    let (write, mut capture) = duplex(5);
    live.write = Box::new(write);
    peer.write_all(b"{\"type\":\"extension_ui_request\",\"id\":\"late\",\"method\":\"confirm\"}\n")
        .await
        .unwrap();
    let mut line = Vec::new();
    for _ in 0..120 {
        assert!(live.next().now_or_never().is_none());
        let mut bytes = [0; 5];
        if let Some(n) = capture.read(&mut bytes).now_or_never() {
            line.extend_from_slice(&bytes[..n.unwrap()]);
        }
        if line.ends_with(b"\n") {
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(2)).await;
    }
    assert_eq!(
        serde_json::from_slice::<Value>(&line).ok(),
        Some(json!({"type":"extension_ui_response","id":"late","cancelled":true}))
    );
}

#[test]
fn rpi_display_is_scoped_cleared_and_never_grants_consent() {
    let path = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../../build/tmp")
        .join(format!("display-{}", std::process::id()));
    fs::create_dir_all(&path).unwrap();
    let mut gate = Gate::new(Private(path), "yiwo-private".into());
    let msg =
        |id: &str, method: &str| json!({"id":id,"method":method,"type":"extension_ui_request"});
    let mut marker = msg("s", "notify");
    marker["message"] = json!(
        "yiwo-private:{\"event\":\"session_start\",\"payload\":{\"type\":\"session_start\"}}"
    );
    assert!(!gate.passive(&mut marker));
    assert!(gate.reading().is_none());
    assert!(!gate.passive(&mut msg("a", "confirm")));
    let mut widget = msg("w", "setWidget");
    widget["widgetKey"] = json!("private-key");
    widget["widgetPlacement"] = Value::Null;
    widget["widgetLines"] = json!(["initial"]);
    assert!(gate.passive(&mut widget));
    assert_eq!(gate.reading().unwrap().1[0].key, "ext.rpi.widget.0");
    widget["id"] = json!("c");
    widget["widgetLines"] = Value::Null;
    assert!(gate.passive(&mut widget));
    assert!(gate.reading().unwrap().1.is_empty());
    let mut usage = msg("u", "usageReport");
    usage["data"] = json!({"tokens":13,"private":"omitted"});
    assert!(gate.passive(&mut usage));
    let (_, items) = gate.reading().unwrap();
    let crate::domain::display::Content::Text { text, .. } = &items[0].content else {
        panic!()
    };
    assert_eq!(text, "Usage report · tokens 13");
    let mut bad = msg("b", "setTitle");
    bad["title"] = json!("leak yiwo-private");
    assert!(gate.passive(&mut bad));
    assert!(gate.reading().unwrap().1.is_empty());
    assert!(gate.idle());
}

#[test]
fn long_tool_sequences_keep_distinct_approval_keys() {
    let path = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../../build/tmp")
        .join(format!("long-{}", std::process::id()));
    fs::create_dir_all(&path).unwrap();
    let mut gate = Gate::new(Private(path), "hook".into());
    gate.ordinal = 64;
    let start = json!({"type":"tool_execution_start","toolCallId":"next","toolName":"read"});
    gate.observe(&start).unwrap();
    assert_eq!(gate.calls["next"].ordinal, 65);
    assert!(gate.observe(&start).is_err());
    gate.ordinal = MAX_TOOL_CALLS;
    assert!(matches!(
        gate.observe(
            &json!({"type":"tool_execution_start","toolCallId":"extra","toolName":"read"})
        ),
        Err(super::Error::Protocol(RpiError::Limit))
    ));
    assert!(gate.observe(&json!({"type":"tool_execution_end","toolCallId":"next","isError":false,"result":{"content":[]}})).is_err());
}
