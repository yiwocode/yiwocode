//! One supervised app-server, private thread and operation. The caller owns
//! authority, durable dispatch records and recovery after uncertain writes.
mod delegation;
mod delivery;
mod operations;
mod permissions;
mod questions;
mod steer;
#[cfg(test)]
mod tests;
mod tools;

pub(crate) use super::probe::Error;
use super::{
    Codex, CodexError, CodexEvent, MAX_FRAME, Phase, StreamEvent, identifier, line, probe::process,
};
use crate::domain::native::{safe_label, valid_effort, valid_model};
pub(crate) use delivery::fits;
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::{num::NonZeroU64, path::Path, time::Duration};
use tokio::{
    io::{AsyncBufReadExt, AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt, BufReader},
    time::timeout,
};
use zeroize::Zeroizing;

type Result<T> = std::result::Result<T, Error>;
const SETUP: Duration = Duration::from_secs(15);

pub(crate) use crate::infrastructure::coding::Event;

enum Compaction {
    Waiting,
    Running(String),
    Completed,
    Failed,
}

pub(crate) struct Live {
    read: BufReader<Box<dyn AsyncRead + Send + Sync + Unpin>>,
    write: Box<dyn AsyncWrite + Send + Sync + Unpin>,
    owner: Option<process::Guard>,
    partial: Zeroizing<Vec<u8>>,
    read_limit: usize,
    adapter: Codex,
    cwd: String,
    model: String,
    provider: String,
    fork_parent: Option<String>,
    tools: tools::Tools,
    delegate: Option<delegation::Delegate>,
    compact: Option<Compaction>,
    steering: Option<steer::Pending>,
    steered: bool,
    operation: Option<operations::Operation>,
    results: std::collections::VecDeque<Event>,
    interrupt: bool,
    acknowledged: bool,
    message_started: bool,
    window: (u16, Option<u64>),
    rate: crate::infrastructure::coding::ElapsedRate,
    diff: Option<(u32, [u8; 32])>,
    frames: usize,
    bytes_left: usize,
}

// An approval for a risky command may authorize a single sandboxed run.
// Never let acceptance authorize a sandbox retry or extra permissions.
fn policy() -> Value {
    json!({"granular":{"sandbox_approval":false,"rules":true,"mcp_elicitations":false,
          "request_permissions":false,"skill_approval":false}})
}

fn sandbox() -> Value {
    json!({"type":"workspaceWrite","writableRoots":[],"networkAccess":false,
        "excludeTmpdirEnvVar":true,"excludeSlashTmp":true})
}

// At most two one-time protocol observations and one fatal stage per
// process. Only fixed, developer-authored labels may reach diagnostics.
fn diagnostic(message: &'static str) {
    use std::io::Write;
    let _ = writeln!(std::io::stderr().lock(), "Codex live adapter: {message}");
}

fn failure_stage(frame: &Value) -> &'static str {
    match frame["method"].as_str() {
        None => "invalid turn response",
        Some("turn/started") => "invalid turn start",
        Some("turn/completed") => "inconsistent terminal snapshot",
        Some("item/commandExecution/requestApproval") => "unmatched command approval",
        Some("item/fileChange/requestApproval") => "unmatched file approval",
        Some("item/tool/requestUserInput") => "unsupported native question",
        Some("serverRequest/resolved") => "unmatched request resolution",
        Some("item/started") => "invalid item start",
        Some("item/completed") => "invalid item completion",
        Some("item/agentMessage/delta") => "invalid message delta",
        Some("item/commandExecution/outputDelta") => "unmatched command output",
        Some("turn/diff/updated") => "invalid diff",
        Some("model/rerouted") => "model changed during turn",
        _ => "unsupported native request",
    }
}

impl Live {
    /// Check the host executable and existing native login without sending
    /// a user task. Dropping this owner closes its pipes and cancels the worker.
    pub(crate) async fn prepare(service: i64) -> Result<Self> {
        Self::prepare_turn(service, false).await
    }

