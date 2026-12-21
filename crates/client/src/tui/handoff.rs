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

    pub fn render(&self, frame: &mut Frame, state: &Snapshot) -> bool {
        if let Some(r) = &self.review {
            return r.render(frame, state);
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
        frame.rows.push(format!(
            "Mode  {}    Target  {}",
            match d.mode {
                Mode::Summary => "Summary",
                Mode::Empty => "Empty",
                Mode::Full => "Full",
            },
            d.target_profile_id
        ));
        frame.rows.push(
            tr(
                "p target ID   s Summary   e Empty   f Full   n first message",
                "p 目标 ID   s 摘要   e 空白   f 完整   n 首条消息",
            )
            .into(),
        );
        frame
            .rows
            .push(format!("First  {}", serde_json::json!(d.first_message)));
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
                frame
                    .rows
                    .push(format!("Summary  {}", serde_json::json!(d.summary)));
                frame
                    .rows
                    .push(format!("References  {}", serde_json::json!(d.references)));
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
        frame.keys = tr(" v preview   Esc back ", " v 预览   Esc 返回 ").into();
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
            Key::Char('p') => self.edit = Some((Field::Target, d.target_profile_id.clone())),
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
        let result = if let Some(r) = &self.review {
            match k.code {
                Key::Esc => {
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
                    result.map(|_| Action::Refresh)
                }
                Key::Char('y')
                    if confirmed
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
                Key::Char('v') => {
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
