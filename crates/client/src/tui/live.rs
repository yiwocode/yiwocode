//! Refresh a bounded, authorized projection atomically. Activity lines are
//! descriptive. Only the validated snapshot controls writes and revision.
mod coding;

use super::{Desk, Error, Frame, Key, Panel, Prompts, Wire, navigation::command_id};
use super::{
    actions::{Actions, Pending},
    history::Settings,
};
use crate::connections::{Position, RoomScope};
use crate::presentation::text as tr;
use crate::profiles::{Overrides, Parameters};
use crate::turns::{
    Control, Intent, Lookup,
    reconcile::{Evidence, Frozen, evidence},
};
use crossterm::event::{Event, KeyModifiers};
use serde_json::Value;
use std::time::{Duration, Instant};
use yiwocode_protocol::events::{
    Replay, activity_attribution,
    snapshot::{Attribution, Snapshot},
};

enum Refresh {
    Poll,
    Check,
    // Required for writes, protected reads and other operations whose
    // caller must never proceed with a stale projection.
    Required,
}

pub(super) struct Room {
    pub(super) commit: super::git::CommitDraft,
    replay: Replay,
    invalidated: bool,
    coding: coding::Editor,
    readings: super::readings::Panel,
    title: String,
    activity: Activity,
    tools: Option<Settings>,
    editing: bool,
    pub(super) offline: bool,
    pub(super) drain_input: bool,
    inputs: Option<super::inputs::Inputs>,
    transfer: Option<super::handoff::Panel>,
    actions: Option<Actions>,
    position: Position,
    notice: String,
    recovery_notice: Option<String>,
    draft: String,
    settings: Overrides,
    preview: Option<Parameters>,
    next: Instant,
}

fn source(origin: Option<&Attribution>) -> String {
    let actor = origin
        .and_then(|o| o.actor.as_ref())
        .map(|a| format!("{}/{}", a.actor_id.as_str(), a.client_kind.as_str()));
    let profile = origin
        .and_then(|o| o.execution.as_ref())
        .map(|e| format!("{}@{}", e.profile_id.as_str(), e.profile_revision));
    format!(
        "{}  {}",
        actor.as_deref().unwrap_or("restricted"),
        profile.as_deref().unwrap_or("restricted")
    )
}

#[derive(Default, PartialEq)]
struct Activity {
    rows: Vec<String>,
    history: coding::history::History,
    decisions: bool,
    evidence: Vec<Evidence>,
}

fn activity(events: &[Value]) -> Result<Activity, Error> {
    let mut activity = Activity {
        evidence: evidence(events),
        ..Activity::default()
    };
    for event in events {
        let seq = event["seq"].as_u64().ok_or(Error::Protocol)?;
        let time =
            crate::presentation::event_time(event["timestamp"].as_str().ok_or(Error::Protocol)?)?;
        let kind = event["type"].as_str().ok_or(Error::Protocol)?;
        let body = &event["payload"];
        let detail = match kind {
            "turn.completed" | "turn.accepted" | "queue.added" | "queue.updated"
            | "queue.cancelled" | "approval.resolved" | "input.resolved" => {
                let origin = activity_attribution(event).map_err(|_| Error::Protocol)?;
                let mut label = source(origin.as_ref());
                if let Some(exec) = origin.as_ref().and_then(|o| o.execution.as_ref()) {
                    label.push_str("  ");
                    label.push_str(exec.binding_id.as_str());
                    if kind == "turn.completed"
                        && let Some(turn) = event["turnId"].as_str()
                        && let Some(usage) = crate::display::historical_usage(
                            &body["usage"],
                            exec.binding_id.as_str(),
                            turn,
                        )
                    {
                        label.push_str("  ");
                        label.push_str(&usage);
                    }
                }
                activity.decisions |= matches!(kind, "approval.resolved" | "input.resolved");
                activity.rows.push(format!("#{seq} {kind} {label}  {time}"));
                continue;
            }
            "tool.started" => body["name"].as_str().ok_or(Error::Protocol)?,
            "tool.delta" => body["text"].as_str().ok_or(Error::Protocol)?,
            "agent.spawned" => body["agentId"].as_str().ok_or(Error::Protocol)?,
            "agent.completed" => body["state"].as_str().ok_or(Error::Protocol)?,
            "turn.interrupted" | "turn.failed" | "turn.cancelling" | "tool.completed"
            | "tool.failed" | "dispatch.unknown" => "",
            _ => continue,
        };
        let mut lines = detail.split('\n');
        activity.rows.push(format!(
            "#{seq} {kind} {}  {time}",
            lines.next().unwrap_or_default()
        ));
        activity.rows.extend(lines.take(256).map(str::to_owned));
    }
    Ok(activity)
}

impl Room {
    pub(super) fn can_switch(&self) -> bool {
        !self.editing
            && !self.readings.open
            && self.transfer.is_none()
            && self.inputs.is_none()
            && self.actions.is_none()
            && self.tools.is_none()
    }

    pub(super) fn can_review_files(&self) -> bool {
        !self.replay.snapshot().shared
            && (!self.editing || self.coding.menu())
            && !self.readings.open
            && self.tools.is_none()
            && self.transfer.is_none()
            && self.inputs.is_none()
            && self.actions.as_ref().is_none_or(Actions::reviewing_unknown)
    }
    pub(super) fn reviewing_decision(&self) -> bool {
        self.transfer.is_some()
            || self.coding.reviewing()
            || self.coding.working()
            || self.composer_open()
    }

