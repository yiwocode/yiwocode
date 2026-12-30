//! Isolated keyboard editor. Never copy the composer, queue or local files.
mod review;

use super::{Error, Frame, Key, Prompts, navigation::command_id};
use crate::inputs::{
    Room,
    handoff::{Consent, Draft, Mode, Ticket},
    visible,
};
use crate::presentation::text as tr;
use crossterm::event::{Event, KeyEventKind, KeyModifiers};
use review::Review;
use serde_json::Value;
use yiwocode_protocol::events::snapshot::Snapshot;

#[derive(Default)]
pub(super) struct Panel {
    draft: Draft,
    edit: Option<(Field, String)>,
    cursor: usize,
    review: Option<Review>,
    notice: String,
    invalid: bool,
    recovery: Option<(u64, String, String)>,
}

enum Field {
    Target,
    Summary,
    First,
    Path,
}

pub(super) enum Action {
    Stay,
    Refresh,
    Back,
    Sent(String),
}

impl Panel {
    pub async fn native(
        room: &Room<'_>,
        prompts: &mut Prompts,
        target: Option<&str>,
    ) -> Result<Self, Error> {
        if let Some(h) = &room.state.handoff {
            let attempt = h
                .attempt_id
                .as_ref()
                .filter(|_| h.state.as_str() == "unknown")
                .ok_or(Error::Conflict)?;
            return Ok(Self {
                recovery: Some((
                    room.state.revision,
                    attempt.as_str().into(),
                    h.target_profile_id.as_str().into(),
                )),
                ..Self::default()
            });
        }
        let (target, model, effort, revision) =
            super::setup::transfer_target(room, prompts, target.ok_or(Error::Conflict)?).await?;
        let mut panel = Self::default();
        panel.draft.target_profile_revision = (target == "rpi").then_some(revision);
        panel.draft.target_profile_id = target;
        panel.draft.target_model = Some(model);
        panel.draft.target_effort = Some(effort);
        Ok(panel)
    }
    // A native destination is fixed when the panel opens. Recheck it before preview
    // so a changed profile cannot form a preview the receiver can no longer accept.
    fn destination_changed(&self, target: &str, model: &str, effort: &str, revision: u64) -> bool {
        self.draft.target_profile_id != target
            || self.draft.target_model.as_deref() != Some(model)
            || self.draft.target_effort.as_deref() != Some(effort)
            || self.draft.target_profile_revision != (target == "rpi").then_some(revision)
    }

    pub fn stale(&mut self, state: &Snapshot) {
        if let Some(r) = &self.review
            && (r.data["revision"] != state.revision || state.handoff.is_none())
        {
            self.review = None;
            self.notice = tr(
                "Preview changed or expired. Review again.",
                "预览已变化或过期。请重新复核。",
            )
            .into();
        }
    }

