//! One reviewed policy change per submission. The server checks authority,
//! revision and a fresh single-use proof together. Never replay a write.
use super::{Desk, Error, Frame, Key, Prompts, Screen, Wire, navigation::command_id};
use crate::presentation::text as tr;
use crate::settings::{FIELDS, Field, Settings, display};
use crossterm::event::{self, Event, KeyEventKind, KeyModifiers};
use serde_json::{Value, json};
use std::time::{Duration, Instant};
use yiwocode_protocol::{
    Text,
    http::{self, ReauthAction, ReauthRequest, ReauthResponse},
};

fn impact(key: &str) -> &'static str {
    match key {
        "activeTurns" | "residentAgents" => tr(
            "New limits can delay work. Active turns keep their slots.",
            "新上限可能延迟任务。运行中的轮次保留名额。",
        ),
        "idleMinutes" => tr(
            "Already idle recoverable agents may be reclaimed on the next check.",
            "下次检查时可能回收已空闲的可恢复 Agent。",
        ),
        "disconnect" | "disconnectGraceSeconds" => tr(
            "Interrupt stops a turn after the last controller leaves and grace ends.",
            "中断模式在最后一个控制端离开且宽限期结束后停止轮次。",
        ),
        "approval" | "approvalTimeoutMinutes" => tr(
            "Deny mode can interrupt a turn on timeout. Existing deadlines stay fixed.",
            "拒绝模式可能在超时后中断轮次，原截止时间不变。",
        ),
        "restart" => tr(
            "History only pauses old work. Resume may dispatch it. Check queues first.",
            "仅历史会暂停旧任务。恢复可能派发旧任务，请先检查队列。",
        ),
        _ => tr("Read only", "只读"),
    }
}