    pub(super) fn conversation(&self) -> bool {
        coding::transcript(self.snapshot())
    }

    pub(super) fn coding(&self) -> bool {
        coding::enabled(self.snapshot())
    }

    pub(super) fn snapshot(&self) -> &Snapshot {
        self.replay.snapshot()
    }

    pub(super) fn id(&self) -> &str {
        self.replay.snapshot().session_id.as_str()
    }
    pub(super) fn resume(&mut self, draft: &str, mut position: Position) {
        let current = self.scope();
        if position.scope.as_ref() != Some(&current) {
            if !self.read_only()
                && self.coding()
                && position.scope.as_ref().is_some_and(|prior| {
                    prior.epoch == current.epoch
                        && prior.draft_reset == current.draft_reset
                        && prior.session == current.session
                        && prior.binding != current.binding
                        && prior.host == current.host
                        && prior.root == current.root
                        && matches!(
                            (prior.profile.as_str(), current.profile.as_str()),
                            ("rpi" | "claude", "rpi" | "claude")
                        )
                })
            {
                self.hold_unsent(draft, &position);
            }
            return;
        }
        if self.restrict_drafts() {
            position.restrict();
            self.position = position;
            return;
        }
        self.position = position;
        self.draft = draft.to_owned();
        self.check_submission();
        self.check_work();
    }

    // A handoff never populates the new editor or reuses file selections.
    fn hold_unsent(&mut self, draft: &str, old: &Position) {
        if self.recovery_notice.is_none() {
            self.notice.clear();
        }
        let scope = self.scope();
        let (text, saved) = old.recoverable_text(draft);
        let saved = std::iter::once(text)
            .chain(saved)
            .filter(|s| !s.is_empty())
            .map(|s| (s, Default::default()))
            .collect::<std::collections::VecDeque<_>>();
        if !saved.is_empty() {
            self.position.drafts = Some(Box::new(crate::connections::SessionDrafts {
                epoch: scope.epoch,
                binding: scope.binding,
                submitted: None,
                saved,
            }));
        }
    }

    fn scope(&self) -> RoomScope {
        let state = self.snapshot();
        let b = &state.binding;
        RoomScope {
            draft_reset: state.draft_reset,
            epoch: state.epoch.as_str().into(),
            session: self.id().into(),
            binding: b.binding_id.as_str().into(),
            profile: b.profile_id.as_str().into(),
            revision: b.profile_revision,
            host: b.host.as_ref().map(|s| s.as_str().into()),
            root: b.root.as_ref().map(|s| s.as_str().into()),
            model: b.model.as_ref().map(|s| s.as_str().into()),
            effort: b.effort.as_ref().map(|s| s.as_str().into()),
        }
    }

    pub(super) fn save(&mut self, session: &mut crate::connections::Session<'_>) {
        let state = self.snapshot();
        let through = state.through_seq;
        self.position.scope = Some(self.scope());
        if self.restrict_drafts() {
            self.position.restrict();
            self.draft.clear();
            session.restrict_session(self.id());
            session.position(self.id()).clone_from(&self.position);
            session.observe(self.id(), through);
            return;
        }
        session.view("", self.id()).draft.clone_from(&self.draft);
        session.position(self.id()).clone_from(&self.position);
        if let Some(reading) = &self.position.reading {
            session.observe(self.id(), reading.through);
        } else if !self.position.expanded {
            session.observe(self.id(), through);
        }
    }

    pub(super) fn worktree_changed(&mut self) {
        self.notice = tr(
            "Worktree changed or unavailable. Open Tab → Worktrees to choose again.",
            "工作树已变更或不可用。请从 Tab → 工作树重新选择。",
        )
        .into();
    }

    pub(super) fn navigation_error(&mut self, error: Error) {
        self.notice = ui_format!(
            "Cannot open. Check access. {}",
            "无法打开，请核对权限。{}",
            error.localized()
        );
    }

    pub(super) fn caught_up(&self) -> bool {
        self.position.reading.is_none() && !self.position.expanded
    }

    pub(super) fn file_position(&mut self) -> &mut Option<(crate::review::Query, usize, usize)> {
        &mut self.position.file_review
    }

    pub(super) fn has_reference(&self, path: &str) -> bool {
        self.position
            .context
            .items
            .iter()
            .any(|item| !item.device() && item.path == path)
    }

    pub(super) fn quote_context(&mut self) -> &mut crate::inputs::composer::Context {
        &mut self.position.context
    }

    pub(super) fn review_position(&mut self) -> &mut Option<(crate::review::Query, usize, usize)> {
        &mut self.position.review
    }

    pub(super) async fn open(wire: &Wire, token: &str, id: &str) -> Result<Box<Self>, Error> {
        let (replay, view) = wire.live_snapshot(token, id).await?;
        let mut readings = super::readings::Panel::default();
        readings.replace(view, true);
        let state = replay.snapshot();
        let mut room = Box::new(Self {
            commit: Default::default(),
            title: if coding::transcript(state) {
                wire.room_title(
                    token,
                    id,
                    state.binding.root.as_ref().map(|root| root.as_str()),
                    state.state.as_str(),
                )
                .await?
            } else {
                String::new()
            },
            activity: Self::recent(wire, token, state, Default::default()).await?,
            editing: coding::enabled(state),
            offline: false,
            drain_input: false,
            replay,
            invalidated: false,
            readings,
            tools: None,
            inputs: None,
            transfer: None,
            actions: None,
            position: Position::default(),
            coding: coding::Editor::default(),
            notice: String::new(),
            recovery_notice: None,
            draft: String::new(),
            settings: Overrides::default(),
            preview: None,
            next: Instant::now(),
        });
        room.discover(wire, token);
        room.schedule();
        Ok(room)
    }

