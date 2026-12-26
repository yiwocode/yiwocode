//! While the service is unreachable only local text edits are available.
//! Never feed an offline key to a picker, confirmation or delivery handler.
use super::{Error, Event, Frame, Key, KeyEventKind, KeyModifiers, Room, tr};
use std::time::{Duration, Instant};

impl Room {
    pub(in crate::tui) fn lose_connection(&mut self, error: &Error) -> bool {
        let unavailable = match error {
            Error::Transport(_) | Error::Timeout(_) => true,
            Error::Io(e) => matches!(
                e.kind(),
                std::io::ErrorKind::ConnectionRefused
                    | std::io::ErrorKind::ConnectionReset
                    | std::io::ErrorKind::ConnectionAborted
                    | std::io::ErrorKind::NotConnected
                    | std::io::ErrorKind::BrokenPipe
                    | std::io::ErrorKind::TimedOut
                    | std::io::ErrorKind::NetworkUnreachable
                    | std::io::ErrorKind::HostUnreachable
                    | std::io::ErrorKind::NetworkDown
                    | std::io::ErrorKind::UnexpectedEof
            ),
            _ => false,
        };
        if !unavailable
            || !self.editing
            || self.read_only()
            || !self.editor_active()
            || self.actions.is_some()
            || self.inputs.is_some()
            || self.invalidated
        {
            return false;
        }
        if !self.offline && self.snapshot().through_seq == 0 {
            // The new-session help lists actions which are unavailable offline.
            self.coding.cached = None;
        }
        self.offline = true;
        self.readings.replace(None, true);
        self.coding.thinking = Default::default();
        self.next = Instant::now() + Duration::from_secs(2);
        true
    }

    pub(in crate::tui::live) fn edit_offline(&mut self, event: Event) {
        self.coding.size_hint = None;
        let key = match event {
            Event::Paste(text) => return self.insert_coding(&text),
            Event::Key(k) if k.kind != KeyEventKind::Release => k,
            _ => return,
        };
        match (key.code, key.modifiers) {
            (Key::Char('j'), KeyModifiers::CONTROL) => self.insert_coding("\n"),
            (Key::Char(c), KeyModifiers::NONE | KeyModifiers::SHIFT) if !c.is_control() => {
                self.insert_coding(c.encode_utf8(&mut [0; 4]));
            }
            (
                Key::Left
                | Key::Right
                | Key::Up
                | Key::Down
                | Key::Home
                | Key::End
                | Key::Delete
                | Key::Backspace,
                KeyModifiers::NONE,
            ) => self.move_or_delete(key.code),
            _ => (),
        }
    }

    pub(in crate::tui::live) fn offline_frame(&self, frame: &mut Frame) {
        frame.title = ui_format!("Offline / draft #{:.6}", "离线 / 草稿 #{:.6}", self.id());
        frame.keys = Self::offline_keys().into();
        frame.rows = self.draft_rows(frame.width, frame.height.max(1)).0;
    }

    pub(super) fn offline_keys() -> &'static str {
        tr(
            " Ctrl+R reconnect and check   Ctrl+J newline   Esc connections",
            " Ctrl+R 重连并核对   Ctrl+J 换行   Esc 连接列表",
        )
    }
}