#[derive(Default)]
struct Editor {
    index: usize,
    draft: Option<Value>,
    review: bool,
    notice: &'static str,
}
impl Editor {
    fn field<'a>(&self, view: &'a Settings) -> Result<(&'static str, &'a Field), Error> {
        let key = FIELDS.get(self.index).ok_or(Error::Protocol)?.0;
        Ok((key, view.items.get(key).ok_or(Error::Protocol)?))
    }

    fn proposal(&self, item: &Field) -> Option<Value> {
        let value = self.draft.as_ref()?;
        if !item.editable {
            return None;
        }
        if value.is_null() {
            return (item.source == "administrator").then_some(Value::Null);
        }
        if let (Some(min), Some(max)) = (item.min, item.max) {
            let n = value.as_str()?.parse::<u16>().ok()?;
            return (min..=max).contains(&n).then_some(n.into());
        }
        item.choices
            .iter()
            .any(|c| value == c)
            .then(|| value.clone())
    }

    fn edit(&mut self, key: Key, item: &Field) {
        self.notice = "";
        match key {
            Key::Char('j') | Key::Down | Key::Char('k') | Key::Up => {
                self.index = if matches!(key, Key::Up | Key::Char('k')) {
                    self.index.saturating_sub(1)
                } else {
                    (self.index + 1).min(FIELDS.len() - 1)
                };
                self.draft = None;
            }
            _ if !item.editable => self.notice = tr("Read only", "只读"),
            Key::Char('r') => self.draft = Some(Value::Null),
            Key::Char(c) if c.is_ascii_digit() && item.min.is_some() => {
                let mut digits = self
                    .draft
                    .as_ref()
                    .and_then(Value::as_str)
                    .unwrap_or_default()
                    .to_owned();
                if digits.len() < 5 {
                    digits.push(c);
                    self.draft = Some(digits.into())
                }
            }
            Key::Backspace => self.draft = None,
            Key::Char(' ') if !item.choices.is_empty() => {
                let selected = self.draft.as_ref().unwrap_or(&item.value);
                let next = item
                    .choices
                    .iter()
                    .position(|s| selected == s)
                    .map_or(0, |i| (i + 1) % item.choices.len());
                self.draft = item.choices.get(next).map(|v| Value::from(v.as_str()));
            }
            Key::Enter => {
                self.review = self.proposal(item).is_some();
                if !self.review {
                    self.notice = tr(
                        "Enter a value in range, or reset a saved override.",
                        "输入范围内的值或重置已保存的覆盖。",
                    )
                }
            }
            _ => (),
        }
    }

    fn draw(&self, wire: &Wire, view: &Settings) -> Result<bool, Error> {
        let mut frame = Frame::new()?;
        let (key, item) = self.field(view)?;
        frame.title = ui_format!(
            "Server settings   revision {}",
            "服务设置   版本 {}",
            view.revision
        );
        frame.rows = vec![
            ui_format!("Server {}   {}", "服务 {}   {}", wire.server, wire.address),
            ui_format!("Account {}", "账号 {}", wire.user),
            ui_format!(
                "{} of {}   {key}",
                "{} / {}   {key}",
                self.index + 1,
                FIELDS.len()
            ),
            ui_format!(
                "Saved {} ({})   Effective {}",
                "保存值 {} ({})   生效值 {}",
                display(&item.value),
                item.source,
                display(&item.effective)
            ),
            ui_format!(
                "Default {}   {}",
                "默认值 {}   {}",
                display(&item.default),
                item.range()
            ),
            ui_format!("Applies at {}", "生效时机 {}", item.activation),
        ];
        if let Some(draft) = &self.draft {
            frame.rows.push(if draft.is_null() {
                ui_format!(
                    "Proposed reset to default {}",
                    "拟重置为默认值 {}",
                    display(&item.default)
                )
            } else {
                ui_format!("Proposed {}", "拟修改为 {}", display(draft))
            });
        }
        if self.review {
            if matches!(key, "activeTurns" | "residentAgents") {
                let next = self.proposal(item).ok_or(Error::Protocol)?;
                frame.rows.push(ui_format!(
                    "Projected limit {}",
                    "预计上限 {}",
                    item.projected(&next)?
                ));
            }
            frame.rows.push(impact(key).into());
        }
        frame.rows.push(self.notice.into());
        let fits = frame.rows.len() <= frame.height
            && frame.rows.iter().all(|s| s.len() <= frame.width)
            && frame.title.len() + 12 <= frame.width;
        frame.keys = if !fits {
            tr(" Enlarge terminal   Esc back ", " 请放大终端   Esc 返回 ")
        } else if self.review {
            tr(" y save policy   Esc edit ", " y 保存策略   Esc 编辑 ")
        } else {
            tr(
                " j/k move  digits or Space  r reset  Enter review  Esc home ",
                " j/k 移动  数字或空格  r 重置  Enter 复核  Esc 首页 ",
            )
        }
        .into();
        frame.draw()?;
        Ok(fits && self.review && !event::poll(Duration::ZERO)?)
    }
}

async fn proof(wire: &Wire, token: &str, prompts: &mut Prompts) -> Result<Text, Error> {
    let mut password = prompts.ask(tr("Current password: ", "当前密码：")).await?;
    let password = Text::try_from(std::mem::take(&mut *password))?;
    let mut factor = prompts
        .ask(tr(
            "Factor or recovery code, empty if none: ",
            "验证码或恢复码（没有则留空）：",
        ))
        .await?;
    let action = ReauthAction::Settings;
    let input = if factor.is_empty() {
        ReauthRequest::Password { action, password }
    } else {
        let totp = factor.len() == 6;
        let code = Text::try_from(std::mem::take(&mut *factor))?;
        if totp {
            ReauthRequest::Totp {
                action,
                password,
                code,
            }
        } else {
            ReauthRequest::Recovery {
                action,
                password,
                recovery_code: code,
            }
        }
    };
    prompts.check().await?;
    let raw = wire
        .request(
            "auth/reauth",
            Some(serde_json::to_string(&input)?),
            Some(token),
            200,
        )
        .await?;
    let proof: ReauthResponse = http::decode(http::VERSION, &raw)?;
    let (until, secret) = proof
        .recent_auth
        .as_str()
        .split_once('.')
        .ok_or(Error::Protocol)?;
    if !matches!(proof.action, ReauthAction::Settings)
        || until.parse::<u64>().is_err()
        || secret.len() != 64
        || !secret.bytes().all(|b| b.is_ascii_hexdigit())
    {
        return Err(Error::Protocol);
    }
    Ok(proof.recent_auth)
}

