//! Publish only the native facts correlated to this owner and generation.
use super::{
    Event, ProjectResult, Running, Sqlite, Transaction, interactions, one, playback::Context,
};
use crate::application::stream::StreamEvent;
use crate::infrastructure::coding::{ChildStage, ToolStage};
use serde_json::json;

impl Running {
    pub(super) async fn record(
        &mut self,
        tx: &mut Transaction<'_, Sqlite>,
        now: i64,
        event: Event,
    ) -> ProjectResult<Option<bool>> {
        let sid = self.job.session.encode();
        let command = &self.job.command;
        let mut cx = Context::coding(&sid, &self.target.turn, command, now);
        cx.live_input = self.live_input;
        cx.permission_denied = matches!(&self.process, super::Live::Pi(peer) if peer.denied);
        if let super::Live::Rpi(peer) = &self.process {
            cx.permission_denied = peer.denied;
        }
        if let super::Live::Pi(peer) = &self.process {
            cx.pi_limit = peer.limit_failure;
        }
        if (matches!(self.process, super::Live::Pi(_) | super::Live::Codex(_))
            || matches!(&self.process,super::Live::Rpi(peer) if peer.correlated()))
            && !self.target.compact
            && !self.target.subagent
            && self.target.output.is_none()
        {
            cx.correlated = true;
            cx.steer = true;
        }
        if let super::Live::Acp(peer) = &self.process {
            cx.permission_denied = peer.denied();
        }
        if let super::Live::Grok(peer) = &self.process {
            cx.permission_denied = peer.denied;
        }
        if let super::Live::Agy(peer) = &self.process {
            cx.permission_denied = peer.denied();
        }
        if !matches!(event, Event::Thinking(_)) {
            self.thinking.transition();
        }
        let stream = match event {
            Event::Started(id) if self.native.is_none() => {
                let recorded = sqlx::query(
                    "INSERT INTO coding_turns(command_id,native_turn)
                   SELECT ?,? WHERE NOT EXISTS(SELECT 1 FROM coding_turns WHERE native_turn=?)",
                )
                .bind(command)
                .bind(&id)
                .bind(&id)
                .execute(&mut **tx)
                .await?
                .rows_affected();
                if recorded != 1 {
                    return Ok(None);
                }
                self.native = Some(id);
                StreamEvent::TurnStarted
            }
            Event::Failed => StreamEvent::TurnFailed,
            _ if self.native.is_none() => return Ok(None),
            Event::Started(_) => return Ok(None),
            Event::Consumed(key, mode) => {
                if self.live_input >= 64
                    || key.generation != self.lease.generation
                    || key.turn != self.target.turn
                    || !matches!(
                        self.process,
                        super::Live::Pi(_) | super::Live::Rpi(_) | super::Live::Codex(_)
                    )
                {
                    return Ok(None);
                }
                if self.text {
                    cx.project(tx, StreamEvent::MessageCompleted, vec![])
                        .await?;
                    self.text = false;
                }
                let Some((source, text)) = super::pi::consume(
                    tx,
                    &self.job.command,
                    &key,
                    mode,
                    &self.target.namespace,
                    now,
                )
                .await?
                else {
                    return Ok(None);
                };
                self.live_input += 1;
                let mut cx = Context::coding(&sid, &self.target.turn, &source, now);
                cx.live_input = self.live_input;
                cx.message(tx, "user", Some(&text)).await?;
                return Ok(Some(false));
            }
            Event::ChildRequest if self.stopping.is_some() => return Ok(Some(false)),
            Event::ChildRequest => return Ok(None),
            Event::Child(stage) => {
                if !self.target.subagent || self.native.is_none() {
                    return Ok(None);
                }
                // A single authorized Pi child maps to a turn-local identity.
                // The receiver's session and parent entry IDs stay on the host.
                match stage {
                    ChildStage::Spawned => StreamEvent::ChildSpawned,
                    ChildStage::Completed => StreamEvent::ChildCompleted,
                    ChildStage::Interrupted => StreamEvent::ChildInterrupted,
                    ChildStage::Failed => {
                        cx.append(tx, "agent.completed", None, json!({"agentId":format!("{}-agent",self.target.turn),"state":"failed"}),false).await?;
                        return Ok(Some(false));
                    }
                }
            }
            Event::Thinking(signal) => {
                if self.stopping.is_none() {
                    if self.thinking.opens_block(&signal) {
                        let after = sqlx::query_scalar::<_, i64>(
                            "SELECT last_seq FROM sessions WHERE session_id=?",
                        )
                        .bind(&sid)
                        .fetch_one(&mut **tx)
                        .await?;
                        self.thinking.mark_block(after);
                    }
                    self.thinking.apply(signal);
                }
                return Ok(Some(false));
            }
            Event::Text(text) => {
                if !self.text {
                    cx.project(tx, StreamEvent::MessageStarted, vec![]).await?;
                    self.text = true;
                }
                StreamEvent::Text(text)
            }
            Event::Diff { revision, text } => {
                let id = format!("{}-diff-{revision}", self.target.turn);
                cx.append(
                    tx,
                    "tool.started",
                    Some(&id),
                    json!({"name":format!("Diff {revision}")}),
                    false,
                )
                .await?;
                if !text.is_empty() {
                    cx.append(tx, "tool.delta", Some(&id), json!({"text":text}), false)
                        .await?;
                }
                cx.append(tx, "tool.completed", Some(&id), json!({}), false)
                    .await?;
                return Ok(Some(false));
            }
            Event::Tool {
                ordinal,
                stage,
                text,
            } => {
                // Keep the detail and its boundary in the same authorized
                // transaction. Parallel native items have distinct platform IDs.
                let id = format!("{}-tool-{ordinal}", self.target.turn);
                let name = match stage {
                    ToolStage::Started(name)
                    | ToolStage::Snapshot(name)
                    | ToolStage::FailedSnapshot(name) => Some(name),
                    ToolStage::ModelRetry => Some("Claude Code"),
                    _ => None,
                };
                if let Some(name) = name {
                    cx.append(tx, "tool.started", Some(&id), json!({"name":name}), false)
                        .await?;
                }
                if !text.is_empty() {
                    cx.append(tx, "tool.delta", Some(&id), json!({"text":text}), false)
                        .await?;
                }
                let (kind, payload) = match stage {
                    ToolStage::Reported(path) => (
                        "tool.completed",
                        json!({"fileEvidence":[{"path":path,"evidence":["toolReport"]}]}),
                    ),
                    ToolStage::Completed(Some(code)) => {
                        ("tool.completed", json!({"exitCode":code}))
                    }
                    ToolStage::ModelRetry => ("tool.completed", json!({"notice":"modelRetry"})),
                    ToolStage::Completed(None) | ToolStage::Snapshot(_) => {
                        ("tool.completed", json!({}))
                    }
                    ToolStage::Failed | ToolStage::FailedSnapshot(_) => ("tool.failed", json!({})),
                    ToolStage::Started(_) | ToolStage::Output => return Ok(Some(false)),
                };
                cx.append(tx, kind, Some(&id), payload, false).await?;
                return Ok(Some(false));
            }
            Event::UnsupportedQuestion => {
                return Ok(self.stopping.is_some().then_some(false));
            }
            Event::Question {
                key,
                format,
                detail,
                count,
                timeout,
            } => {
                if self.stopping.is_some() {
                    return Ok(Some(false));
                }
                if self.decision.is_some() {
                    return Ok(None);
                }
                let request: String = sqlx::query_scalar(
                    "INSERT INTO interaction_requests(request_id,command_id,generation,kind,state)
                    VALUES(lower(hex(randomblob(16))),?,?,'input','pending') RETURNING request_id",
                )
                .bind(command)
                .bind(self.lease.generation)
                .fetch_one(&mut **tx)
                .await?;
                // Store whole seconds rounded down. The receiver also checks
                // its monotonic deadline at the actual write boundary.
                let deadline = now.saturating_add(timeout.as_secs() as i64);
                sqlx::query("INSERT INTO coding_inputs(request_id,detail,question_count,expires_at) VALUES(?,?,?,?)")
                    .bind(&request).bind(detail).bind(count).bind(deadline).execute(&mut **tx).await?;
                if let Some(format) = format {
                    one(
                        sqlx::query("INSERT INTO input_formats(request_id,format) VALUES(?,?)")
                            .bind(&request)
                            .bind(json!(format).to_string())
                            .execute(&mut **tx)
                            .await?
                            .rows_affected(),
                    )?;
                }
                one(sqlx::query(
                    "UPDATE turns SET state='waiting_input' WHERE command_id=? AND state='running'",
                )
                .bind(command)
                .execute(&mut **tx)
                .await?
                .rows_affected())?;
                cx.append(
                    tx,
                    "input.requested",
                    None,
                    json!({"promptId":request}),
                    false,
                )
                .await?;
                self.decision = Some((key, false));
                return Ok(Some(false));
            }
            Event::Approval {
                key,
                detail,
                allow,
                optional,
            } => {
                if self.stopping.is_some() {
                    return Ok(Some(false));
                }
                if self.decision.is_some() || !(1..=16384).contains(&detail.chars().count()) {
                    return Ok(None);
                }
                let request:String=sqlx::query_scalar("INSERT INTO interaction_requests(request_id,command_id,generation,kind,state)
                    VALUES(lower(hex(randomblob(16))),?,?,'approval','pending') RETURNING request_id")
                    .bind(command).bind(self.lease.generation).fetch_one(&mut **tx).await?;
                let deadline = super::super::super::settings::current(tx)
                    .await?
                    .approval_deadline(now);
                sqlx::query("INSERT INTO coding_approvals(request_id,detail,allow_once,expires_at) VALUES(?,?,?,?)")
                    .bind(&request).bind(detail).bind(allow).bind(deadline).execute(&mut **tx).await?;
                if allow
                    && let Some(fingerprint) = optional
                        .as_ref()
                        .and_then(|op| self.target.action_fingerprint(op))
                {
                    one(sqlx::query(
                        "INSERT INTO optional_actions(request_id,fingerprint) VALUES(?,?)",
                    )
                    .bind(&request)
                    .bind(fingerprint.as_slice())
                    .execute(&mut **tx)
                    .await?
                    .rows_affected())?;
                }
                if allow && let Some(path) = self.optional_read(key) {
                    one(
                        sqlx::query("INSERT INTO optional_reads(request_id,path) VALUES(?,?)")
                            .bind(&request)
                            .bind(path)
                            .execute(&mut **tx)
                            .await?
                            .rows_affected(),
                    )?;
                }
                one(sqlx::query("UPDATE turns SET state='waiting_approval' WHERE command_id=? AND state='running'")
                    .bind(command).execute(&mut **tx).await?.rows_affected())?;
                cx.append(
                    tx,
                    "approval.requested",
                    None,
                    json!({"promptId":request,"allowOnce":allow}),
                    false,
                )
                .await?;
                self.decision = Some((key, false));
                return Ok(Some(false));
            }
            Event::Resolved(key) if self.permitted_tool == Some(key) => {
                self.permitted_tool = None;
                return Ok(Some(false));
            }
            // The adapter has matched this withdrawal to a native ticket.
            // A late request during stop never created a platform decision.
            Event::Resolved(key)
                if self.stopping.is_some()
                    && self.decision.is_none_or(|(expected, _)| key != expected) =>
            {
                return Ok(Some(false));
            }
            Event::Resolved(key) => {
                let Some((expected, sent)) = self.decision.take() else {
                    return Ok(None);
                };
                if key != expected {
                    return Ok(None);
                }
                if sent {
                    interactions::confirm(tx, command).await?;
                } else {
                    interactions::invalidate(tx, command, now).await?;
                }
                sqlx::query("UPDATE turns SET state='running' WHERE command_id=? AND state IN ('waiting_approval','waiting_input')")
                    .bind(command).execute(&mut **tx).await?;
                return Ok(Some(false));
            }
            Event::Completed(totals) => {
                if let super::Live::Grok(peer) = &self.process
                    && !super::grok::finish(tx, command, peer).await?
                {
                    return Ok(None);
                }
                if self.stopping.is_none() {
                    if let super::Live::Codex(peer) = &self.process
                        && let Some((model, effort)) = peer.model_change()
                    {
                        one(sqlx::query("INSERT INTO codex_settings(command_id,binding_id,revision,model,effort)
                            SELECT command_id,binding_id,revision,?,? FROM commands WHERE command_id=?")
                            .bind(model).bind(effort).bind(command).execute(&mut **tx).await?.rows_affected())?;
                    }
                    if let super::Live::Claude(peer) = &self.process
                        && let Some(uuid) = &peer.checkpoint
                    {
                        sqlx::query(
                            "INSERT INTO claude_checkpoints(command_id,message_uuid,file_restore,verified_read) VALUES(?,?,?,?)",
                        )
                        .bind(command)
                        .bind(uuid)
                        .bind(peer.restore_point())
                        .bind(peer.verified_read.as_deref())
                        .execute(&mut **tx)
                        .await?;
                    }
                    cx.native_usage = totals;
                }
                StreamEvent::TurnCompleted
            }
            Event::Interrupted => StreamEvent::TurnInterrupted,
        };
        if matches!(
            stream,
            StreamEvent::TurnCompleted | StreamEvent::TurnInterrupted | StreamEvent::TurnFailed
        ) {
            let receipt = match &self.process {
                super::Live::Pi(peer) => Some((peer.history.as_ref(), peer.removed())),
                super::Live::Rpi(peer) => Some((peer.history.as_ref(), peer.removed())),
                _ => None,
            };
            if let Some((history, removed)) = receipt {
                super::pi::finish(
                    tx,
                    command,
                    history,
                    removed,
                    matches!(stream, StreamEvent::TurnCompleted),
                    now,
                )
                .await?;
            }
            interactions::invalidate(tx, command, now).await?;
            if self.text {
                cx.project(tx, StreamEvent::MessageCompleted, vec![])
                    .await?;
            }
        }
        cx.project(tx, stream, vec![]).await.map(Some)
    }
}
