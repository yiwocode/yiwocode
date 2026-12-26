//! Background discovery for one snapshot. Never apply a result to a different
//! room, generation, or turn. The ordinary server still checks every action.
use super::{
    Command, Error, Event, Frame, Key, KeyEventKind, KeyModifiers, Room, Snapshot, Wire, pi, tr,
    wrap,
};
use serde_json::Value;
use tokio::{sync::oneshot, task::JoinHandle};
use yiwocode_protocol::{
    capabilities::FEATURES,
    native::slash::{self, Route},
};
use zeroize::Zeroizing;

#[derive(Default)]
pub(super) struct Menu {
    scoped: Option<(String, u64, String, Option<String>)>,
    pending: Option<Pending>,
    report: Option<Report>,
    closed: bool,
    refusal: bool,
    cursor: Option<usize>,
    details: bool,
    filter: String,
    start: usize,
}
struct Pending {
    task: JoinHandle<()>,
    rx: oneshot::Receiver<Result<Value, Error>>,
}
impl Drop for Pending {
    fn drop(&mut self) {
        self.task.abort()
    }
}
struct Report {
    observed: Vec<String>,
    ready: bool,
    message: &'static str,
    literal: bool,
    entries: Vec<(&'static str, State)>,
}
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum State {
    Available,
    NotIntegrated,
    Busy,
    Unsupported,
    Unknown,
}
impl State {
    fn label(self) -> &'static str {
        match self {
            Self::Available => tr("Available", "可用"),
            Self::NotIntegrated => tr("Not integrated", "尚未接入"),
            Self::Busy => tr("Check model and turn", "检查模型和轮次"),
            Self::Unsupported => tr("Unsupported", "原生不支持"),
            Self::Unknown => tr("Not verified", "尚未核实"),
        }
    }
}

fn turn(state: &Snapshot) -> &str {
    state
        .active_turn
        .as_ref()
        .map_or("idle", |v| v.state.as_str())
}
fn decode(data: Value, state: &Snapshot) -> Option<Report> {
    let b = &state.binding;
    let catalog = &data["capabilityCatalog"];
    let acp = b.profile_id.as_str() == "acp";
    if data["sessionId"] != state.session_id.as_str()
        || data["revision"] != state.revision
        || data["bindingId"] != b.binding_id.as_str()
        || data["profileId"] != b.profile_id.as_str()
        || data["profileRevision"] != b.profile_revision
        || data["model"] != b.model.as_ref()?.as_str()
        || data["effort"] != b.effort.as_ref()?.as_str()
        || data["state"] != turn(state)
        || data["generation"].as_str()?.len() != 64
        || !data["generation"]
            .as_str()?
            .bytes()
            .all(|b| b.is_ascii_hexdigit() && !b.is_ascii_uppercase())
        || catalog["mode"] != if acp { "acp" } else { "native" }
    {
        return None;
    }
    let mut entries = Vec::new();
    let features = catalog["features"].as_object()?;
    if features.len() > 2048 {
        return None;
    }
    for (key, item) in features {
        let Ok(index) = FEATURES.binary_search(&key.as_str()) else {
            continue;
        };
        let reported = item["reported"]["state"].as_str()?;
        let integrated = item["integration"]["state"].as_str()?;
        let effective = item["effective"]["state"].as_str()?;
        if ![reported, integrated, effective]
            .iter()
            .all(|v| matches!(*v, "available" | "unknown" | "unavailable"))
        {
            return None;
        }
        if acp && reported != "available" {
            return None;
        }
        let status = match (reported, integrated, effective) {
            ("available", "available", "available") if data["status"] == "ready" => {
                State::Available
            }
            (_, _, "available") => return None,
            ("available", "available", _) => State::Busy,
            ("available", _, _) => State::NotIntegrated,
            ("unavailable", _, _) => State::Unsupported,
            _ => State::Unknown,
        };
        entries.push((FEATURES[index], status));
    }
    entries.sort_by_key(|(_, s)| *s);
    let message = match data["status"].as_str()? {
        "ready" => tr("Ready", "就绪"),
        "missing" => tr(
            "Install on the server host, then recheck.",
            "请在服务主机上安装后重新检查。",
        ),
        "signedOut" | "unsupportedLogin" => tr(
            "Sign in on the host, then recheck.",
            "请在主机上登录后重新检查。",
        ),
        "unavailable" if acp => tr(
            "Check the ACP host. Restore the original session if disconnected.",
            "请检查 ACP 主机。断开后需恢复原会话。",
        ),
        "missingModel" => tr("Restore this model on the host.", "请在主机上恢复此模型。"),
        "unsupported" => tr("Check host version and profile.", "请检查主机版本和配置。"),
        _ => tr("Check the connection, then retry.", "请检查连接后重试。"),
    };
    let mut observed = Vec::new();
    if let Some(list) = data.get("observedMcpTools") {
        if !super::rpi(state) || data["status"] != "ready" || list.as_array()?.len() > 64 {
            return None;
        }
        for item in list.as_array()? {
            let name = item.as_str()?;
            if !(6..=128).contains(&name.len())
                || !name.starts_with("mcp__")
                || !name
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'.' | b'-'))
            {
                return None;
            }
            observed.push(name.to_owned());
        }
    }
    Some(Report {
        observed,
        ready: data["status"] == "ready",
        message,
        literal: data["literal"].as_bool()?,
        entries,
    })
}