    pub(crate) async fn prepare_turn(service: i64, delegate: bool) -> Result<Self> {
        timeout(SETUP, async {
            let (read, write, guard) = process::launch_turn(delegate).await?;
            let mut live = Self::connected(Box::new(read), Box::new(write), Some(guard));
            let init = live.initialize()?;
            live.send(&init).await?;
            let result = live.response(1).await?;
            live.adapter
                .receive(1, &line(json!({"id":1,"result":result}))?)?;
            let ready = live.adapter.initialized()?;
            live.send(&ready).await?;
            live.send(&line(
                json!({"id":2,"method":"account/read","params":{"refreshToken":false}}),
            )?)
            .await?;
            let account = live.response(2).await?;
            if super::probe::login_status(&account)? != crate::domain::native::Status::Ready {
                return Err(CodexError::Rejected.into());
            }
            live.send(&line(super::probe::config_request())?).await?;
            let recipient = super::probe::Recipient::read(&live.response(10).await?)?;
            if recipient.revision.unwrap_or(1) != service {
                return Err(CodexError::Unsupported.into());
            }
            live.provider = recipient.provider;
            live.delegate = delegate.then(Default::default);
            Ok(live)
        })
        .await?
    }

    // Codex 0.179.0 gates granular approval behind this capability, even
    // though its stable schema lists the enum. Never relax policy on refusal.
    fn initialize(&mut self) -> Result<Zeroizing<Vec<u8>>> {
        let mut request = self.adapter.initialize_request()?;
        request["params"]["capabilities"] = json!({"experimentalApi":true});
        Ok(line(request)?)
    }

    fn connected(
        read: Box<dyn AsyncRead + Send + Sync + Unpin>,
        write: Box<dyn AsyncWrite + Send + Sync + Unpin>,
        owner: Option<process::Guard>,
    ) -> Self {
        Self {
            read: BufReader::new(read),
            write,
            owner,
            partial: Zeroizing::default(),
            read_limit: MAX_FRAME,
            adapter: Codex::fresh(NonZeroU64::MIN),
            cwd: String::new(),
            model: String::new(),
            provider: "openai".into(),
            fork_parent: None,
            tools: tools::Tools::default(),
            delegate: None,
            compact: None,
            steering: None,
            steered: false,
            operation: None,
            results: Default::default(),
            interrupt: false,
            acknowledged: false,
            message_started: false,
            window: (0, None),
            rate: Default::default(),
            diff: None,
            frames: 0,
            bytes_left: 16 * 1024 * 1024,
        }
    }

    // Enter a closed state before yielding. Cancellation or a short write must
    // never allow a second attempt, including on the same process.
    async fn send(&mut self, bytes: &[u8]) -> Result<()> {
        let phase = std::mem::replace(&mut self.adapter.phase, Phase::Closed);
        if phase == Phase::Closed || self.owner.as_ref().is_some_and(process::Guard::exited) {
            return Err(CodexError::State.into());
        }
        timeout(Duration::from_secs(2), self.write.write_all(bytes)).await??;
        self.adapter.phase = phase;
        Ok(())
    }

    // read_until retains partial bytes in the owner if the caller selects a
    // control operation. Recompute the remaining budget on each poll.
    async fn read(&mut self) -> Result<Value> {
        let budget = self.read_limit - self.partial.len();
        (&mut self.read)
            .take(budget as u64)
            .read_until(b'\n', &mut self.partial)
            .await?;
        let body = self
            .partial
            .strip_suffix(b"\n")
            .ok_or(CodexError::Protocol)?;
        self.frames += 1;
        if self.frames > 65536 {
            return Err(CodexError::Limit.into());
        }
        self.bytes_left = self
            .bytes_left
            .checked_sub(self.partial.len())
            .ok_or(CodexError::Limit)?;
        let frame = yiwocode_protocol::checked_json(body).map_err(CodexError::from)?;
        if self.partial.len() > MAX_FRAME && !self.user_echo(&frame) {
            return Err(CodexError::Limit.into());
        }
        self.partial = Zeroizing::default();
        if let Some(method) = frame.get("method") {
            if !method.as_str().is_some_and(identifier)
                || frame.get("result").is_some()
                || frame.get("error").is_some()
            {
                return Err(CodexError::Protocol.into());
            }
        } else if frame.get("id").is_none()
            || frame.get("result").is_some() == frame.get("error").is_some()
        {
            return Err(CodexError::Protocol.into());
        }
        Ok(frame)
    }