    async fn recent(
        wire: &Wire,
        token: &str,
        state: &Snapshot,
        history: coding::history::History,
    ) -> Result<Activity, Error> {
        if coding::transcript(state) {
            return Ok(Activity {
                history: history.update(wire, token, state).await?,
                ..Activity::default()
            });
        }
        activity(&wire.event_window(token, state, true).await?)
    }

    fn schedule(&mut self) {
        self.next = Instant::now()
            + Duration::from_millis(if self.replay.snapshot().active_turn.is_some() {
                110
            } else {
                600
            });
    }

    async fn refresh(&mut self, wire: &Wire, token: &str, mode: Refresh) -> Result<bool, Error> {
        let editable = !matches!(mode, Refresh::Required);
        let (replay, view) = match wire.live_snapshot(token, self.id()).await {
            Err(error) if editable && self.lose_connection(&error) => {
                return Ok(true);
            }
            result => result?,
        };
        let force = !matches!(mode, Refresh::Poll) || self.offline;
        let previous = self.replay.snapshot();
        let state = replay.snapshot();
        if previous.draft_reset != state.draft_reset {
            // A regrant cannot authorize an editor opened before the loss.
            return Err(Error::Denied);
        }
        // A command revision conflict alone says nothing about access. Only
        // invalidate cached content when a fresh snapshot changes its scope.
        self.invalidated = previous.epoch != state.epoch
            || previous.binding != state.binding
            || previous.shared != state.shared
            || (self.coding() && !coding::enabled(state));
        if previous.epoch == state.epoch
            && (state.through_seq < previous.through_seq || state.revision < previous.revision)
        {
            return Err(Error::Conflict);
        }
        let switched = state.binding != previous.binding || previous.epoch != state.epoch;
        // Two transfers between snapshots may end on the original profile.
        let transferred = previous.binding.binding_id != state.binding.binding_id
            && previous.epoch == state.epoch
            && coding::enabled(previous)
            && coding::enabled(state)
            && matches!(
                (
                    previous.binding.profile_id.as_str(),
                    state.binding.profile_id.as_str()
                ),
                ("rpi" | "claude", "rpi" | "claude")
            )
            && previous.binding.host == state.binding.host
            && previous.binding.root == state.binding.root;
        // A confirmed native settings change replaces only the session
        // default. Preserve unsent edits for review just as after a transfer.
        let settings_changed = switched
            && previous.epoch == state.epoch
            && !previous.shared
            && !state.shared
            && coding::enabled(previous)
            && coding::enabled(state)
            && previous.binding.binding_id == state.binding.binding_id
            && previous.binding.profile_id == state.binding.profile_id
            && previous.binding.profile_revision == state.binding.profile_revision
            && previous.binding.provider == state.binding.provider
            && state
                .binding
                .provider
                .as_ref()
                .is_some_and(|p| p.as_str() == "codex")
            && previous.binding.host == state.binding.host
            && previous.binding.root == state.binding.root;
        // A private transfer can be reopened through resume, even if a
        // modal must close or a subsequent history read is interrupted.
        if transferred || settings_changed {
            self.invalidated = false;
        }
        // Never route a partially typed member ID to room shortcuts on a
        // background update. Keep the original confirmation revisions.
        if (self.tools.is_some()
            || self.actions.is_some()
            || self.inputs.is_some()
            || self.transfer.is_some())
            && (state.shared != previous.shared
                || state.epoch != previous.epoch
                || state.binding.binding_id != previous.binding.binding_id)
        {
            return Err(Error::Conflict);
        }
        if let Some(panel) = &mut self.transfer {
            if state.state.as_str() != "active" || state.active_turn.is_some() {
                return Err(Error::Conflict);
            }
            panel.stale(state);
        }
        if !transferred
            && !settings_changed
            && (self.coding() || coding::enabled(state))
            && (switched || self.coding() != coding::enabled(state))
            && !((self.tools.is_some() || previous.binding.profile_id.as_str() == "acp")
                && !switched
                && !state.shared
                && !previous.shared
                && matches!(previous.binding.profile_id.as_str(), "rpi" | "acp")
                && previous.state != state.state
                && coding::transcript(state))
        {
            return Err(Error::Conflict);
        }
        if let Some(panel) = &mut self.inputs {
            if state.state.as_str() != "active" {
                return Err(Error::Conflict);
            }
            if state.revision != previous.revision || !crate::inputs::same_binding(state, previous)
            {
                panel.stale();
            }
        }
        let mut changed = force
            || switched
            || previous.shared != state.shared
            || previous.active_turn != state.active_turn
            || Frozen::current(previous) != Frozen::current(state)
            || previous.inputs != state.inputs
            || previous.approvals != state.approvals
            || previous.queue != state.queue
            || previous.state != state.state
            || previous.epoch != state.epoch
            || previous.through_seq != state.through_seq
            || previous.revision != state.revision;
        // Shared decision visibility can change without a new event or
        // pending prompt. Recheck the authorized window before retaining it.
        if changed
            || (self.conversation() && self.activity.history.needs_refresh(state.through_seq))
            || (state.shared && self.activity.decisions)
        {
            let history = std::mem::take(&mut self.activity.history);
            let rows = match Self::recent(wire, token, state, history).await {
                // A partial page is never installed. Rebuild history from
                // the next authorized snapshot, even at the same revision.
                Err(error) => {
                    if editable && !switched && self.lose_connection(&error) {
                        return Ok(true);
                    }
                    return Err(error);
                }
                Ok(rows) => rows,
            };
            changed |= rows != self.activity;
            if let Some(actions) = &mut self.actions {
                actions.refresh(state, &mut self.position);
            }
            let was_archived = previous.state.as_str() == "archived";
            if state.active_turn.is_none()
                || previous.active_turn.as_ref().map(|t| &t.turn_id)
                    != state.active_turn.as_ref().map(|t| &t.turn_id)
            {
                self.coding.expire_receipt(&mut self.notice);
            }
            self.coding.expire_refusal(state.revision, &mut self.notice);
            self.coding.refresh(previous, state);
            self.activity = rows;
            self.replay = replay;
            if transferred || settings_changed {
                self.coding = coding::Editor::default();
                let old = std::mem::take(&mut self.position);
                let text = std::mem::take(&mut self.draft);
                self.hold_unsent(&text, &old);
                self.position.scope = Some(self.scope());
                self.editing = true;
            } else if self.read_only() || switched {
                self.editing = false;
                self.preview = None;
                self.settings = Overrides::default();
                if !was_archived && self.snapshot().state.as_str() == "archived" {
                    self.drain_input = true;
                    self.notice.clear();
                }
            } else if was_archived {
                self.restore_editor();
            }
            self.check_submission();
            self.check_work();
        }
        changed |= self.check_pi_delivery(wire, token, force).await?;
        self.invalidated = false;
        // A queued key must not acquire a new meaning on reconnection.
        self.drain_input |= self.offline;
        self.offline = false;
        changed |= self.readings.replace(view, switched);
        self.schedule();
        Ok(changed)
    }

