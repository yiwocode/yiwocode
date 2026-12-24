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
use unicode_segmentation::UnicodeSegmentation;
use unicode_width::UnicodeWidthStr;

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

pub(super) fn clean(text: &str) -> String {
    text.chars()
        .map(|ch| match ch {
            '\u{061c}'
            | '\u{200e}'..='\u{200f}'
            | '\u{2028}'..='\u{202e}'
            | '\u{2066}'..='\u{206f}' => '�',
            c if c.is_control() => '�',
            c => c,
        })
        .collect()
}

pub(super) fn visible(text: &str, width: usize) -> String {
    let text = clean(text);
    let mut remaining = width;
    let mut end = 0;
    for glyph in text.graphemes(true) {
        let Some(n) = remaining.checked_sub(glyph.width()) else {
            break;
        };
        remaining = n;
        end += glyph.len();
    }
    let mut text = text;
    text.truncate(end);
    text
}

pub(super) fn column(text: &str, width: usize) -> String {
    let mut result = if text.width() > width && width > 0 {
        format!("{}…", visible(text, width - 1))
    } else {
        visible(text, width)
    };
    result.push_str(&" ".repeat(width.saturating_sub(result.width())));
    result
}

// Consent views wrap complete labels and escaped data at a minimum width of two cells.
pub(super) fn wrap(rows: &mut Vec<String>, line: &str, width: usize) {
    let mut remaining = width;
    let mut row = String::new();
    for glyph in clean(line).graphemes(true) {
        let n = glyph.width();
        if remaining < n && !row.is_empty() {
            rows.push(std::mem::take(&mut row));
            remaining = width;
        }
        row.push_str(glyph);
        remaining = remaining.saturating_sub(n);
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
    pub(super) fn setup_heading_width(&self) -> usize {
        self.width.saturating_sub("YiwoCode   /   ".len())
    }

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
        self.paint(marks, false, 0..0, &[])
    }

    pub(super) fn draw_review(self, marks: &[(Option<Color>, bool)]) -> io::Result<()> {
        self.paint(marks, true, 0..usize::MAX, &[])
    }

    pub(super) fn draw_setup(self) -> io::Result<()> {
        self.paint(&[], true, 0..usize::MAX, &[])
    }

    pub(super) fn draw_focused(self, rows: std::ops::Range<usize>) -> io::Result<()> {
        self.paint(&[], true, rows, &[])
    }

    pub(super) fn draw_editor(self, caret: usize, tones: &[Tone]) -> io::Result<()> {
        self.paint(&[], true, caret..caret.saturating_add(1), tones)
    }

    fn paint(
        self,
        marks: &[(Option<Color>, bool)],
        setup: bool,
        focus_rows: std::ops::Range<usize>,
        tones: &[Tone],
    ) -> io::Result<()> {
        let mut out = io::stdout().lock();
        let preferences = current();
        let theme = preferences.effective_theme();
        let rgb = |r, g, b| Color::Rgb { r, g, b };
        let accent = rgb(255, 140, 71);
        let ink = rgb(37, 38, 41);
        let paper = rgb(252, 250, 245);
        let palette = match (preferences.plain, theme) {
            (true, _) | (_, Theme::System) => None,
            (_, Theme::Light) if setup => Some((ink, paper)),
            (_, Theme::Dark) if setup => Some((paper, rgb(39, 40, 42))),
            (_, Theme::Light) => Some((Color::Black, Color::White)),
            (_, Theme::Dark) => Some((Color::White, Color::Black)),
        };
        let colors = |out: &mut io::StdoutLock<'_>| -> io::Result<()> {
            if let Some((fg, bg)) = palette {
                queue!(out, SetForegroundColor(fg), SetBackgroundColor(bg))?;
            }
            Ok(())
        };
        let bar = |text: &str, width: usize| {
            let mut line = visible(text, width);
            if setup {
                let used: usize = line.width();
                line.push_str(&" ".repeat(width.saturating_sub(used)));
            }
            line
        };
        colors(&mut out)?;
        queue!(
            out,
            Hide,
            EnableBracketedPaste,
            Clear(ClearType::All),
            MoveTo(1, 0)
        )?;
        let brand = if setup { "YiwoCode" } else { "YIWO" };
        if setup && palette.is_some() {
            queue!(out, SetForegroundColor(ink), SetBackgroundColor(accent))?;
        }
        queue!(
            out,
            SetAttribute(Attribute::Bold),
            Print(bar(&format!("{brand}   /   {}", self.title), self.width)),
            SetAttribute(Attribute::Reset)
        )?;
        let roomy = setup
            && self.width >= 117
            && self.height >= 32
            && self.rows.len() < self.height
            && self.rows.iter().all(|line| line.width() + 3 <= self.width);
        for (i, line) in self.rows.iter().take(self.height).enumerate() {
            if setup || i == 0 || i <= marks.len() {
                colors(&mut out)?;
            }
            let start = if roomy {
                MoveTo(4, 3 + i as u16)
            } else {
                MoveTo(1, 2 + i as u16)
            };
            queue!(out, start)?;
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
            if let Some(tone) = tones.get(i) {
                let text = visible(line, self.width);
                let light = theme == Theme::Light;
                let color = match tone {
                    Tone::Heading => Some(if light {
                        rgb(153, 64, 8)
                    } else {
                        rgb(255, 156, 93)
                    }),
                    Tone::Add => Some(if light {
                        rgb(21, 112, 67)
                    } else {
                        rgb(122, 211, 160)
                    }),
                    Tone::Remove => Some(if light {
                        rgb(174, 38, 46)
                    } else {
                        rgb(255, 141, 150)
                    }),
                    Tone::Detail => Some(if light {
                        rgb(83, 87, 101)
                    } else {
                        rgb(192, 190, 189)
                    }),
                    _ => None,
                };
                if !preferences.plain
                    && let Some(color) = color
                {
                    queue!(out, SetForegroundColor(color))?;
                }
                if matches!(tone, Tone::Heading) {
                    queue!(out, SetAttribute(Attribute::Bold))?;
                }
                if matches!(tone, Tone::Code) {
                    code(&mut out, &text, light, preferences.plain)?;
                } else {
                    queue!(out, Print(text))?;
                }
                queue!(out, SetAttribute(Attribute::Reset))?;
                continue;
            }
            let focus = setup && focus_rows.contains(&i) && line.starts_with("> ");
            if setup && (focus || i == 0 || line.starts_with("! ") || line.starts_with("─  ")) {
                queue!(out, SetAttribute(Attribute::Bold))?;
                if palette.is_some() {
                    let (text, highlight) = if theme == Theme::Light {
                        (rgb(153, 64, 8), rgb(255, 236, 217))
                    } else {
                        (rgb(255, 156, 93), rgb(81, 54, 34))
                    };
                    queue!(out, SetForegroundColor(text))?;
                    if focus {
                        queue!(out, SetBackgroundColor(highlight))?;
                    }
                } else if focus {
                    queue!(out, SetAttribute(Attribute::Reverse))?;
                }
            }
            queue!(
                out,
                Print(if focus {
                    bar(line, if roomy { self.width - 3 } else { self.width })
                } else {
                    visible(line, self.width)
                })
            )?;
            if setup || i < marks.len() {
                queue!(out, SetAttribute(Attribute::Reset))?;
            }
        }
        colors(&mut out)?;
        queue!(
            out,
            MoveTo(1, self.height as u16 + 3),
            SetAttribute(Attribute::Reverse),
            Print(bar(&self.keys, self.width)),
            SetAttribute(Attribute::Reset)
        )?;
        out.flush()
    }
}