    fn user_echo(&self, frame: &Value) -> bool {
        let p = &frame["params"];
        if self.adapter.phase != Phase::Active
            || frame.get("id").is_some()
            || p["threadId"] != self.adapter.thread
        {
            return false;
        }
        match frame["method"].as_str() {
            Some("item/started" | "item/completed") => {
                p["turnId"] == self.adapter.turn && p["item"]["type"] == "userMessage"
            }
            Some("turn/completed") => {
                p["turn"]["id"] == self.adapter.turn
                    && p["turn"]["items"]
                        .as_array()
                        .is_some_and(|items| items.iter().any(|item| item["type"] == "userMessage"))
            }
            _ => false,
        }
    }

    async fn response(&mut self, id: u64) -> Result<Value> {
        // The new thread ID may only become known after a settings change.
        // Retain just the conflicting IDs within the bounded setup exchange.
        let mut conflicts = Vec::new();
        for _ in 0..128 {
            let mut frame = self.read().await?;
            if frame.get("id").is_none() {
                if matches!(id, 3 | 11) && frame["method"] == "thread/settings/updated" {
                    let params = &frame["params"];
                    let thread = params["threadId"]
                        .as_str()
                        .filter(|s| s.len() <= 128 && identifier(s))
                        .ok_or(CodexError::Protocol)?;
                    if !self.matches_settings(&params["threadSettings"]) {
                        conflicts.push(thread.to_owned());
                    }
                }
                if matches!(
                    frame["method"].as_str(),
                    Some("turn/started" | "turn/completed" | "item/started")
                ) {
                    return Err(CodexError::Protocol.into());
                }
                continue;
            }
            if frame.get("method").is_some() || frame["id"] != id {
                return Err(CodexError::Protocol.into());
            }
            if frame.get("error").is_some() {
                return Err(CodexError::Rejected.into());
            }
            if conflicts
                .iter()
                .any(|s| frame["result"]["thread"]["id"] == s.as_str() || s == &self.adapter.thread)
            {
                return Err(CodexError::Protocol.into());
            }
            return Ok(frame["result"].take());
        }
        Err(CodexError::Limit.into())
    }

    /// Write only, under the caller's authorization fence. A resume failure
    /// cannot fall through to creation. The workspace is already verified.
    pub(crate) async fn open(
        &mut self,
        workspace: &Path,
        model: &str,
        thread: Option<&str>,
    ) -> Result<()> {
        self.open_thread(workspace, model, thread, None).await
    }

    pub(crate) async fn fork(
        &mut self,
        workspace: &Path,
        model: &str,
        parent: &str,
        turn: &str,
    ) -> Result<()> {
        if !identifier(turn) || turn.len() > 128 {
            return Err(CodexError::State.into());
        }
        self.open_thread(workspace, model, Some(parent), Some(turn))
            .await
    }

    async fn open_thread(
        &mut self,
        workspace: &Path,
        model: &str,
        thread: Option<&str>,
        cutoff: Option<&str>,
    ) -> Result<()> {
        let cwd = workspace
            .to_str()
            .filter(|s| safe_label(s))
            .ok_or(CodexError::State)?;
        if self.adapter.phase != Phase::Idle
            || !workspace.is_absolute()
            || workspace.parent().is_none()
            || !valid_model(model)
            || thread.is_some_and(|s| !identifier(s) || s.len() > 128)
        {
            return Err(CodexError::State.into());
        }
        self.cwd = cwd.into();
        self.model = model.into();
        let mut params = json!({"cwd":cwd,"model":model,"modelProvider":self.provider,
            "sandbox":"workspace-write","approvalPolicy":policy(),"approvalsReviewer":"user",
            "config":{"sandbox_workspace_write":{"exclude_tmpdir_env_var":true,"exclude_slash_tmp":true,
                "writable_roots":[],"network_access":false},"web_search":"disabled"}});
        let method = if let Some(id) = thread {
            params["threadId"] = json!(id);
            params["excludeTurns"] = json!(true);
            if let Some(last) = cutoff {
                params["lastTurnId"] = json!(last);
                self.fork_parent = Some(id.into());
                "thread/fork"
            } else {
                self.adapter.thread = id.into();
                "thread/resume"
            }
        } else {
            params["ephemeral"] = json!(self.delegate.is_some());
            if self.delegate.is_some() {
                params["config"]["agents"] = json!({"max_threads":1,"max_depth":1});
            }
            "thread/start"
        };
        self.adapter.phase = Phase::Resuming;
        self.send(&line(json!({"id":3,"method":method,"params":params}))?)
            .await
    }