async fn save(
    wire: &Wire,
    token: &str,
    view: &Settings,
    editor: &Editor,
    prompts: &mut Prompts,
) -> Result<Settings, Error> {
    let (key, item) = editor.field(view)?;
    let change = editor.proposal(item).ok_or(Error::Protocol)?;
    let body = json!({"changes":{(key):change}}).to_string();
    let request = command_id()?;
    let recent = proof(wire, token, prompts).await?;
    // Host limits can change across a restart without a settings revision.
    // The fresh proof binds subsequent writes to this listener.
    if wire.settings(token).await? != *view {
        return Err(Error::Conflict);
    }
    prompts.check().await?;
    let result = wire
        .patch_protected(
            "settings",
            token,
            view.revision,
            &request,
            recent.as_str(),
            body,
        )
        .await;
    let verified = result.and_then(|raw| {
        let next = Settings::decode(&raw)?;
        let updated = next.items.get(key).ok_or(Error::Protocol)?;
        if next.revision != view.revision + 1
            || if change.is_null() {
                updated.source != "default"
            } else {
                updated.source != "administrator" || updated.value != change
            }
        {
            return Err(Error::Protocol);
        }
        Ok(next)
    });
    match verified {
        Err(e @ (Error::Conflict | Error::Denied | Error::RateLimited | Error::Status(400))) => {
            Err(e)
        }
        Err(e) => Err(Error::PolicyUnknown(Box::new(e))),
        ok => ok,
    }
}

impl Desk {
    pub(super) async fn policy(
        &mut self,
        screen: &Screen,
        prompts: &mut Prompts,
    ) -> Result<bool, Error> {
        let wire = Wire::new(self.target()?);
        let session = self.book.session(&wire.server, &wire.user)?;
        let token = session.token().ok_or(Error::Denied)?;
        let mut view = wire.settings(token).await?;
        let mut editor = Editor::default();
        let mut next = Instant::now() + Duration::from_secs(2);
        loop {
            let ready = editor.draw(&wire, &view)?;
            loop {
                prompts.check().await?;
                if Instant::now() >= next {
                    // Check access without silently rebasing a reviewed proposal.
                    wire.settings(token).await?;
                    next = Instant::now() + Duration::from_secs(2);
                }
                if event::poll(Duration::ZERO)? {
                    break;
                }
                tokio::time::sleep(Duration::from_millis(24)).await;
            }
            let Event::Key(key) = event::read()? else {
                continue;
            };
            if key.kind != KeyEventKind::Press {
                continue;
            }
            if key.code == Key::Char('c') && key.modifiers.contains(KeyModifiers::CONTROL) {
                return Ok(true);
            }
            if !key.modifiers.is_empty() {
                continue;
            }
            match key.code {
                Key::Char('q') => return Ok(true),
                Key::Esc if editor.review => editor.review = false,
                Key::Esc => return Ok(false),
                Key::Char('y') if ready => {
                    screen.prompt()?;
                    let result = save(&wire, token, &view, &editor, prompts).await;
                    editor.review = false;
                    editor.draft = None;
                    match result {
                        Ok(saved) => {
                            view = saved;
                            editor.notice = tr("Policy saved", "策略已保存")
                        }
                        Err(Error::Conflict) => {
                            view = wire.settings(token).await?;
                            editor.notice = tr(
                                "Conflict. Reloaded current settings. Review again.",
                                "发生冲突。已重新加载设置，请再次复核。",
                            )
                        }
                        Err(Error::Status(400)) => {
                            view = wire.settings(token).await?;
                            editor.notice = tr(
                                "Invalid settings. Check the server limits.",
                                "设置无效。请检查服务端限制。",
                            )
                        }
                        Err(e) => return Err(e),
                    }
                }
                key if !editor.review => editor.edit(key, editor.field(&view)?.1),
                _ => (),
            }
        }
    }
}