    fn restore_editor(&mut self) {
        if self.coding() {
            self.editing = true;
            self.drain_input = true;
            self.notice.clear();
        }
    }

    fn restrict_drafts(&self) -> bool {
        self.read_only() && !coding::archived_acp(self.snapshot())
    }

    fn read_only(&self) -> bool {
        let state = self.replay.snapshot();
        state.shared
            || state.state.as_str() == "archived"
            || state.binding.profile_id.as_str() == "rpi-history"
            || (coding::profile(state) && !self.coding())
    }

    pub(super) fn render(&mut self, frame: &mut Frame) -> bool {
        if self.readings.open {
            return self.readings.render(
                frame,
                &self.position.display,
                self.snapshot()
                    .active_turn
                    .as_ref()
                    .map(|t| t.turn_id.as_str()),
                self.position
                    .earlier_pi
                    .iter()
                    .chain(self.position.pi_delivery.as_deref())
                    .filter(|_| {
                        !self.read_only() && self.snapshot().binding.profile_id.as_str() == "pi"
                    }),
            );
        }
        if self.conversation() && self.tools.is_none() && self.transfer.is_none() {
            return self.render_coding(frame);
        }
        if self.offline {
            self.offline_frame(frame);
            return false;
        }
        if let Some(panel) = &self.transfer {
            return panel.render(frame, self.replay.snapshot(), &self.title);
        }
        if let Some(inputs) = &self.inputs {
            return inputs.render(frame, self.replay.snapshot());
        }
        if let Some(actions) = &self.actions {
            return actions.render(
                frame,
                self.replay.snapshot(),
                &self.position,
                &self.notice,
                &self.activity.evidence,
            );
        }
        if let Some(tools) = &self.tools {
            return tools.render(frame, self.id(), &self.title);
        }
        let state = self.replay.snapshot();
        frame.title = ui_format!(
            "Session  {}  /  {}  /  Through {}",
            "会话  {}  /  {}  /  进度 {}",
            self.id(),
            state.binding.profile_id.as_str(),
            state.through_seq
        );
        let mut footer = vec![];
        if let Some(h) = &state.handoff {
            footer.push(ui_format!(
                "Transfer  {}  {}  {}",
                "交接  {}  {}  {}",
                h.state.as_str(),
                h.target_profile_id.as_str(),
                h.attempt_id.as_ref().map_or("", |a| a.as_str())
            ));
        }
        if let Some(turn) = &state.active_turn {
            footer.push(format!(
                "{}  {}  {}",
                turn.state.as_str(),
                turn.turn_id.as_str(),
                source(turn.attribution.as_ref())
            ));
        }
        if !self.notice.is_empty() {
            footer.push(self.notice.clone());
        }
        if let Some(p) = &self.preview {
            let scope = if self.settings.changed() {
                tr("Only this turn", "仅此轮")
            } else {
                tr("Session defaults", "会话默认值")
            };
            let impact = if p.restart_required {
                tr(" (restart)", "（重启）")
            } else {
                ""
            };
            footer.push(format!("{scope}: {} / {}{impact}", p.model, p.reasoning));
        }
        if !self.editing {
            let actions = if self.work_controls() {
                tr("w work controls   ", "w 工作控制   ")
            } else {
                ""
            };
            let files = if self.configurable() && !self.read_only() {
                tr("f files   b switch   ", "f 文件   b 切换   ")
            } else {
                ""
            };
            footer.push(ui_format!(
                "{actions}{files}PgUp/PgDn messages   End latest",
                "{actions}{files}PgUp/PgDn 消息   End 最新"
            ));
            if !state.inputs.is_empty() || !state.approvals.is_empty() || !state.queue.is_empty() {
                footer.push(ui_format!(
                    "Queue {}   Inputs {}   Approvals {}",
                    "队列 {}   输入 {}   审批 {}",
                    state.queue.len(),
                    state.inputs.len(),
                    state.approvals.len()
                ));
            }
        }
        if self.read_only() {
            let label = if state.shared {
                tr("Shared view", "共享查看")
            } else if state.state.as_str() == "archived" {
                tr("Archived", "已归档")
            } else if coding::profile(state) {
                tr("Execution target unavailable", "执行目标不可用")
            } else {
                tr("Imported history", "导入历史")
            };
            if state.shared && (!state.inputs.is_empty() || !state.approvals.is_empty()) {
                footer.push(
                    tr(
                        "Shared view   Respond to listed requests only",
                        "共享查看   仅能答复列出的请求",
                    )
                    .into(),
                );
            } else {
                footer.push(ui_format!("{label}   Read only", "{label}   只读"));
            }
            let manage = if state.shared {
                ""
            } else {
                tr("a settings   ", "a 设置   ")
            };
            frame.keys = ui_format!(
                " {manage}r reconnect   Esc home   q disconnect ",
                " {manage}r 重连   Esc 首页   q 断开 "
            );
        } else if self.editing {
            let mut lines: Vec<_> = self
                .draft
                .rsplit('\n')
                .take(4)
                .map(|s| format!("> {s}"))
                .collect();
            lines.reverse();
            footer.extend(lines);
            frame.keys = tr(
                " Enter newline   Ctrl-S send   Esc keep draft ",
                " Enter 换行   Ctrl-S 发送   Esc 保留草稿 ",
            )
            .into();
        } else {
            let extras = if self.configurable() {
                tr(
                    " m model   h reasoning   0 defaults",
                    " m 模型   h 推理   0 默认值",
                )
            } else {
                ""
            };
            frame.keys = ui_format!(
                " e edit   i interrupt   r reconnect   a settings {extras}   Esc home   q disconnect   v files ",
                " e 编辑   i 中断   r 重连   a 设置 {extras}   Esc 首页   q 断开   v 文件 "
            );
        }
        if !self.editing
            && footer.len() < frame.height
            && let Some(summary) = self.readings.summary(&self.position.display)
        {
            footer.push(summary);
        }
        let available = frame.height.saturating_sub(footer.len());
        if let Some(anchor) = &self.position.anchor
            && !self.editing
        {
            let mut items = state
                .recent_items
                .iter()
                .chain(&state.open_items)
                .skip_while(|m| m.item_id.as_str() != anchor)
                .peekable();
            if items.peek().is_some() {
                frame
                    .rows
                    .push(ui_format!("Reading from {anchor}", "从 {anchor} 开始阅读"));
                for item in items {
                    if frame.rows.len() >= available {
                        break;
                    }
                    frame.rows.push(format!(
                        "{}   {}",
                        item.role.as_ref().map_or("message", |r| r.as_str()),
                        source(item.attribution.as_ref())
                    ));
                    frame.rows.extend(
                        item.text
                            .split('\n')
                            .take(available.saturating_sub(frame.rows.len()))
                            .map(|s| format!("  {s}")),
                    );
                }
                frame.rows.extend(footer);
                return false;
            }
        }
        // Keep the most recent message lines and their source as a unit.
        // Reserve space for activity without orphaning a message body.
        let mut rows = Vec::new();
        let limit = available - self.activity.rows.len().min(available / 2);
        for item in state.recent_items.iter().chain(&state.open_items).rev() {
            let remaining = limit - rows.len();
            if remaining < 2 {
                break;
            }
            rows.extend(
                item.text
                    .rsplit('\n')
                    .take(remaining - 1)
                    .map(|s| format!("  {s}")),
            );
            let role = item.role.as_ref().map_or("message", |r| r.as_str());
            rows.push(format!(
                "{role}   {}   {}",
                source(item.attribution.as_ref()),
                item.item_id.as_str()
            ));
        }
        let activity = self.activity.rows.len().min(available - rows.len());
        frame.rows.extend(rows.into_iter().rev());
        frame
            .rows
            .extend_from_slice(&self.activity.rows[self.activity.rows.len() - activity..]);
        frame.rows.extend(footer);
        false
    }