    pub fn render(&self, frame: &mut Frame, state: &Snapshot, title: &str) -> bool {
        if let Some((revision, attempt, target)) = &self.recovery {
            frame.title = tr("Review uncertain transfer", "核对结果未知的交接").into();
            let ready = *revision == state.revision && frame.width >= 68 && frame.height >= 10;
            frame
                .rows
                .push(format!("{} → {target}", state.binding.profile_id.as_str()));
            frame.rows.push(format!("# {attempt}"));
            for line in [
                tr(
                    "Check the destination. It may already have received the transfer.",
                    "请先核对接收端，内容可能已经送达。",
                ),
                tr(
                    "Closing preserves the original provider and blocks the queue.",
                    "关闭后保留原提供方并阻止队列。",
                ),
                tr(
                    "No resend. The original outcome remains unknown.",
                    "不重发，原结果仍为未知。",
                ),
            ] {
                super::screen::wrap(&mut frame.rows, line, frame.width);
            }
            frame.keys = if ready {
                tr(
                    " y close without retry   Esc back",
                    " y 关闭且不重发   Esc 返回",
                )
            } else {
                tr(" Esc back", " Esc 返回")
            }
            .into();
            return ready;
        }
        if let Some(r) = &self.review {
            return r.render(frame, state, title);
        }
        frame.title = tr("Switch provider", "切换提供方").into();
        if let Some((field, value)) = &self.edit {
            frame.rows.push(
                match field {
                    Field::Target => tr("Target profile ID", "目标配置 ID"),
                    Field::Summary => tr(
                        "Summary text (empty for local generation)",
                        "摘要文本（留空则本地生成）",
                    ),
                    Field::First => tr("First message (optional)", "首条消息（可选）"),
                    Field::Path => tr(
                        "Project path (relative, empty clears)",
                        "项目相对路径（留空清除）",
                    ),
                }
                .into(),
            );
            frame.rows.push(format!("> {}", serde_json::json!(value)));
            frame.keys = if self.invalid {
                tr(
                    " Invalid input or paste. Esc cancel ",
                    " 输入或粘贴无效。Esc 取消 ",
                )
            } else {
                tr(" Enter save   Esc cancel ", " Enter 保存   Esc 取消 ")
            }
            .into();
            return false;
        }
        let d = &self.draft;
        if d.target_model.is_some() {
            review::context(
                &mut frame.rows,
                frame.width,
                state,
                title,
                &d.target_profile_id,
                d.mode,
            );
        } else {
            frame.rows.push(format!(
                "Mode  {}    Target  {}",
                match d.mode {
                    Mode::Summary => "Summary",
                    Mode::Empty => "Empty",
                    Mode::Full => "Full",
                },
                d.target_profile_id
            ));
        }
        if let Some(model) = &d.target_model {
            frame.rows.push(
                tr(
                    "Keep unsent text with Tab → d. Reselect files.",
                    "切换后按 Tab → d 可找回文字，文件需重新选择。",
                )
                .into(),
            );
            frame.rows.push(format!(
                "{} · {}",
                model,
                d.target_effort.as_deref().unwrap_or_default()
            ));
            frame.rows.push(
                tr(
                    "s Summary   e Empty   f Full   n first message",
                    "s 摘要   e 空白   f 完整   n 首条消息",
                )
                .into(),
            );
        } else {
            frame.rows.push(
                tr(
                    "p target ID   s Summary   e Empty   f Full   n first message",
                    "p 目标 ID   s 摘要   e 空白   f 完整   n 首条消息",
                )
                .into(),
            );
        }
        frame.rows.push(ui_format!(
            "First  {}",
            "首条消息  {}",
            d.first_message.as_ref().map_or_else(
                || tr("None", "无").to_owned(),
                |text| serde_json::json!(text).to_string()
            )
        ));
        match d.mode {
            Mode::Empty => frame
                .rows
                .push(tr("No history or summary", "无历史或摘要").into()),
            Mode::Summary => {
                frame.rows.push(
                    tr(
                        "t summary text   r project reference",
                        "t 摘要文本   r 项目引用",
                    )
                    .into(),
                );
                frame.rows.push(ui_format!(
                    "Summary  {}",
                    "摘要  {}",
                    d.summary.as_ref().map_or_else(
                        || tr("Automatic on preview", "预览时自动生成").to_owned(),
                        |text| serde_json::json!(text).to_string()
                    )
                ));
                frame.rows.push(ui_format!(
                    "References  {}",
                    "引用  {}",
                    d.references.as_ref().map_or_else(
                        || tr("None", "无").to_owned(),
                        |paths| serde_json::json!(paths).to_string()
                    )
                ));
            }
            Mode::Full => {
                frame.rows.push(
                    tr(
                        "j/k message   Space toggle in selection order",
                        "j/k 消息   空格按选择顺序切换",
                    )
                    .into(),
                );
                frame.rows.push(ui_format!(
                    "Selected  {}",
                    "已选     {}",
                    d.selection.as_ref().map_or(0, Vec::len)
                ));
                if let Some(m) = state.recent_items.get(self.cursor) {
                    let mark = if d
                        .selection
                        .iter()
                        .flatten()
                        .any(|s| s == m.item_id.as_str())
                    {
                        "[x]"
                    } else {
                        "[ ]"
                    };
                    frame.rows.push(format!(
                        "{mark} {} / {}  {}",
                        self.cursor + 1,
                        state.recent_items.len(),
                        m.item_id.as_str()
                    ));
                    frame.rows.push(format!(
                        "{}  {}",
                        m.role.as_ref().map_or("", |v| v.as_str()),
                        serde_json::json!(m.text)
                    ));
                } else {
                    frame
                        .rows
                        .push(tr("No recent message", "无最近消息").into());
                }
            }
        }
        frame.rows.push(self.notice.clone());
        frame.keys = if d.target_model.is_some() {
            tr(
                " m change scope   y preview   Esc back ",
                " m 切换范围   y 预览   Esc 返回 ",
            )
        } else {
            tr(" v preview   Esc back ", " v 预览   Esc 返回 ")
        }
        .into();
        false
    }