    /// Each receiver is used for one delivery. A later turn resumes with
    /// the session default. Keep the same provider and sandbox.
    pub(crate) fn select_model(&mut self, model: &str) -> Result<()> {
        if self.adapter.phase != Phase::Ready || !valid_model(model) {
            return Err(CodexError::State.into());
        }
        self.model = model.to_owned();
        Ok(())
    }

    /// Await proof of the exact thread, effective policy, model and directory
    /// outside the authorization fence. Failure leaves this instance closed.
    pub(crate) async fn opened(&mut self) -> Result<String> {
        if self.adapter.phase != Phase::Resuming {
            return Err(CodexError::State.into());
        }
        self.adapter.phase = Phase::Closed;
        let result = timeout(SETUP, self.response(3)).await??;
        let thread = &result["thread"];
        let id = thread["id"]
            .as_str()
            .filter(|s| identifier(s) && s.len() <= 128)
            .ok_or(CodexError::Protocol)?;
        if (!self.adapter.thread.is_empty() && id != self.adapter.thread)
            || self
                .fork_parent
                .as_ref()
                .is_some_and(|parent| id == parent || thread["forkedFromId"] != parent.as_str())
            || thread["status"]["type"] != "idle"
            || thread["ephemeral"] != self.delegate.is_some()
            || thread["cwd"] != self.cwd
            || !self.matches_environment(&thread["environments"])
            || !self.matches_scope(&result, &result["sandbox"])
            || thread["modelProvider"] != self.provider
            || (!thread["model"].is_null() && thread["model"] != self.model)
            || !thread["turns"].as_array().is_some_and(Vec::is_empty)
            || result
                .get("runtimeWorkspaceRoots")
                .is_some_and(|v| v != &json!([self.cwd]))
        {
            return Err(CodexError::Protocol.into());
        }
        let fresh =
            self.adapter.thread.is_empty() && self.fork_parent.is_none() && self.delegate.is_none();
        self.adapter.thread = id.into();
        self.adapter.phase = Phase::Ready;
        if fresh {
            // Codex otherwise drops a new, empty thread when the process
            // closes. A neutral native title materializes it without a turn
            // or disclosing the private platform title to the agent.
            self.send(&line(json!({"id":11,"method":"thread/name/set","params":{"threadId":id,"name":"YiwoCode"}}))?).await?;
            let receipt = timeout(SETUP, self.response(11)).await??;
            if !receipt.as_object().is_some_and(|o| o.is_empty()) {
                return Err(CodexError::Protocol.into());
            }
        }
        Ok(id.into())
    }

    fn matches_environment(&self, selection: &Value) -> bool {
        // The pinned servers may omit the selection. An explicit empty
        // selection means no environment, not an implicit local one.
        selection.is_null()
            || matches!(selection.as_array().map(Vec::as_slice),
            Some([env]) if env["environmentId"] == "local"
                && env["cwd"] == self.cwd
                && env["runtimeWorkspaceRoots"] == json!([self.cwd]))
    }

    fn matches_settings(&self, settings: &Value) -> bool {
        self.matches_environment(&settings["environments"])
            && self.matches_scope(settings, &settings["sandboxPolicy"])
    }

    // A settings notification must not silently switch the target or
    // broaden the workspace policy after the original thread handshake.
    fn matches_scope(&self, settings: &Value, policy_value: &Value) -> bool {
        settings["cwd"] == self.cwd
            && settings["model"] == self.model
            && settings["modelProvider"] == self.provider
            && settings["approvalPolicy"] == policy()
            && settings["approvalsReviewer"] == "user"
            && policy_value["type"] == "workspaceWrite"
            && policy_value["networkAccess"] == false
            && policy_value["excludeSlashTmp"] == true
            && policy_value["excludeTmpdirEnvVar"] == true
            && policy_value["writableRoots"]
                .as_array()
                .is_some_and(|roots| roots.iter().all(|p| p == &self.cwd))
    }

    #[cfg(test)]
    pub(crate) async fn start(&mut self, text: &str, effort: &str) -> Result<()> {
        use crate::infrastructure::coding::{Delivery, Input};
        self.deliver(
            &Delivery::Message(vec![Input::Text(Zeroizing::new(text.into()))]),
            effort,
        )
        .await
    }

