//! Only screen commands may contain terminal control bytes.
use crate::Error;
use crate::presentation::{Theme, current};
use crossterm::{
    cursor::{Hide, MoveTo, Show},
    event::{DisableBracketedPaste, EnableBracketedPaste},
    execute, queue,
    style::{Attribute, Color, Print, SetAttribute, SetBackgroundColor, SetForegroundColor},
    terminal::{self, Clear, ClearType, EnterAlternateScreen, LeaveAlternateScreen},
};
use std::io::{self, Write};
use unicode_width::UnicodeWidthChar;

pub(super) struct Screen {
    active: bool,
}

impl Screen {
    pub fn open() -> Result<Self, Error> {
        terminal::enable_raw_mode()?;
        let mut guard = Self { active: true };
        if let Err(primary) = execute!(
            io::stdout(),
            EnterAlternateScreen,
            EnableBracketedPaste,
            Hide
        ) {
            return match guard.restore() {
                Ok(()) => Err(primary.into()),
                Err(cleanup) => Err(Error::TerminalCleanup(
                    Box::new(primary.into()),
                    Box::new(cleanup),
                )),
            };
        }
        Ok(guard)
    }

    pub fn restore(&mut self) -> Result<(), Error> {
        if !self.active {
            return Ok(());
        }
        let output = execute!(
            io::stdout(),
            SetAttribute(Attribute::Reset),
            Show,
            DisableBracketedPaste,
            LeaveAlternateScreen
        );
        match (output, terminal::disable_raw_mode()) {
            (Err(a), Err(b)) => {
                return Err(Error::TerminalCleanup(
                    Box::new(a.into()),
                    Box::new(Error::Restore(b)),
                ));
            }
            (Err(e), _) | (_, Err(e)) => return Err(Error::Restore(e)),
            _ => (),
        }
        self.active = false;
        Ok(())
    }

    pub fn prompt(&self) -> io::Result<()> {
        execute!(
            io::stdout(),
            Clear(ClearType::All),
            MoveTo(0, 0),
            Show,
            DisableBracketedPaste
        )
    }
}

impl Drop for Screen {
    fn drop(&mut self) {
        let _ = self.restore();
    }
}

fn visible(text: &str, width: usize) -> String {
    let mut remaining = width;
    text.chars()
        .map(|ch| match ch {
            '\u{061c}'
            | '\u{200e}'..='\u{200f}'
            | '\u{2028}'..='\u{202e}'
            | '\u{2066}'..='\u{206f}' => '�',
            c if c.is_control() => '�',
            c => c,
        })
        .take_while(|ch| {
            if let Some(next) = remaining.checked_sub(ch.width().unwrap_or(1)) {
                remaining = next;
                true
            } else {
                false
            }
        })
        .collect()
}

// Consent views wrap complete labels and escaped data at a minimum width of two cells.
pub(super) fn wrap(rows: &mut Vec<String>, line: &str, width: usize) {
    let mut remaining = width;
    let mut row = String::new();
    for c in line.chars() {
        let n = c.width().unwrap_or(1);
        if remaining < n {
            rows.push(std::mem::take(&mut row));
            remaining = width;
        }
        row.push(c);
        remaining -= n;
    }
    rows.push(row);
}

pub(super) struct Frame {
    pub width: usize,
    pub height: usize,
    pub title: String,
    pub rows: Vec<String>,
    pub keys: String,
}

impl Frame {
    pub fn new() -> io::Result<Self> {
        let (cols, lines) = terminal::size()?;
        Ok(Self {
            width: usize::from(cols.saturating_sub(3)),
            height: usize::from(lines.saturating_sub(4)),
            title: String::new(),
            rows: vec![],
            keys: String::new(),
        })
    }

    pub fn draw(self) -> io::Result<()> {
        self.draw_marked(&[])
    }

    pub(super) fn draw_marked(self, marks: &[(Option<Color>, bool)]) -> io::Result<()> {
        let mut out = io::stdout().lock();
        let preferences = current();
        let palette = match (preferences.plain, preferences.theme) {
            (true, _) | (_, Theme::System) => None,
            (_, Theme::Light) => Some((Color::Black, Color::White)),
            (_, Theme::Dark) => Some((Color::White, Color::Black)),
        };
        let colors = |out: &mut io::StdoutLock<'_>| -> io::Result<()> {
            if let Some((fg, bg)) = palette {
                queue!(out, SetForegroundColor(fg), SetBackgroundColor(bg))?;
            }
            Ok(())
        };
        colors(&mut out)?;
        queue!(
            out,
            Hide,
            EnableBracketedPaste,
            Clear(ClearType::All),
            MoveTo(1, 0),
            SetAttribute(Attribute::Bold),
            Print(visible(&format!("YIWO   /   {}", self.title), self.width)),
            SetAttribute(Attribute::Reset)
        )?;
        for (i, line) in self.rows.iter().take(self.height).enumerate() {
            if i == 0 || i <= marks.len() {
                colors(&mut out)?;
            }
            queue!(out, MoveTo(1, 2 + i as u16))?;
            if let Some((color, selected)) = marks.get(i) {
                if !preferences.plain
                    && let Some(color) = color
                {
                    queue!(
                        out,
                        SetAttribute(Attribute::Bold),
                        SetForegroundColor(*color)
                    )?;
                }
                if *selected {
                    queue!(out, SetAttribute(Attribute::Reverse))?;
                }
            }
            queue!(out, Print(visible(line, self.width)))?;
            if i < marks.len() {
                queue!(out, SetAttribute(Attribute::Reset))?;
            }
        }
        colors(&mut out)?;
        queue!(
            out,
            MoveTo(1, self.height as u16 + 3),
            SetAttribute(Attribute::Reverse),
            Print(visible(&self.keys, self.width)),
            SetAttribute(Attribute::Reset)
        )?;
        out.flush()
    }
}

#[test]
fn terminal_clip_controls_and_wide_text() {
    assert_eq!(visible("文\x1b\u{9b}\u{202e}\n本", 7), "文����");
}