impl Menu {
    #[cfg(test)]
    pub(super) fn enable(&mut self, feature: &'static str) {
        self.report = Some(Report {
            ready: true,
            observed: vec![],
            message: "Ready",
            literal: true,
            entries: vec![(feature, State::Available)],
        });
    }
    pub(super) fn has(&self, name: &str) -> bool {
        self.report
            .as_ref()
            .is_some_and(|r| r.entries.contains(&(name, State::Available)))
    }

    pub(super) fn invalidate(&mut self) {
        self.scoped = None;
    }
    pub(super) fn details(&self) -> bool {
        self.details
    }
    pub(super) fn open(&mut self) {
        // A background probe can race a prompt transition. Retry once on
        // explicit entry without replacing a live lookup or a denial.
        if self.report.is_none() && self.pending.is_none() {
            self.invalidate();
        }
        self.details = true;
        self.start = 0;
        self.filter.clear();
        self.cursor = None;
    }
    fn detail_key(&mut self, event: &Event) {
        let Event::Key(k) = event else { return };
        if k.kind == KeyEventKind::Release {
            return;
        }
        match k.code {
            Key::Esc => {
                self.details = false;
                self.closed = true;
            }
            Key::Char('r') if k.modifiers == KeyModifiers::CONTROL => self.scoped = None,
            Key::Up => self.start = self.start.saturating_sub(1),
            Key::Down => self.start = self.start.saturating_add(1),
            Key::PageUp => self.start = self.start.saturating_sub(8),
            Key::PageDown => self.start = self.start.saturating_add(8),
            Key::Home => self.start = 0,
            Key::Backspace => {
                self.filter.pop();
                self.start = 0;
            }
            Key::Char(c)
                if (c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '-'))
                    && self.filter.len() < 96 =>
            {
                self.filter.push(c.to_ascii_lowercase());
                self.start = 0;
            }
            _ => (),
        }
    }
    pub(super) fn render(&mut self, frame: &mut Frame, state: &Snapshot) {
        frame.title = tr("Session capabilities", "会话能力").into();
        frame.keys = tr(
            " Type to filter  ↑↓ scroll  Ctrl+R recheck  Esc draft ",
            " 输入筛选  ↑↓ 滚动  Ctrl+R 复查  Esc 草稿 ",
        )
        .into();
        let b = &state.binding;
        frame.rows.push(format!(
            "{} · {}",
            b.profile_id.as_str(),
            b.model.as_ref().map_or("", |v| v.as_str())
        ));
        let Some(report) = &self.report else {
            frame.rows.push(
                if self.pending.is_some() {
                    tr("Checking…", "检查中…")
                } else {
                    tr(
                        "Unavailable. Ctrl+R to retry.",
                        "暂不可用，请按 Ctrl+R 重试。",
                    )
                }
                .into(),
            );
            return;
        };
        frame.rows.push(report.message.into());
        let shown: Vec<_> = report
            .observed
            .iter()
            .map(|name| (name.as_str(), None))
            .chain(report.entries.iter().map(|(key, kind)| (*key, Some(kind))))
            .filter(|(key, _)| key.to_ascii_lowercase().contains(&self.filter))
            .collect();
        frame.rows.push(format!(
            "{} · {}  {}",
            tr("Filter", "筛选"),
            self.filter,
            shown.len()
        ));
        let policy = (super::agy(state) || super::grok(state)) && report.ready;
        let host_tools = policy && self.has("toolEvents");
        wrap(
            &mut frame.rows,
            if super::grok(state) && report.ready {
                if host_tools {
                    tr(
                        "Ask Grok in a message. Host permissions apply. Operations needing approval stop.",
                        "可在消息中向 Grok 提出请求。按主机权限执行，需要审批时操作会停止。",
                    )
                } else {
                    tr(
                        "This server supports Grok text only. Tools are disabled.",
                        "此服务器仅支持 Grok 文本对话，工具已停用。",
                    )
                }
            } else if policy && !host_tools {
                tr(
                    "This server supports AGY text only. Tools are disabled.",
                    "此服务器仅支持 AGY 文本对话，工具已停用。",
                )
            } else if host_tools {
                tr(
                    "AGY lists tools only during a live turn. Ask in a message. Host permissions apply and requests for approval are denied.",
                    "AGY 仅在轮次运行时报告工具。可在消息中提出请求。按主机权限执行，需审批的操作会被拒绝。",
                )
            } else {
                tr(
                    "Not verified: recheck host. Not integrated: update YiwoCode.",
                    "尚未核实请复查主机，尚未接入请更新 YiwoCode。",
                )
            },
            frame.width.max(1),
        );
        if super::rpi(state) && report.ready && report.observed.is_empty() {
            wrap(
                &mut frame.rows,
                tr(
                    "MCP tools appear when RPi reports them during a turn. Each call needs approval.",
                    "RPi 在会话运行时报告 MCP 工具，每次调用均需审批。",
                ),
                frame.width.max(1),
            );
        }
        self.start = self.start.min(shown.len().saturating_sub(1));
        for (key, kind) in shown.into_iter().skip(self.start) {
            if frame.rows.len() >= frame.height {
                break;
            }
            if let Some(kind) = kind {
                let label = if policy
                    && matches!(
                        key,
                        "tools.read" | "tools.edit" | "tools.write" | "tools.shell"
                    ) {
                    match kind {
                        _ if !host_tools => State::NotIntegrated.label(),
                        State::Busy => {
                            tr("Listed · host policy applies", "已列出 · 受主机权限约束")
                        }
                        State::Unknown => tr("Check during a turn", "运行时可查"),
                        _ => kind.label(),
                    }
                } else {
                    kind.label()
                };
                frame.rows.push(format!("{label} · {key}"));
            } else {
                wrap(
                    &mut frame.rows,
                    &format!(
                        "{} · {key}",
                        tr("Observed · approval required", "曾报告 · 需要审批")
                    ),
                    frame.width.max(1),
                );
            }
        }
    }
}