    fn editor(&mut self, event: Event) {
        let Some((field, value)) = &mut self.edit else {
            return;
        };
        match event {
            Event::Key(k) if k.code == Key::Esc => self.edit = None,
            _ if self.invalid => (),
            Event::Key(k) if k.code == Key::Enter => {
                let text = (!value.is_empty()).then(|| std::mem::take(value));
                match field {
                    Field::Target => self.draft.target_profile_id = text.unwrap_or_default(),
                    Field::Summary => self.draft.summary = text,
                    Field::First => self.draft.first_message = text,
                    Field::Path => self.draft.references = text.map(|path| vec![path]),
                }
                self.edit = None;
            }
            Event::Key(k) if k.code == Key::Backspace => {
                value.pop();
            }
            input => {
                let text = match input {
                    Event::Paste(s) => s,
                    Event::Key(k) if let Key::Char(c) = k.code => c.to_string(),
                    _ => return,
                };
                if value.len() + text.len() > 8192
                    || !text.split('\n').all(visible)
                    || (text.contains('\n') && matches!(field, Field::Target | Field::Path))
                {
                    self.invalid = true;
                } else {
                    value.push_str(&text);
                }
            }
        }
    }

    fn select(&mut self, key: Key, s: &Snapshot) {
        let d = &mut self.draft;
        self.notice.clear();
        self.invalid = false;
        match key {
            Key::Char('p') if d.target_model.is_none() => {
                self.edit = Some((Field::Target, d.target_profile_id.clone()))
            }
            Key::Char('n') => {
                self.edit = Some((Field::First, d.first_message.clone().unwrap_or_default()))
            }
            Key::Char('t') if d.mode == Mode::Summary => {
                self.edit = Some((Field::Summary, d.summary.clone().unwrap_or_default()))
            }
            Key::Char('r') if d.mode == Mode::Summary => {
                self.edit = Some((
                    Field::Path,
                    d.references
                        .as_ref()
                        .and_then(|v| v.first())
                        .cloned()
                        .unwrap_or_default(),
                ))
            }
            Key::Char('m') if d.target_model.is_some() => {
                let next = match d.mode {
                    Mode::Summary => 'e',
                    Mode::Empty => 'f',
                    Mode::Full => 's',
                };
                self.select(Key::Char(next), s);
            }
            Key::Char(c @ ('s' | 'e' | 'f')) => {
                let mode = match c {
                    'e' => Mode::Empty,
                    'f' => Mode::Full,
                    _ => Mode::Summary,
                };
                if d.mode != mode {
                    d.mode = mode;
                    d.summary = None;
                    d.references = None;
                    d.selection = None;
                    self.cursor = 0;
                }
            }
            Key::Char('j') | Key::Down if self.cursor + 1 < s.recent_items.len() => {
                self.cursor += 1
            }
            Key::Char('k') | Key::Up => self.cursor = self.cursor.saturating_sub(1),
            Key::Char(' ') if d.mode == Mode::Full => {
                if let Some(item) = s.recent_items.get(self.cursor) {
                    let id = item.item_id.as_str();
                    let list = d.selection.get_or_insert_default();
                    if let Some(pos) = list.iter().position(|v| v == id) {
                        list.remove(pos);
                    } else if list.len() < 20 {
                        list.push(id.into());
                    }
                }
            }
            _ => (),
        }
    }