#[test]
fn terminal_clip_controls_and_wide_text() {
    assert_eq!(visible("文\x1b\u{9b}\u{202e}\n本", 7), "文����");
}

#[test]
fn terminal_never_splits_an_emoji_sequence() {
    let emoji = "👩‍💻";
    assert_eq!(visible(&format!("{emoji}a"), 2), emoji);
    let mut rows = Vec::new();
    wrap(&mut rows, &format!("a{emoji}"), 2);
    assert_eq!(rows, ["a", emoji]);
}

#[derive(Clone, Copy, Default, PartialEq, Eq, Debug)]
pub(super) enum Tone {
    #[default]
    Text,
    Heading,
    Add,
    Remove,
    Detail,
    Code,
}

// The terminal sees only clipped, sanitized spans. Highlight common source
// tokens without turning a language tag or native text into an escape.
fn code(out: &mut impl Write, line: &str, light: bool, plain: bool) -> io::Result<()> {
    let mut rest = line;
    while let Some(first) = rest.chars().next() {
        let (n, emphasis) = if rest.starts_with("//") || rest.starts_with('#') {
            (rest.len(), Some(Color::DarkGrey))
        } else if matches!(first, '"' | '\'') {
            let mut escape = false;
            let end = rest[1..].find(|c| {
                let closed = c == first && !escape;
                escape = !escape && c == '\\';
                closed
            });
            (
                end.map_or(rest.len(), |n| n + 2),
                Some(if light {
                    Color::DarkGreen
                } else {
                    Color::Green
                }),
            )
        } else if first.is_alphanumeric() || first == '_' {
            let n = rest
                .find(|c: char| !c.is_alphanumeric() && c != '_')
                .unwrap_or(rest.len());
            let color = if first.is_ascii_digit() {
                Some(if light {
                    Color::DarkMagenta
                } else {
                    Color::Magenta
                })
            } else if matches!(
                &rest[..n],
                "fn" | "fun"
                    | "let"
                    | "mut"
                    | "class"
                    | "def"
                    | "return"
                    | "import"
                    | "from"
                    | "public"
                    | "pub"
                    | "const"
                    | "struct"
                    | "enum"
                    | "impl"
                    | "use"
                    | "function"
                    | "type"
                    | "interface"
                    | "export"
                    | "if"
                    | "else"
                    | "match"
                    | "for"
                    | "while"
                    | "true"
                    | "false"
                    | "null"
                    | "async"
                    | "await"
                    | "var"
                    | "in"
            ) {
                Some(if light { Color::DarkBlue } else { Color::Cyan })
            } else {
                None
            };
            (n, color)
        } else {
            (first.len_utf8(), None)
        };
        let (token, tail) = rest.split_at(n);
        if let Some(color) = emphasis {
            queue!(out, SetAttribute(Attribute::Bold))?;
            if !plain {
                queue!(out, SetForegroundColor(color))?;
            }
            queue!(out, Print(token), SetAttribute(Attribute::NormalIntensity))?;
            if !plain {
                let ink = match current().effective_theme() {
                    Theme::Light => Color::Rgb {
                        r: 37,
                        g: 38,
                        b: 41,
                    },
                    Theme::Dark => Color::Rgb {
                        r: 252,
                        g: 250,
                        b: 245,
                    },
                    Theme::System => Color::Reset,
                };
                queue!(out, SetForegroundColor(ink))?;
            }
        } else {
            queue!(out, Print(token))?;
        }
        rest = tail;
    }
    Ok(())
}

#[cfg(unix)]
#[test]
fn code_spans_survive_plain_mode_and_cannot_print_native_controls() {
    let source = visible("fn demo() { let x = 12; } // \x1b]52;c;secret\x07", 77);
    for light in [false, true] {
        for plain in [false, true] {
            let mut bytes = Vec::new();
            code(&mut bytes, &source, light, plain).unwrap();
            let text = String::from_utf8(bytes).unwrap();
            assert!(text.contains("\x1b[1m") && text.contains("demo()"));
            assert!(!text.contains("\x1b]52;") && !text.contains('\x07'));
            assert_eq!(
                text.contains("\x1b[38;"),
                !plain && !crossterm::style::Colored::ansi_color_disabled()
            );
        }
    }
}
