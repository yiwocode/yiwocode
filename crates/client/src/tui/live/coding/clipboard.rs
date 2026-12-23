//! Only an explicit fresh confirmation can issue a terminal clipboard write.
//! The preview is transient and can only contain complete, safe code blocks.
use super::{Command, Editor, Frame, Key, editor::wrapped, tr};
use std::{
    io::{self, Write},
    sync::Arc,
};

#[derive(Clone)]
pub(super) struct Block {
    pub(super) item: Arc<str>,
    pub(super) code: Arc<str>,
}

pub(super) struct Selection {
    blocks: Vec<Block>,
    index: usize,
    page: usize,
    pages: usize,
}

impl Selection {
    pub(super) fn visible(editor: &Editor) -> Option<Self> {
        let mut blocks: Vec<Block> = Vec::new();
        for row in editor.rows.iter().skip(editor.start).take(editor.shown) {
            if let Some(code) = &row.block
                && blocks
                    .last()
                    .is_none_or(|last| !Arc::ptr_eq(&last.code, code))
            {
                blocks.push(Block {
                    item: row.item.clone(),
                    code: code.clone(),
                });
            }
        }
        let index = blocks.len().checked_sub(1)?;
        Some(Self {
            blocks,
            index,
            page: 0,
            pages: 0,
        })
    }

    pub(super) fn input(&mut self, key: Key, confirmed: bool) -> Command {
        match key {
            Key::Esc => return Command::Back,
            Key::Left | Key::Up => {
                self.index = self.index.saturating_sub(1);
                self.page = 0;
            }
            Key::Right | Key::Down => {
                self.index = (self.index + 1).min(self.blocks.len() - 1);
                self.page = 0;
            }
            Key::PageUp => self.page = self.page.saturating_sub(1),
            Key::PageDown => self.page = (self.page + 1).min(self.pages.saturating_sub(1)),
            Key::Enter if confirmed => return Command::Copy(self.blocks[self.index].clone()),
            _ => (),
        }
        Command::Stay
    }

    pub(super) fn render(&mut self, frame: &mut Frame) -> bool {
        let code = self.blocks[self.index].code.replace('\t', "    ");
        let height = frame.height.max(1);
        let rows: Vec<_> = wrapped(&code, frame.width.max(2)).collect();
        self.pages = rows.len().div_ceil(height);
        self.page = self.page.min(self.pages - 1);
        frame.title = ui_format!(
            "Copy code · {}/{} · Page {}/{}",
            "复制代码 · {}/{} · 第 {}/{} 页",
            self.index + 1,
            self.blocks.len(),
            self.page + 1,
            self.pages
        );
        frame.rows.extend(
            rows.into_iter()
                .skip(height * self.page)
                .take(height)
                .map(|range| code[range].to_owned()),
        );
        frame.keys = tr(
            " Enter copy (OSC 52)   ← → block   PgUp/PgDn read   Esc back",
            " Enter 复制 (OSC 52)   ← → 选代码块  PgUp/PgDn 翻页   Esc 返回",
        )
        .into();
        frame.height > 0 && frame.width >= 22
    }
}

pub(super) fn write(code: &str) -> io::Result<()> {
    let mut out = io::stdout().lock();
    let payload = data_encoding::BASE64.encode(code.as_bytes());
    write!(out, "\x1b]52;c;{payload}\x07")?;
    out.flush()
}