    fn insert(&mut self, text: &str) {
        if self.draft.len() + text.len() <= 8192 {
            self.draft.push_str(text);
        } else {
            self.notice = tr("Draft limit reached", "已达草稿长度上限").into();
        }
    }

    async fn submit(
        &mut self,
        wire: &Wire,
        token: &str,
        prompts: &mut Prompts,
    ) -> Result<(), Error> {
        let state = self.replay.snapshot();
        let intent = match (&state.active_turn, self.editing) {
            (None, true) if !self.draft.trim().is_empty() => {
                Intent::Send(&self.draft, &self.settings)
            }
            (Some(turn), false) => Intent::Interrupt(turn.turn_id.as_str()),
            _ => return Ok(()),
        };
        let lookup = Lookup {
            session_id: self.id().into(),
            request_id: command_id()?,
        };
        let submission = match lookup.command(state.revision, intent) {
            Err(Error::ScriptUsage) if self.editing => {
                self.notice = tr(
                    "Cannot send this message. Check size and contents.",
                    "无法发送。请检查消息长度和内容。",
                )
                .into();
                return Ok(());
            }
            other => other?,
        };
        prompts.check().await?;
        self.recovery_notice = Some(format!(
            "Check request {} before retrying.",
            lookup.request_id
        ));
        let outcome = wire.submit_turn(token, &lookup, submission).await?;
        self.notice = ui_format!(
            "{} accepted   {}",
            "{} 已受理   {}",
            outcome.operation,
            lookup.request_id
        );
        if self.editing {
            self.draft.clear();
            self.preview = None;
            self.settings = Overrides::default();
            self.editing = false;
        }
        self.refresh_after_write(wire, token).await
    }