    pub async fn input(
        &mut self,
        event: Event,
        confirmed: bool,
        room: Room<'_>,
        prompts: &mut Prompts,
    ) -> Result<Action, Error> {
        if self.edit.is_some() {
            self.editor(event);
            return Ok(Action::Stay);
        }
        let Event::Key(k) = event else {
            return Ok(Action::Stay);
        };
        if let Some((rev, attempt, _)) = &self.recovery {
            if k.code == Key::Esc {
                return Ok(Action::Back);
            }
            if k.code == Key::Char('y')
                && k.kind == KeyEventKind::Press
                && k.modifiers == KeyModifiers::NONE
                && confirmed
                && *rev == room.state.revision
            {
                let key = command_id()?;
                prompts.check().await?;
                let result = room.close_unknown(attempt, &key).await;
                let label = match result {
                    Ok(()) => tr("Closed without retry", "已关闭，未重发"),
                    Err(Error::Conflict) => tr(
                        "Attempt changed or still running. Check again.",
                        "尝试已变化或仍在运行，请重新核对。",
                    ),
                    Err(e) => return Err(e),
                };
                return Ok(Action::Sent(format!("{label}   Request {key}")));
            }
            return Ok(Action::Stay);
        }
        let result = if let Some(r) = &self.review {
            match k.code {
                Key::Esc | Key::Char('m')
                    if k.code == Key::Esc || self.draft.target_model.is_some() =>
                {
                    let ticket = Ticket {
                        session_id: self.draft.session_id.clone(),
                        expected_revision: r.data["revision"].as_u64().ok_or(Error::Protocol)?,
                        preview_id: text(&r.data["previewId"])?,
                    };
                    let result = room.cancel(&ticket).await;
                    if result.is_ok() {
                        self.notice = tr("Preview cancelled", "已取消预览").into();
                        if let Some(summary) = r.data["transfer"]["summary"].as_str() {
                            self.draft.summary = Some(summary.into());
                        }
                    }
                    self.review = None;
                    if k.code == Key::Char('m') && result.is_ok() {
                        self.select(k.code, room.state);
                    }
                    result.map(|_| Action::Refresh)
                }
                Key::Char(key)
                    if key == confirmation_key(self.draft.target_model.is_some())
                        && confirmed
                        && k.modifiers == KeyModifiers::NONE
                        && k.kind == KeyEventKind::Press
                        && r.ready()? =>
                {
                    let c = Consent {
                        session_id: self.draft.session_id.clone(),
                        expected_revision: r.data["revision"].as_u64().ok_or(Error::Protocol)?,
                        preview_id: text(&r.data["previewId"])?,
                        confirm_digest: text(&r.data["confirmDigest"])?,
                        request_id: command_id()?,
                    };
                    self.review = None;
                    room.confirm(&c, prompts.check()).await.map(|delivery| {
                        let label = match delivery.state {
                            "completed" => tr("Transfer received", "交接已接收"),
                            "failed" => tr("Transfer failed", "交接失败"),
                            _ => tr("Unknown. Do not resend", "结果未知，切勿重发"),
                        };
                        Action::Sent(format!("{label}   Request {}", c.request_id))
                    })
                }
                _ => {
                    r.navigate(k.code);
                    Ok(Action::Stay)
                }
            }
        } else {
            match k.code {
                Key::Esc => Ok(Action::Back),
                Key::Char('v' | 'y')
                    if k.code == Key::Char('v') || self.draft.target_model.is_some() =>
                {
                    if self.draft.target_model.is_some() {
                        // Never reserve a stale native target; the host must match this selection.
                        match super::setup::transfer_target(
                            &room,
                            prompts,
                            &self.draft.target_profile_id,
                        )
                        .await
                        {
                            Ok((target, model, effort, revision)) => {
                                if self.destination_changed(&target, &model, &effort, revision) {
                                    self.notice = tr(
                                        "Destination changed or unavailable. Check the target and select the provider again.",
                                        "目标已变化或不可用。请核对目标后重新选择提供方。",
                                    )
                                    .into();
                                    return Ok(Action::Stay);
                                }
                            }
                            Err(Error::Status(422) | Error::Conflict) => {
                                self.notice = tr(
                                    "Destination changed or unavailable. Check the target and select the provider again.",
                                    "目标已变化或不可用。请核对目标后重新选择提供方。",
                                )
                                .into();
                                return Ok(Action::Stay);
                            }
                            Err(e) => return Err(e),
                        }
                    }
                    self.draft.session_id = room.state.session_id.as_str().into();
                    self.draft.expected_revision = room.state.revision;
                    room.reserve(&self.draft).await.and_then(|view| {
                        self.review = Some(Review::new(view)?);
                        Ok(Action::Refresh)
                    })
                }
                _ => {
                    self.select(k.code, room.state);
                    Ok(Action::Stay)
                }
            }
        };
        match result {
            Err(Error::ScriptUsage | Error::Status(400)) => {
                self.notice = tr(
                    "Check target, mode and selected content.",
                    "请检查目标、模式和所选内容。",
                )
                .into()
            }
            Err(
                e @ (Error::TransferContent(_)
                | Error::TransferSize(_)
                | Error::PreviewExpired(_)
                | Error::Conflict),
            ) => self.notice = e.localized(),
            other => return other,
        }
        Ok(Action::Refresh)
    }
}
fn text(value: &Value) -> Result<String, Error> {
    value.as_str().map(str::to_owned).ok_or(Error::Protocol)
}

// A held preview key can generate later Press events even after the draw queue is empty.
fn confirmation_key(native: bool) -> char {
    if native { 'c' } else { 'y' }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn changed_native_destination_requires_a_fresh_selection() {
        let mut panel = Panel::default();
        panel.draft.target_profile_id = "rpi".into();
        panel.draft.target_model = Some("local/sample".into());
        panel.draft.target_effort = Some("low".into());
        panel.draft.target_profile_revision = Some(7);
        assert!(!panel.destination_changed("rpi", "local/sample", "low", 7));
        assert!(panel.destination_changed("rpi", "local/sample", "low", 8));
        assert!(panel.destination_changed("rpi", "local/other", "low", 7));
        assert!(panel.destination_changed("rpi", "local/sample", "high", 7));
        assert!(panel.destination_changed("claude", "local/sample", "low", 7));
    }

    #[test]
    fn repeated_preview_keys_cannot_confirm_a_native_transfer() {
        for repeated in ['v', 'y'] {
            assert_ne!(confirmation_key(true), repeated);
        }
        assert_eq!(confirmation_key(true), 'c');
        assert_eq!(confirmation_key(false), 'y');
    }
}