    pub(crate) fn pending_feature(&self, key: u64) -> Option<&'static str> {
        self.tools.pending_feature(key)
    }

    /// Consume exactly one native decision under renewed authorization.
    pub(crate) async fn decide(&mut self, key: u64, allow: bool) -> Result<()> {
        if self.adapter.phase != Phase::Active || self.interrupt {
            return Err(CodexError::State.into());
        }
        let frame = self.tools.decision(key, allow)?;
        self.send(&frame).await
    }

    /// Answer only the pending native question. Never start or steer a turn.
    pub(crate) async fn answer(&mut self, key: u64, value: &str) -> Result<()> {
        if self.adapter.phase != Phase::Active || self.interrupt {
            return Err(CodexError::State.into());
        }
        let frame = self.tools.answer(key, value)?;
        self.send(&frame).await
    }

    /// The acknowledgement is insufficient. Continue reading for a terminal
    /// notification for this exact native turn, including after a late stop.
    pub(crate) async fn interrupt(&mut self, turn: &str) -> Result<()> {
        if self.adapter.phase != Phase::Active || self.interrupt || turn != self.adapter.turn {
            return Err(CodexError::State.into());
        }
        self.interrupt = true;
        let frame = line(json!({"id":5,"method":"turn/interrupt","params":{
            "threadId":self.adapter.thread,"turnId":turn
        }}))?;
        self.send(&frame).await
    }

    /// Cancellation-safe while waiting for the next frame. The turn supervisor
    /// owns inactivity, pending approval and interruption deadlines.
    pub(crate) async fn next(&mut self) -> Result<Event> {
        if let Some(event) = self.results.pop_front() {
            return Ok(event);
        }
        if !matches!(self.adapter.phase, Phase::Starting | Phase::Active) {
            return Err(CodexError::State.into());
        }
        loop {
            let (stage, event) = match self.read().await {
                Ok(frame) => (failure_stage(&frame), self.event(frame)),
                Err(e) => ("native stream unavailable", Err(e)),
            };
            match event {
                Ok(None) => continue,
                Ok(Some(event)) => return Ok(event),
                Err(e) => {
                    self.adapter.close();
                    diagnostic(match &e {
                        Error::NoRefusal => "unsupported native approval options",
                        Error::Protocol(CodexError::Json(_)) => "invalid native JSON",
                        Error::Protocol(CodexError::Limit) => "native event limit exceeded",
                        _ => stage,
                    });
                    return Err(e);
                }
            }
        }
    }

    /// A model capacity, never the thread total or a guess at occupancy.
    pub(crate) fn window(&self) -> Option<(u16, Option<u64>)> {
        (self.delegate.is_none() && self.adapter.phase == Phase::Active && self.window.0 > 0)
            .then_some(self.window)
    }

    pub(crate) fn live_usage(&self) -> Vec<crate::domain::display::Item> {
        if !matches!(self.window(), Some((1..=1023, _))) {
            return Vec::new();
        }
        let mut items = self.adapter.thread_usage().to_vec();
        self.rate
            .append(&mut items, crate::domain::display::Scope::Binding);
        items
    }

    fn event(&mut self, frame: Value) -> Result<Option<Event>> {
        let p = &frame["params"];
        let Some(method) = frame["method"].as_str() else {
            if frame["id"] == 12 {
                return self.steer_reply(&frame);
            }
            if frame["id"] == 5 && self.interrupt && !self.acknowledged {
                self.acknowledged = true;
                return Ok(None);
            }
            if frame["id"] != 4 || self.adapter.phase != Phase::Starting || self.adapter.responded {
                return Err(CodexError::Protocol.into());
            }
            if let Some(error) = frame.get("error") {
                if self.adapter.started || !error["code"].is_i64() || !error["message"].is_string()
                {
                    return Err(CodexError::Protocol.into());
                }
                if self.operation.is_some() {
                    return self
                        .operation_refused(error["code"].as_i64().ok_or(CodexError::Protocol)?)
                        .map(Some);
                }
                self.adapter.close();
                return Ok(Some(Event::Failed));
            }
            if self.operation.is_some() {
                return self.operation_result(&frame["result"]).map(Some);
            }
            if self.compact.is_some() {
                // The compact reply carries no turn ID. Pair the single
                // outstanding request with this idle thread's native start.
                if !frame["result"].as_object().is_some_and(|o| o.is_empty()) {
                    return Err(CodexError::Protocol.into());
                }
                self.adapter.responded = true;
                if self.adapter.started {
                    self.adapter.phase = Phase::Active;
                    return Ok(Some(Event::Started(self.adapter.turn.clone())));
                }
                return Ok(None);
            }
            return self.begin(&frame["result"]["turn"], true);
        };
        if let Some(id) = frame.get("id") {
            if self.compact.is_some()
                || self.adapter.phase != Phase::Active
                || p["threadId"] != self.adapter.thread
                || p["turnId"] != self.adapter.turn
            {
                return Err(CodexError::Protocol.into());
            }
            return Ok(Some(self.tools.request(
                method,
                id,
                p,
                &self.cwd,
                &mut self.adapter,
            )?));
        }
        if p["threadId"] != self.adapter.thread {
            if let Some(delegate) = &mut self.delegate {
                delegate.observe(method, p)?;
            }
            return Ok(None);
        }
        if method == "thread/settings/updated" {
            if !self.matches_settings(&p["threadSettings"]) {
                return Err(CodexError::Protocol.into());
            }
            return Ok(None);
        }
        if method == "model/rerouted" {
            return Err(CodexError::Unsupported.into());
        }
        if self.operation.is_some()
            && matches!(
                method,
                "turn/started" | "turn/completed" | "item/agentMessage/delta"
            )
            || self.operation.is_some()
                && matches!(method, "item/started" | "item/completed")
                && !self.tools.handles(method, p)?
        {
            return self.review_event(method, p);
        }
        if method == "turn/started" {
            return self.begin(&p["turn"], false);
        }
        if method == "serverRequest/resolved" {
            return Ok(Some(self.tools.resolved(&p["requestId"])?));
        }
        if method == "error"
            && self.compact.is_some()
            && p["turnId"] == self.adapter.turn
            && p["willRetry"] != true
        {
            self.compact = Some(Compaction::Failed);
        }
        if method == "turn/completed"
            && p["turn"]["status"] == "completed"
            && (self.tools.pending()
                || self
                    .compact
                    .as_ref()
                    .is_some_and(|c| !matches!(c, Compaction::Completed)))
        {
            return Err(CodexError::Protocol.into());
        }
        match method {
            "thread/tokenUsage/updated" => {
                if self.adapter.phase == Phase::Active && p["turnId"] == self.adapter.turn {
                    let usage = &p["tokenUsage"];
                    let previous = self.adapter.thread_usage().to_vec();
                    let limit = if self.adapter.update_usage(usage).is_ok() {
                        usage["modelContextWindow"]
                            .as_u64()
                            .filter(|n| (1..=crate::domain::display::MAX).contains(n))
                    } else {
                        // A malformed optional reading invalidates the previous snapshot.
                        self.adapter.usage.clear();
                        None
                    };
                    let changed = previous != self.adapter.thread_usage();
                    if changed {
                        let output = (!self.adapter.thread_usage().is_empty())
                            .then(|| usage["total"]["outputTokens"].as_u64())
                            .flatten();
                        self.rate.observe(output, std::time::Instant::now());
                    }
                    // Reserve the last serial for a full clear.
                    let (revision, capacity) = self.window;
                    if (limit != capacity || changed) && revision < 1024 {
                        self.window = (revision + 1, if revision == 1023 { None } else { limit });
                    }
                }
                return Ok(None);
            }
            "item/started"
            | "item/completed"
            | "item/agentMessage/delta"
            | "item/commandExecution/outputDelta"
            | "item/commandExecution/terminalInteraction"
            | "item/fileChange/outputDelta"
            | "item/fileChange/patchUpdated"
            | "turn/plan/updated"
            | "turn/diff/updated" => {
                if self.adapter.phase != Phase::Active || p["turnId"] != self.adapter.turn {
                    return Err(CodexError::Protocol.into());
                }
                if let Some(compact) = &mut self.compact {
                    compact.item(method, p, &mut self.adapter)?;
                    return Ok(None);
                }
                if p["item"]["type"] == "collabAgentToolCall" {
                    return self.delegate.as_mut().ok_or(CodexError::Protocol)?.call(
                        &mut self.adapter,
                        method,
                        &p["item"],
                        &self.model,
                    );
                }
                if method == "turn/plan/updated" {
                    return Ok(Some(self.tools.plan(p)?));
                }
                if method == "turn/diff/updated" {
                    // Turn diffs are complete snapshots. Repeated notifications
                    // for the same contents do not represent a second edit.
                    let text = p["diff"].as_str().ok_or(CodexError::Protocol)?;
                    let digest: [u8; 32] = Sha256::digest(text).into();
                    let revision = match self.diff {
                        Some((_, previous)) if previous == digest => return Ok(None),
                        Some((n, _)) => n.checked_add(1).ok_or(CodexError::Limit)?,
                        None => 1,
                    };
                    self.diff = Some((revision, digest));
                    return Ok(Some(Event::Diff {
                        revision,
                        text: text.into(),
                    }));
                }
                if self.tools.handles(method, p)? {
                    return self.tools.update(
                        &mut self.adapter,
                        method,
                        p,
                        self.interrupt,
                        &self.cwd,
                    );
                }
                if p["item"]["type"] == "agentMessage"
                    && p["item"]["delivery"] == "async"
                    && !p["item"]["questions"].is_null()
                {
                    let started = self.adapter.async_question(method, p)?;
                    return Ok(started.then_some(Event::UnsupportedQuestion));
                }
            }
            "turn/completed" => {}
            _ => return Ok(None),
        }
        let totals = if method == "turn/completed" && self.delegate.is_none() {
            crate::infrastructure::coding::NativeTotals::codex(self.adapter.thread_usage())
        } else {
            None
        };
        if method == "turn/completed" && self.steering.is_some() {
            return Err(CodexError::Protocol.into());
        }
        let event = self.adapter.notify(method, p)?;
        if method == "item/completed"
            && p["item"]["type"] == "userMessage"
            && !p["item"]["clientId"].is_null()
        {
            return self.steer_echo(&p["item"]);
        }
        if p["item"]["type"] == "reasoning" {
            use crate::domain::display::thinking::Signal;
            match method {
                "item/started" => return Ok(Some(Event::Thinking(Signal::Start))),
                "item/completed" => return Ok(Some(Event::Thinking(Signal::End))),
                _ => (),
            }
        }
        Ok(match event {
            // The platform has one assistant item per turn. Keep native
            // commentary and final answers separate in the persisted text.
            Some(CodexEvent::Stream(StreamEvent::MessageStarted))
                if std::mem::replace(&mut self.message_started, true) =>
            {
                let separator = "\n\n";
                self.adapter.remaining = self
                    .adapter
                    .remaining
                    .checked_sub(separator.len())
                    .ok_or(CodexError::Limit)?;
                Some(Event::Text(separator.into()))
            }
            Some(CodexEvent::Stream(StreamEvent::Text(s))) => Some(Event::Text(s)),
            Some(CodexEvent::Stream(StreamEvent::TurnCompleted))
                if self.delegate.as_ref().is_some_and(|d| !d.completed) =>
            {
                Some(Event::Failed)
            }
            Some(CodexEvent::Stream(StreamEvent::TurnCompleted)) => Some(Event::Completed(totals)),
            Some(CodexEvent::Stream(StreamEvent::TurnFailed)) => Some(Event::Failed),
            Some(CodexEvent::Stream(StreamEvent::TurnInterrupted)) => Some(Event::Interrupted),
            _ => None,
        })
    }

    fn begin(&mut self, turn: &Value, response: bool) -> Result<Option<Event>> {
        if !turn["id"].as_str().is_some_and(|id| id.len() <= 128) {
            return Err(CodexError::Protocol.into());
        }
        Ok(self
            .adapter
            .begin(turn, response)?
            .map(|_| Event::Started(self.adapter.turn.clone())))
    }
}

impl Compaction {
    fn item(&mut self, method: &str, p: &Value, adapter: &mut Codex) -> Result<()> {
        let item = &p["item"];
        let id = item["id"]
            .as_str()
            .filter(|s| identifier(s))
            .ok_or(CodexError::Protocol)?;
        if item["type"] != "contextCompaction" {
            return Err(CodexError::Protocol.into());
        }
        match (method, &*self) {
            ("item/started", Self::Waiting) if p["startedAtMs"].is_i64() => {
                *self = Self::Running(id.into());
            }
            ("item/completed", Self::Running(started))
                if id == started && p["completedAtMs"].is_i64() =>
            {
                // Let normal terminal snapshot reconciliation check this exact
                // native item without adding commands to the replay adapter.
                let bytes = Zeroizing::new(serde_json::to_vec(item).map_err(CodexError::Encode)?);
                adapter
                    .completed
                    .push(Some(Zeroizing::new(Sha256::digest(&*bytes).into())));
                *self = Self::Completed;
            }
            _ => return Err(CodexError::Protocol.into()),
        }
        Ok(())
    }
}