    async fn refresh_after_write(&mut self, wire: &Wire, token: &str) -> Result<(), Error> {
        // A failed refresh discards the room before its result can be drawn.
        // Preserve only the command notice, never the message or prompt.
        if !self.notice.is_empty() {
            self.recovery_notice = Some(self.notice.clone());
        }
        self.refresh(wire, token, Refresh::Required).await?;
        self.recovery_notice = None;
        Ok(())
    }

    fn work_controls(&self) -> bool {
        let state = self.replay.snapshot();
        self.configurable()
            && state.state.as_str() == "active"
            && (!state.shared || !state.approvals.is_empty() || !state.inputs.is_empty())
    }

    fn configurable(&self) -> bool {
        let profile = self.replay.snapshot().binding.profile_id.as_str();
        profile == "mock" || profile.starts_with("mock-")
    }

    async fn configure(&mut self, wire: &Wire, token: &str, key: char) -> Result<(), Error> {
        let mut next = std::mem::take(&mut self.settings);
        match key {
            'm' => {
                next.model = match next.model.as_deref() {
                    None => Some("compact".into()),
                    Some("compact") => Some("deterministic".into()),
                    _ => None,
                }
            }
            'h' => {
                next.reasoning = match next.reasoning.as_deref() {
                    None => Some("high".into()),
                    Some("high") => Some("low".into()),
                    _ => None,
                }
            }
            _ => next = Overrides::default(),
        }
        self.preview = Some(wire.preview(token, self.id(), &next).await?);
        self.settings = next;
        Ok(())
    }

    fn scroll(&mut self, key: Key) {
        let state = self.replay.snapshot();
        let items: Vec<_> = state
            .recent_items
            .iter()
            .chain(&state.open_items)
            .map(|m| m.item_id.as_str())
            .collect();
        let index = items
            .iter()
            .position(|id| Some(*id) == self.position.anchor.as_deref())
            .unwrap_or(items.len());
        let next = match key {
            Key::PageUp => index.saturating_sub(1),
            Key::PageDown => index + 1,
            _ => items.len(),
        };
        self.position.anchor = items.get(next).map(|s| (*s).to_owned());
    }

    async fn control(
        &mut self,
        wire: &Wire,
        token: &str,
        prompts: &mut Prompts,
        p: Pending,
    ) -> Result<(), Error> {
        let lookup = Lookup {
            session_id: self.id().into(),
            request_id: command_id()?,
        };
        let state = self.replay.snapshot();
        let submission = match lookup.command(state.revision, Intent::Control(&p.action, &p.text)) {
            Err(Error::ScriptUsage) => {
                self.notice = tr(
                    "Invalid action or input size. Nothing sent.",
                    "操作或输入大小无效。未发送。",
                )
                .into();
                return Ok(());
            }
            other => other?,
        };
        prompts.check().await?;
        self.recovery_notice = Some(format!(
            "Check request {} before retrying.",
            lookup.request_id
        ));
        match wire.submit_turn(token, &lookup, submission).await {
            Ok(outcome) => {
                let status = wire
                    .verify_control(
                        token,
                        &lookup,
                        &outcome,
                        state.binding.binding_id.as_str(),
                        &p.action,
                    )
                    .await?;
                self.notice = format!(
                    "{} verified   {}   {}",
                    outcome.operation, status, lookup.request_id
                );
                if let Control::Resolve(_) = p.action {
                    self.notice = format!(
                        "Tracking closed. Original outcome unknown.   {}",
                        lookup.request_id
                    );
                } else if let Control::Add(_) = p.action {
                    self.position.selected = Some(outcome.turn);
                }
            }
            Err(Error::Conflict) => {
                self.notice = ui_format!(
                    "Conflict. Check request {}. No retry.",
                    "发生冲突。请核对请求 {}，未重试。",
                    lookup.request_id
                )
            }
            Err(error) => return Err(error),
        }
        self.refresh_after_write(wire, token).await
    }