impl Room {
    pub(in crate::tui::live) fn discover(&mut self, wire: &Wire, token: &str) {
        if !self.coding() || self.offline {
            self.coding.capabilities = Menu::default();
            return;
        }
        let state = self.snapshot();
        let scope = (
            state.binding.binding_id.as_str().to_owned(),
            state.revision,
            turn(state).to_owned(),
            state
                .inputs
                .first()
                .map(|q| &q.input_id)
                .or_else(|| state.approvals.first().map(|q| &q.approval_id))
                .map(|id| id.as_str().to_owned()),
        );
        if self.coding.capabilities.scoped.as_ref() == Some(&scope) {
            return;
        }
        let path = format!("sessions/{}/capabilities", self.id());
        let token = Zeroizing::new(token.to_owned());
        let wire = wire.clone();
        let (tx, rx) = oneshot::channel();
        let task = tokio::spawn(async move {
            let response = wire
                .request(&path, None, Some(&token), 200)
                .await
                .and_then(|bytes| Ok(yiwocode_protocol::http::decode(1, &bytes)?));
            let _ = tx.send(response);
        });
        let menu = &mut self.coding.capabilities;
        menu.scoped = Some(scope);
        menu.report = None;
        menu.pending = Some(Pending { task, rx });
        menu.cursor = None;
    }

