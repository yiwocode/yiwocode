//! Personal alerts are metadata. Only a fresh session can offer a decision.
use super::{Desk, Error, Frame, Key, Panel, Prompts, Wire, live::Room};
use crate::notifications::{Alert, Kind, Page};
use crate::presentation::text as tr;
use crate::tui::event;
use crossterm::event::{Event, KeyEventKind, KeyModifiers};
use serde_json::Value;
use std::time::{Duration, Instant};
use unicode_width::UnicodeWidthStr;

struct Inbox {
    data: Page,
    cursor: Option<String>,
    index: Option<usize>,
    notice: &'static str,
}

impl Inbox {
    async fn load(wire: &Wire, token: &str, cursor: Option<String>) -> Result<Self, Error> {
        let (cursor, data) = match wire.notifications(token, cursor.as_deref()).await {
            Err(Error::Status(404)) if cursor.is_some() => {
                (None, wire.notifications(token, None).await?)
            }
            other => (cursor, other?),
        };
        Ok(Self {
            index: (!data.items.is_empty()).then_some(0),
            data,
            cursor,
            notice: "",
        })
    }

    fn selected(&self) -> Option<&Alert> {
        self.data.items.get(self.index?)
    }

    async fn refresh(&mut self, wire: &Wire, token: &str) -> Result<(), Error> {
        let mut next = Self::load(wire, token, self.cursor.clone()).await?;
        next.index = self
            .selected()
            .and_then(|item| next.data.items.iter().position(|n| n.id == item.id));
        next.notice = if next.index.is_none() && !next.data.items.is_empty() {
            tr("List changed. Select an alert.", "列表已更新，请重新选择。")
        } else {
            self.notice
        };
        *self = next;
        Ok(())
    }

    async fn draw(&self, wire: &Wire, token: &str) -> Result<bool, Error> {
        let mut frame = Frame::new()?;
        frame.title = ui_format!(
            "Notifications   {} @ {}",
            "通知   {} @ {}",
            wire.user,
            wire.address
        );
        let unread = self.data.items.iter().filter(|item| !item.read).count();
        let count = self.data.items.len();
        frame.rows.push(ui_format!(
            "─  This page · {unread} unread / {count} total",
            "─  本页未读 {unread} / 全部 {count}"
        ));
        frame.rows.push(self.notice.into());
        if count == 0 {
            frame.rows.push(tr("No notifications", "暂无通知").into());
        }
        let capacity = frame.height.saturating_sub(6);
        let offset = (self.index.unwrap_or_default() + 1).saturating_sub(capacity);
        let mut visible = false;
        for (i, item) in self
            .data
            .items
            .iter()
            .enumerate()
            .skip(offset)
            .take(capacity)
        {
            let selected = self.index == Some(i);
            let mark = if selected { ">" } else { " " };
            let mut row = format!("{mark} {}", item.summary());
            if let Some(sid) = &item.session_id {
                row.push_str(&format!("  #{sid:.6}"));
            }
            if selected {
                visible = row.width() <= frame.width;
            }
            frame.rows.push(row);
        }
        if let Some(item) = self.selected() {
            let id = &item.id;
            frame
                .rows
                .push(ui_format!("─  Notification #{id}", "─  通知 #{id}"));
            if let Some(sid) = &item.session_id {
                let title = match wire.session_summary(token, sid).await {
                    Ok(summary) => summary.title,
                    Err(Error::Missing | Error::Status(404)) => {
                        tr("Check session access", "请核对会话权限").into()
                    }
                    Err(error) => return Err(error),
                };
                frame.rows.push(ui_format!(
                    "─  Session #{sid:.8} · {title}",
                    "─  会话 #{sid:.8} · {title}"
                ));
            }
            frame.rows.push(
                tr(
                    "  Opening a request does not decide it.",
                    "  打开请求不会执行操作。",
                )
                .into(),
            );
        }
        frame.keys = if !visible && self.index.is_some() {
            tr(" Enlarge terminal   Esc back ", " 请放大终端   Esc 返回 ")
        } else {
            tr(
                " j/k move   Enter open   m mark read   r latest   ] older   Esc back   q quit ",
                " j/k 移动   Enter 打开   m 标为已读   r 最新   ] 更早   Esc 返回   q 退出 ",
            )
        }
        .into();
        frame.draw_setup()?;
        Ok(visible)
    }
}