    async fn input(
        &mut self,
        wire: &Wire,
        token: &str,
        event: Event,
        confirmed: bool,
        prompts: &mut Prompts,
    ) -> Result<(), Error> {
        if self.readings.open {
            if let Event::Key(key) = event
                && key.kind == crossterm::event::KeyEventKind::Press
            {
                if key.code == Key::Char('d')
                    && key.modifiers.is_empty()
                    && !self.offline
                    && !self.invalidated
                    && !self.read_only()
                    && matches!(self.snapshot().binding.profile_id.as_str(), "pi" | "rpi")
                    && self.snapshot().active_turn.is_some()
                    && let Some(text) = self.readings.suggestion(&self.position.display)
                {
                    if !self.draft.is_empty()
                        || self.position.uncertain.is_some()
                        || self.position.delivery.is_some()
                        || self.position.context.active()
                    {
                        self.notice = tr(
                            "Keep your draft. Clear text and turn settings before copying.",
                            "已保留草稿。请先清空文字和本轮设置。",
                        )
                        .into();
                    } else {
                        let draft = yiwocode_protocol::native::slash::literal_draft(text);
                        let escaped = draft.len() != text.len();
                        if draft.len() <= 8192 {
                            self.position.caret = Some(draft.len());
                            self.draft = draft;
                            self.notice = if escaped {
                                tr(
                                    "Copied as text (//). Nothing sent.",
                                    "已按原文复制 (//)，未发送。",
                                )
                            } else {
                                tr("Copied to draft. Nothing sent.", "已复制到草稿，未发送。")
                            }
                            .into();
                        } else {
                            self.notice = tr("Draft limit reached", "已达草稿长度上限").into();
                        }
                    }
                    self.readings.open = false;
                    self.drain_input = true;
                } else {
                    self.readings.input(key.code, &mut self.position.display);
                }
            }
            return Ok(());
        }
        if self.conversation()
            && self.transfer.is_none()
            && self.tools.is_none()
            && (self.snapshot().binding.profile_id.as_str() == "rpi"
                || self.snapshot().binding.profile_id.as_str() == "acp")
            && self.snapshot().active_turn.is_none()
            && !self.coding.menu()
            && !self.coding.reviewing()
            && !self.capability_details()
            && matches!(&event, Event::Key(key) if key.code == Key::F(4) && key.kind == crossterm::event::KeyEventKind::Press)
        {
            let access = wire.members(token, self.id()).await?;
            self.tools = Some(Settings::new(access, self.snapshot()));
            return Ok(());
        }
        if self.coding() && self.tools.is_none() && self.transfer.is_none() {
            return self
                .coding_input(wire, token, event, confirmed, prompts)
                .await;
        }
        if let Some(panel) = &mut self.transfer {
            use super::handoff::Action;
            let room = crate::inputs::Room {
                wire,
                token,
                state: self.replay.snapshot(),
            };
            match panel.input(event, confirmed, room, prompts).await? {
                Action::Back => self.transfer = None,
                Action::Refresh => {
                    self.refresh(wire, token, Refresh::Required).await?;
                }
                Action::Sent(notice) => {
                    self.transfer = None;
                    self.notice = notice;
                    self.refresh_after_write(wire, token).await?;
                }
                Action::Stay => (),
            }
            return Ok(());
        }
        if let Some(panel) = &mut self.inputs {
            if panel.leave() && matches!(event,Event::Key(k) if k.code==Key::Esc) {
                self.inputs = None;
            } else {
                panel
                    .input(
                        event,
                        confirmed,
                        crate::inputs::Room {
                            wire,
                            token,
                            state: self.replay.snapshot(),
                        },
                        &self.settings,
                        prompts,
                    )
                    .await?;
            }
            return Ok(());
        }
        if let Some(actions) = &mut self.actions {
            if actions.list() && matches!(event,Event::Key(k) if k.code==Key::Esc) {
                self.actions = None;
            } else if let Some(p) = actions.input(
                self.replay.snapshot(),
                &mut self.position,
                event,
                confirmed,
                &mut self.notice,
            ) {
                self.control(wire, token, prompts, p).await?;
            }
            return Ok(());
        }
        let key = match event {
            Event::Key(k) => k,
            Event::Paste(s) if self.editing && self.tools.is_none() => {
                self.insert(&s);
                return Ok(());
            }
            _ => return Ok(()),
        };
        if let Some(tools) = &mut self.tools {
            if key.code == Key::Esc && tools.at_list() {
                self.tools = None;
            } else if let Some(change) = tools.input(key.code, confirmed) {
                let revision = tools.revision(&change);
                prompts.check().await?;
                let result = wire
                    .change_session(token, self.id(), &change, revision, &command_id()?)
                    .await;
                if matches!(result, Err(Error::Conflict | Error::Status(422)))
                    && self.snapshot().binding.profile_id.as_str() == "acp"
                    && matches!(change, crate::sessions::history::Change::Reopen)
                {
                    self.refresh(wire, token, Refresh::Required).await?;
                    self.tools = None;
                    self.notice = if self.coding() {
                        tr("ACP session already open.", "ACP 会话已打开。")
                    } else {
                        tr(
                            "Cannot reopen ACP. Check host history, access and slots.",
                            "无法重新打开 ACP。请核对主机历史、权限和名额。",
                        )
                    }
                    .into();
                    return Ok(());
                }
                result?;
                self.refresh(wire, token, Refresh::Required).await?;
                self.tools = None;
                self.notice = ui_format!(
                    "{} confirmed",
                    "已确认{}",
                    super::history::change_label(&change)
                );
            }
            return Ok(());
        }
        if self.conversation() && self.read_only() {
            match key.code {
                Key::PageUp | Key::PageDown => {
                    self.scroll_output(key.code, self.snapshot().through_seq)
                }
                Key::End => self.position.reading = None,
                _ => (),
            }
            return Ok(());
        }
        if self.editing {
            match key.code {
                Key::Char('s')
                    if key.modifiers == KeyModifiers::CONTROL
                        && key.kind == crossterm::event::KeyEventKind::Press =>
                {
                    self.submit(wire, token, prompts).await?
                }
                Key::Enter => self.insert("\n"),
                Key::Backspace => {
                    self.draft.pop();
                }
                Key::Char('s') if key.modifiers == KeyModifiers::CONTROL => (),
                Key::Char(c) => self.insert(c.encode_utf8(&mut [0; 4])),
                Key::Esc => self.editing = false,
                _ => (),
            }
        } else {
            match key.code {
                Key::Char('u') => self.readings.open = true,
                Key::PageUp | Key::PageDown | Key::End => self.scroll(key.code),
                Key::Char('w') if self.work_controls() => {
                    self.notice.clear();
                    let mut actions = Actions::default();
                    actions.refresh(self.replay.snapshot(), &mut self.position);
                    self.actions = Some(actions);
                }
                Key::Char('a') if !self.replay.snapshot().shared => {
                    let access = wire.members(token, self.id()).await?;
                    self.tools = Some(Settings::new(access, self.replay.snapshot()));
                }
                _ if self.read_only() && key.code != Key::Char('r') => (),
                Key::Char('b')
                    if self.configurable()
                        && self.replay.snapshot().handoff.is_none()
                        && self.replay.snapshot().active_turn.is_none() =>
                {
                    self.transfer = Some(super::handoff::Panel::default());
                }
                Key::Char('f') if self.configurable() => {
                    self.inputs = Some(super::inputs::Inputs::default())
                }
                Key::Char(c @ ('m' | 'h' | '0')) if self.configurable() => {
                    self.configure(wire, token, c).await?
                }
                Key::Char('e') => self.editing = true,
                Key::Char('i') => self.submit(wire, token, prompts).await?,
                Key::Char('r') => {
                    wire.request("auth/target", None, None, 204).await?;
                    wire.request("auth/target", None, Some(token), 204).await?;
                    self.refresh(wire, token, Refresh::Required).await?;
                    self.notice = tr("Reconnected", "已重连").into();
                }
                _ => (),
            }
        }
        Ok(())
    }
}

