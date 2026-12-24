//! A local preview never changes the active account until saved.
use super::{
    Desk, Directory, Error, Event, Frame, Key, KeyEventKind, KeyModifiers, Prompts, Wire, event, tr,
};
use crate::presentation::{Preferences, Scope, Theme};
use std::time::Duration;

impl Desk {
    pub(super) async fn preferences(
        &mut self,
        active: &mut Preferences,
        prompts: &mut Prompts,
    ) -> Result<bool, Error> {
        let wire = Wire::new(self.target()?);
        let mut value = *active;
        let mut selected = 0usize;
        let preview = Scope::enter();
        let mut failed = false;
        loop {
            preview.apply(value);
            let mut frame = Frame::new()?;
            frame.title = tr("Appearance and language", "外观与语言").into();
            frame
                .rows
                .push(tr("On this device for this account", "本设备上的当前账号").into());
            frame.rows.push(String::new());
            let labels = [
                tr("Language", "语言"),
                tr("Appearance", "外观"),
                tr("Terminal colors", "终端颜色"),
                tr("Thinking display", "思考显示"),
            ];
            for (i, (label, field)) in labels
                .into_iter()
                .zip(value.fields().into_iter().chain([value.thinking.label()]))
                .enumerate()
            {
                let mark = if i == selected { ">" } else { " " };
                frame.rows.push(format!("{mark} {label}   {field}"));
            }
            frame.rows.push(String::new());
            frame.rows.push(
                tr(
                    "Editor · Enter sends idle text · Ctrl+J inserts a new line",
                    "编辑器 · 空闲时 Enter 发送 · Ctrl+J 换行",
                )
                .into(),
            );
            if failed {
                frame.rows.push(
                    tr(
                        "! Save failed. Check local storage or cancel.",
                        "! 保存失败，请检查本地存储或取消。",
                    )
                    .into(),
                );
            }
            frame.keys = tr(
                " j/k select   h/l change   Enter save   Esc cancel ",
                " j/k 选择   h/l 更改   Enter 保存   Esc 取消 ",
            )
            .into();
            let visible = frame.height >= frame.rows.len() && frame.width >= 48;
            frame.draw_setup()?;
            while !event::poll(Duration::ZERO)? {
                prompts.check().await?;
                tokio::time::sleep(Duration::from_millis(24)).await;
            }
            let Event::Key(key) = event::read()? else {
                continue;
            };
            if key.kind != KeyEventKind::Press {
                continue;
            }
            if key.modifiers == KeyModifiers::CONTROL && key.code == Key::Char('c') {
                return Ok(true);
            }
            if !key.modifiers.is_empty() {
                continue;
            }
            match key.code {
                Key::Esc => return Ok(false),
                Key::Up | Key::Char('k') => selected = selected.saturating_sub(1),
                Key::Down | Key::Char('j') => selected = (selected + 1).min(3),
                Key::Left | Key::Char('h') if selected == 1 => {
                    value.theme = match value.theme {
                        Theme::System => Theme::Dark,
                        Theme::Dark => Theme::Light,
                        Theme::Light => Theme::System,
                    }
                }
                Key::Left | Key::Char('h') if selected == 3 => {
                    value.cycle(5);
                    value.cycle(5);
                }
                Key::Left | Key::Right | Key::Char('h' | 'l') => value.cycle(selected as u8 + 2),
                Key::F(n @ 2..=4) => value.cycle(n),
                Key::Enter if visible => {
                    if Directory::open()
                        .and_then(|dir| dir.save_preferences(&wire, value))
                        .is_ok()
                    {
                        *active = value;
                        return Ok(false);
                    }
                    failed = true;
                }
                _ => (),
            }
        }
    }
}