    pub(in crate::tui) fn poll_capabilities(&mut self) -> bool {
        let menu = &mut self.coding.capabilities;
        let Some(pending) = &mut menu.pending else {
            return false;
        };
        let result = match pending.rx.try_recv() {
            Err(oneshot::error::TryRecvError::Empty) => return false,
            Ok(Ok(data)) => decode(data, self.replay.snapshot()),
            Ok(Err(Error::Denied | Error::Status(403))) => Some(Report {
                message: tr(
                    "Access denied. Check project access.",
                    "权限不足。请核对项目权限。",
                ),
                ready: false,
                literal: false,
                observed: vec![],
                entries: Vec::new(),
            }),
            _ => None,
        };
        menu.pending = None;
        menu.report = result;
        menu.cursor = None;
        true
    }

    pub(in crate::tui) fn slash_open(&self) -> bool {
        let menu = &self.coding.capabilities;
        menu.details
            || (!menu.closed
                && self.editor_active()
                && slash::query(&self.draft, self.caret()).is_some())
    }

    fn slash_items(&self) -> Vec<&'static str> {
        let Some(prefix) = slash::query(&self.draft, self.caret()) else {
            return vec![];
        };
        let mut items = vec!["status"];
        if self.position.delivery.is_none()
            && self.position.uncertain.is_none()
            && self.snapshot().active_turn.is_none()
        {
            for (feature, name) in [
                ("agent.delegate", "subagent"),
                ("session.compact.start", "compact"),
            ] {
                if self.coding.capabilities.has(feature) {
                    items.push(name);
                }
            }
        }
        items.retain(|name| name.starts_with(prefix));
        items
    }

    pub(super) fn slash_hint(&self) -> Option<String> {
        if !self.slash_open() {
            return None;
        }
        let items = self.slash_items();
        let cursor = self.coding.capabilities.cursor;
        let choices = items
            .iter()
            .enumerate()
            .map(|(i, n)| {
                let description = match *n {
                    "status" => tr("YiwoCode · capabilities", "YiwoCode · 能力"),
                    "subagent" => tr("Pi · task", "Pi · 任务"),
                    _ => tr("Codex · compress context", "Codex · 压缩上下文"),
                };
                format!(
                    "{}/{n} {description}",
                    if cursor == Some(i) { ">" } else { "" }
                )
            })
            .collect::<Vec<_>>()
            .join("  ");
        let hint = if self.coding.capabilities.pending.is_some() {
            tr("Checking…", "检查中…")
        } else if items.is_empty() {
            tr("Unavailable · /status", "不可用 · /status")
        } else {
            tr("↑↓ · Tab · Esc", "↑↓ · Tab · Esc")
        };
        Some(format!("{choices}  {hint}"))
    }

    pub(super) fn slash_key(&mut self, event: &Event) -> Option<Command> {
        if self.coding.capabilities.details {
            self.coding.capabilities.detail_key(event);
            return Some(Command::Stay);
        }
        if self.coding.capabilities.refusal
            && (matches!(event, Event::Paste(_))
                || matches!(event,Event::Key(k) if matches!(k.code,Key::Char(_)|Key::Backspace|Key::Delete) && k.kind!=KeyEventKind::Release))
        {
            self.coding.capabilities.refusal = false;
            self.notice.clear();
        }
        if !self.coding.at_editor() {
            return None;
        }
        let Event::Key(k) = event else {
            self.coding.capabilities.closed = false;
            self.coding.capabilities.cursor = None;
            return None;
        };
        if k.kind != KeyEventKind::Press || !k.modifiers.is_empty() {
            return None;
        }
        if self.slash_open() {
            let items = self.slash_items();
            let menu = &mut self.coding.capabilities;
            match k.code {
                Key::Esc => {
                    menu.closed = true;
                    menu.cursor = None;
                    return Some(Command::Stay);
                }
                Key::Down | Key::Up if !items.is_empty() => {
                    let down = k.code == Key::Down;
                    menu.cursor = Some(
                        menu.cursor
                            .map_or(if down { 0 } else { items.len() - 1 }, |i| {
                                (i + if down { 1 } else { items.len() - 1 }) % items.len()
                            }),
                    );
                    return Some(Command::Stay);
                }
                Key::Tab | Key::Enter if k.code == Key::Tab || menu.cursor.is_some() => {
                    let Some(&name) = items.get(menu.cursor.unwrap_or_default()) else {
                        return Some(Command::Stay);
                    };
                    if k.code == Key::Enter && name == "status" {
                        menu.open();
                        return Some(Command::Stay);
                    }
                    if k.code == Key::Enter && name == "compact" && self.draft.trim() == "/compact"
                    {
                        menu.cursor = None;
                        return Some(Command::Compact);
                    }
                    let space = |c: char| c.is_whitespace() || c == '\u{feff}';
                    let token = self.draft.trim_start_matches(space);
                    let suffix = &token[token.find(space).unwrap_or(token.len())..];
                    let prefix = if name == "subagent" {
                        ""
                    } else {
                        &self.draft[..self.draft.len() - token.len()]
                    };
                    let separator = if name == "subagent" && !suffix.starts_with(' ') {
                        " "
                    } else {
                        ""
                    };
                    let replacement = format!("{prefix}/{name}{separator}{suffix}");
                    if replacement.len() <= 8192 {
                        self.draft = replacement;
                        self.position.caret = None;
                    }
                    menu.cursor = None;
                    return Some(Command::Stay);
                }
                _ => (),
            }
        }
        self.coding.capabilities.closed = false;
        self.coding.capabilities.cursor = None;
        None
    }

    pub(super) fn grok_draft_only(&self) -> Option<&'static str> {
        let state = self.snapshot();
        let menu = &self.coding.capabilities;
        if !super::grok(state)
            || state.active_turn.is_some()
            || state.through_seq == 0
            || menu.has("turn.start")
        {
            return None;
        }
        Some(if menu.report.as_ref().is_some_and(|r| r.ready) {
            tr(
                "Draft kept. Start a new session for new work.",
                "草稿已保留。新任务请新建会话。",
            )
        } else if menu.pending.is_some() || menu.scoped.is_none() {
            tr("Draft kept. Checking Grok…", "草稿已保留。正在检测 Grok…")
        } else {
            tr(
                "Draft kept. Recheck /status.",
                "草稿已保留。请用 /status 复查。",
            )
        })
    }
    pub(super) fn slash_submit(&mut self, action: Command) -> Command {
        if !matches!(action, Command::Send) {
            return action;
        }
        if self.grok_draft_only().is_some() && self.draft.trim() != "/status" {
            return Command::Stay;
        }
        let menu = &mut self.coding.capabilities;
        let draft = self.draft.trim();
        if draft == "/status" {
            menu.open();
            return Command::Stay;
        }
        if let Some(report) = &menu.report
            && !report.ready
        {
            menu.refusal = true;
            self.notice = format!("{} · /status", report.message);
            return Command::Stay;
        }
        if draft == "/compact" && menu.has("session.compact.start") {
            menu.refusal = true;
            self.notice = tr(
                "Choose /compact with ↓ Enter or Tab actions. Nothing sent.",
                "请按 ↓ Enter 选择 /compact 或用 Tab 操作。未发送。",
            )
            .into();
            return Command::Stay;
        }
        if self.draft.starts_with("/subagent ")
            && pi(self.replay.snapshot())
            && menu.has("agent.delegate")
            && self.position.delivery.is_none()
        {
            if !slash::delegation(&self.draft) {
                menu.refusal = true;
                self.notice = tr(
                    "Enter a task after /subagent.",
                    "请在 /subagent 后输入任务。",
                )
                .into();
                return Command::Stay;
            }
            return action;
        }
        match slash::resolve(&self.draft, &[], None) {
            Route::Text(_)
                if !(draft.starts_with('!')
                    && (super::grok(self.replay.snapshot())
                        || super::acp(self.replay.snapshot()))) =>
            {
                return action;
            }
            Route::Literal(_) if menu.report.as_ref().is_some_and(|v| v.literal) => return action,
            _ => (),
        }
        menu.refusal = true;
        self.notice = if menu.pending.is_some() {
            tr(
                "Checking capabilities. Draft kept.",
                "检查能力中，草稿已保留。",
            )
        } else {
            tr(
                "Command unavailable. Check /status or edit the draft. Nothing sent.",
                "该命令不可用。请用 /status 核对或修改草稿。未发送。",
            )
        }
        .into();
        Command::Stay
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crossterm::event::KeyEvent;
    use serde_json::json;
    fn key(code: Key) -> Event {
        Event::Key(KeyEvent::new(code, KeyModifiers::NONE))
    }
    #[test]
    fn opening_status_rechecks_a_failed_background_lookup_once() {
        let scope = (
            "session".to_owned(),
            7,
            "waiting_input".to_owned(),
            Some("first".to_owned()),
        );
        let mut menu = Menu {
            scoped: Some(scope.clone()),
            ..Menu::default()
        };
        menu.open();
        assert!(menu.scoped.is_none());
        menu.scoped = Some(scope.clone());
        menu.enable("extension.ui.select");
        menu.open();
        assert_eq!(menu.scoped, Some(scope));
        assert!(menu.has("extension.ui.select"));
    }

    #[test]
    fn tab_preserves_multiline_arguments_and_paste_does_not_compact() {
        let mut room = super::super::tests::room(1, "");
        room.coding.capabilities.enable("session.compact.start");
        room.draft = " /com\n  日本語".into();
        room.position.caret = Some(5);
        assert!(matches!(
            room.slash_key(&key(Key::Tab)),
            Some(Command::Stay)
        ));
        assert_eq!(room.draft, " /compact\n  日本語");
        assert!(matches!(room.slash_submit(Command::Send), Command::Stay));
        room.draft = "/compact".into();
        assert!(matches!(room.slash_submit(Command::Send), Command::Stay));
        assert!(matches!(
            room.slash_key(&key(Key::Tab)),
            Some(Command::Stay)
        ));
        assert!(matches!(
            room.slash_key(&key(Key::Down)),
            Some(Command::Stay)
        ));
        assert!(matches!(
            room.slash_key(&key(Key::Enter)),
            Some(Command::Compact)
        ));
        assert!(matches!(
            room.slash_key(&key(Key::Esc)),
            Some(Command::Stay)
        ));
        assert!(!room.slash_open());
        assert_eq!(room.draft, "/compact");
    }
    #[test]
    fn never_reuse_a_report_for_a_different_room_binding_turn_or_profile() {
        let room = super::super::tests::room(1, "");
        let yes = json!({"state":"available"});
        let data = json!({"sessionId":"session","bindingId":"b","profileId":"codex","profileRevision":1,"revision":1,
        "state":"idle","generation":"a".repeat(64),"status":"ready","model":"model","effort":"low","literal":true,
        "capabilityCatalog":{"mode":"native","features":{"turn.start":{"reported":yes,"integration":yes,"effective":yes}}}});
        assert!(decode(data.clone(), room.snapshot()).is_some());
        for field in [
            "generation",
            "sessionId",
            "bindingId",
            "profileId",
            "profileRevision",
            "revision",
            "model",
            "effort",
            "state",
            "status",
        ] {
            let mut other = data.clone();
            other[field] = json!("changed");
            assert!(decode(other, room.snapshot()).is_none(), "{field}");
        }
    }
}