impl Desk {
    pub(super) fn due(&self) -> bool {
        matches!(&self.panel,Panel::Room(room) if Instant::now()>=room.next)
    }

    pub(super) async fn live(
        &mut self,
        event: Option<Event>,
        confirmed: bool,
        prompts: &mut Prompts,
    ) -> Result<bool, Error> {
        let wire = Wire::new(self.target()?);
        let Panel::Room(room) = &mut self.panel else {
            return Err(Error::Conflict);
        };
        let mut session = self.book.session(&wire.server, &wire.user)?;
        let token = session.token().ok_or(Error::Denied)?;
        let result = match event {
            None => room.refresh(&wire, token, Refresh::Poll).await,
            Some(Event::Key(k)) if room.offline && k.code == Key::Esc => {
                self.panel = Panel::Services;
                return Ok(true);
            }
            Some(Event::Key(k))
                if room.offline
                    && k.code == Key::Char('r')
                    && k.modifiers == KeyModifiers::CONTROL =>
            {
                room.recheck(&wire, token).await.map(|()| true)
            }
            Some(e) if room.offline || room.drain_input => {
                if !room.read_only() && room.editing {
                    room.edit_offline(e);
                }
                Ok(true)
            }
            Some(Event::Key(k))
                if (!room.editing
                    || room.coding()
                        && room.coding.at_editor()
                        && room.position.reading.is_none()
                        && !room.position.expanded)
                    && !room.slash_open()
                    && !room.thinking_focused()
                    && !room.readings.open
                    && room.transfer.is_none()
                    && room.inputs.is_none()
                    && room.actions.is_none()
                    && room.tools.is_none()
                    && k.code == Key::Esc =>
            {
                self.panel = Panel::Home;
                return Ok(true);
            }
            Some(e) => room
                .input(&wire, token, e, confirmed, prompts)
                .await
                .map(|_| true),
        };
        if result.is_ok() {
            room.discover(&wire, token);
        }
        if result.is_err() && room.invalidated
            || matches!(
                result,
                Err(Error::Denied | Error::Missing | Error::Status(403 | 404))
            )
        {
            session.forget_session(room.id());
        } else {
            room.save(&mut session);
        }
        match result {
            Ok(_) if room.coding.branch.is_some() => {
                let sid = room.coding.branch.take().ok_or(Error::Protocol)?;
                self.switch_to(&sid).await?;
                Ok(true)
            }
            Ok(redraw) => Ok(redraw),
            Err(Error::Io(e)) if e.kind() == std::io::ErrorKind::Interrupted => Err(e.into()),
            Err(error @ (Error::Denied | Error::Missing | Error::Status(403 | 404))) => {
                self.return_to = None;
                self.notice.clear();
                let access = super::switcher::refresh_access(&wire, &mut session, prompts).await;
                if let Some(notice) = &room.recovery_notice {
                    self.notice =
                        format!("{notice}   {}", access.err().unwrap_or(error).localized());
                    self.panel = Panel::Services;
                } else if let Err(reason) = access {
                    self.notice = reason.localized();
                    self.panel = Panel::Services;
                } else {
                    self.panel = Panel::Restricted;
                }
                Ok(true)
            }
            Err(error) => {
                self.notice = ui_format!(
                    "Reconnect and check history before retrying. {}",
                    "请先重连并检查历史。{}",
                    error.localized()
                );
                if let Some(notice) = &room.recovery_notice {
                    self.notice = format!("{notice}   {}", error.localized());
                }
                self.panel = Panel::Services;
                Ok(true)
            }
        }
    }

    pub(super) fn quitting(&self) -> bool {
        matches!(self.panel, Panel::Restricted)
            || matches!(&self.panel,Panel::Room(room) if !room.editing && room.transfer.is_none() && room.inputs.is_none() && room.actions.is_none() && !room.tools.as_ref().is_some_and(Settings::typing))
    }
}

#[test]
fn multiline_tool_diff_preserves_complete_lines() {
    let log = activity(&[serde_json::json!({
        "seq":1, "timestamp":"2026-01-01T00:00:00Z", "type":"tool.delta",
        "payload":{"text":"@@ -1 +1 @@\n-return false\n+return true"}
    })])
    .unwrap();
    assert!(log.rows.iter().any(|row| row.starts_with("+return true")));
    assert!(log.rows.iter().all(|row| !row.contains('\n')));
}