async fn matches(wire: &Wire, token: &str, item: &Alert, room: &Room) -> Result<bool, Error> {
    let state = room.snapshot();
    let seq = item.seq.ok_or(Error::Protocol)?;
    let revision = item.revision.ok_or(Error::Protocol)?;
    if seq > state.through_seq || revision > state.revision {
        return Err(Error::Protocol);
    }
    let (kind, key, prompt, turn) = match item.kind {
        Kind::Approval => {
            let [prompt] = state.approvals.as_slice() else {
                return Ok(false);
            };
            if !prompt.can_respond {
                return Ok(false);
            }
            (
                "approval.requested",
                "approvalId",
                &prompt.approval_id,
                &prompt.turn_id,
            )
        }
        Kind::Input => {
            let [prompt] = state.inputs.as_slice() else {
                return Ok(false);
            };
            (
                "input.requested",
                "inputId",
                &prompt.input_id,
                &prompt.turn_id,
            )
        }
        _ => return Ok(true),
    };
    let path = format!(
        "sessions/{}/events?epoch={}&afterSeq={}&limit=1",
        room.id(),
        state.epoch.as_str(),
        seq - 1
    );
    let raw = wire.request(&path, None, Some(token), 200).await?;
    let data: Value = yiwocode_protocol::http::decode(1, &raw)?;
    let event = &data["items"][0];
    if data["serverId"] != wire.server
        || data["sessionId"] != room.id()
        || data["epoch"] != state.epoch.as_str()
        || data["throughSeq"] != seq
        || data["items"].as_array().is_none_or(|v| v.len() != 1)
        || event["kind"] != "event"
        || event["version"] != 1
        || event["seq"] != seq
        || event["sessionId"] != room.id()
    {
        return Err(Error::Protocol);
    }
    Ok(data["highSeq"] == state.through_seq
        && state.state.as_str() == "active"
        && state
            .active_turn
            .as_ref()
            .is_some_and(|active| &active.turn_id == turn)
        && event["type"] == kind
        && event["turnId"] == turn.as_str()
        && event["payload"]["revision"] == revision
        && event["payload"][key] == prompt.as_str())
}

impl Desk {
    pub(super) async fn summary(&mut self) -> Result<String, Error> {
        let wire = Wire::new(self.target()?);
        let session = self.book.session(&wire.server, &wire.user)?;
        let token = session.token().ok_or(Error::Denied)?;
        let (wire, token) = crate::vault::for_read(&wire, token).await?;
        let (page, projects) = tokio::time::timeout(std::time::Duration::from_millis(600), async {
            tokio::try_join!(
                wire.notifications(&token, None),
                wire.request("projects?limit=1", None, Some(&token), 200)
            )
        })
        .await
        .map_err(Error::Timeout)??;
        #[derive(serde::Deserialize)]
        struct Page {
            items: Vec<crate::projects::Project>,
        }
        let projects: Page = yiwocode_protocol::http::decode(1, &projects)?;
        self.has_projects = Some(!projects.items.is_empty());
        let unread = page.items.iter().filter(|a| !a.read).count();
        Ok(ui_format!(
            "Notifications   {unread} unread on latest page",
            "通知   最近一页有 {unread} 条未读"
        ))
    }

    pub(super) async fn inbox(&mut self, prompts: &mut Prompts) -> Result<bool, Error> {
        let wire = Wire::new(self.target()?);
        let mut session = self.book.session(&wire.server, &wire.user)?;
        let token = session.token().ok_or(Error::Denied)?;
        let mut list = Inbox::load(&wire, token, None).await?;
        let mut next = Instant::now() + Duration::from_secs(2);
        'view: loop {
            let visible = list.draw(&wire, token).await?;
            loop {
                prompts.check().await?;
                if Instant::now() >= next {
                    list.refresh(&wire, token).await?;
                    next = Instant::now() + Duration::from_secs(2);
                    continue 'view;
                }
                if event::poll(Duration::ZERO)? {
                    break;
                }
                tokio::time::sleep(Duration::from_millis(24)).await;
            }
            let Event::Key(k) = event::read()? else {
                continue;
            };
            if k.kind != KeyEventKind::Press {
                continue;
            }
            if k.code == Key::Char('c') && k.modifiers.contains(KeyModifiers::CONTROL) {
                return Ok(true);
            }
            if !k.modifiers.is_empty() {
                continue;
            }
            list.notice = "";
            match k.code {
                Key::Char('q') => return Ok(true),
                Key::Esc => return Ok(false),
                Key::Down | Key::Char('j') | Key::Up | Key::Char('k')
                    if !list.data.items.is_empty() =>
                {
                    list.index = Some(match list.index {
                        None => 0,
                        Some(i) if matches!(k.code, Key::Up | Key::Char('k')) => {
                            i.saturating_sub(1)
                        }
                        Some(i) => (i + 1).min(list.data.items.len() - 1),
                    });
                }
                Key::Char('r') => list = Inbox::load(&wire, token, None).await?,
                Key::Char(']') if list.data.next_cursor.is_some() => {
                    list = Inbox::load(&wire, token, list.data.next_cursor).await?;
                }
                Key::Char('m') | Key::Enter if visible => {
                    list.refresh(&wire, token).await?;
                    let Some(item) = list.selected() else {
                        continue;
                    };
                    if k.code == Key::Char('m') {
                        wire.mark_read(token, &item.id).await?;
                        list.refresh(&wire, token).await?;
                        continue;
                    }
                    let Some(sid) = &item.session_id else {
                        list.notice = tr("Check your signed-in devices.", "请检查已登录的设备。");
                        continue;
                    };
                    let mut room = Room::open(&wire, token, sid).await?;
                    if !matches(&wire, token, item, &room).await? {
                        list.notice = tr(
                            "Request no longer pending or session changed. Refresh before acting.",
                            "请求已失效或会话已变更。请刷新后再操作。",
                        );
                        continue;
                    }
                    let position = session.position(sid).clone();
                    room.resume(&session.view("", sid).draft, position);
                    if room.coding() {
                        match item.kind {
                            Kind::Approval => room.open_approval(),
                            Kind::Input => room.open_question(),
                            _ => (),
                        }
                    }
                    self.panel = Panel::Room(room);
                    return Ok(false);
                }
                _ => (),
            }
        }
    }
}
