//! A terminal subset of Markdown. Links and HTML remain inert text. Offsets
//! refer to the message, independent of folding, reflow and page boundaries.
use super::{
    editor::wrapped,
    tr,
    view::{Line, ROWS, Rows, push},
};
use crate::tui::screen::{Tone, clean};
use std::sync::Arc;

const COPY_LIMIT: usize = 32 * 1024;

pub(super) fn append(rows: &mut Rows, line: Line, text: &str, width: usize) {
    let mut remaining = usize::MAX;
    bounded(rows, line, text, width, &mut remaining);
}

pub(super) fn bounded(
    rows: &mut Rows,
    line: Line,
    text: &str,
    width: usize,
    remaining: &mut usize,
) -> bool {
    let text = clean(text);
    for range in wrapped(&text, width) {
        if *remaining == 0 {
            return false;
        }
        *remaining -= 1;
        let mut part = line.clone();
        part.text = if range.len() > width * ROWS {
            tr("… Oversized row omitted", "… 过长的行已省略").into()
        } else {
            text[range.clone()].to_owned()
        };
        part.offset += range.start;
        push(rows, part);
    }
    true
}

fn inline(line: &str) -> (String, Tone) {
    let mut tone = Tone::Text;
    let mut text = String::new();
    let hashes = line.bytes().take_while(|b| *b == b'#').count();
    let mut rest = if (1..=6).contains(&hashes) && line[hashes..].starts_with(' ') {
        tone = Tone::Heading;
        &line[hashes + 1..]
    } else if line.starts_with("- ") || line.starts_with("* ") || line.starts_with("+ ") {
        text.push_str("• ");
        &line[2..]
    } else if let Some(quote) = line.strip_prefix("> ") {
        text.push_str("│ ");
        tone = Tone::Detail;
        quote
    } else {
        line
    };
    while let Some(index) = rest.find(['*', '`']) {
        text.push_str(&rest[..index]);
        rest = &rest[index..];
        let delimiter = if rest.starts_with("**") {
            "**"
        } else if rest.starts_with('`') {
            "`"
        } else {
            text.push('*');
            rest = &rest[1..];
            continue;
        };
        rest = &rest[delimiter.len()..];
        if let Some((span, tail)) = rest.split_once(delimiter) {
            text.push_str(span);
            if delimiter == "**" {
                tone = Tone::Heading;
            }
            rest = tail;
        } else {
            text.push_str(delimiter);
        }
    }
    text.push_str(rest);
    (text, tone)
}

fn copyable(body: &str) -> Option<Arc<str>> {
    if body.len() > COPY_LIMIT || body.trim().is_empty() {
        return None;
    }
    let normalized = body.replace("\r\n", "\n");
    let visible = normalized.replace(['\t', '\n'], " ");
    (clean(&visible) == visible).then(|| Arc::from(normalized))
}

fn fence(line: &str) -> Option<(&str, &str)> {
    let line = line.trim_start();
    let marker = *line.as_bytes().first()?;
    if !matches!(marker, b'`' | b'~') {
        return None;
    }
    let count = line.bytes().take_while(|c| *c == marker).count();
    (count >= 3).then(|| line.split_at(count))
}

pub(super) fn message(rows: &mut Rows, id: &str, text: &str, width: usize, base_offset: usize) {
    let mut offset = 0;
    let mut lines = text.split_inclusive('\n');
    let base = Line::new(id, 1);
    while let Some(chunk) = lines.next() {
        let mut line = base.clone();
        line.offset = base_offset + offset;
        offset += chunk.len();
        let raw = chunk.trim_end_matches(['\r', '\n']);
        let Some((marker, language)) = fence(raw) else {
            let (text, tone) = inline(raw);
            line.tone = tone;
            append(rows, line, &text, width);
            continue;
        };
        let start = offset;
        let mut end = text.len();
        let mut complete = false;
        for chunk in lines.by_ref() {
            let prev = offset;
            offset += chunk.len();
            if chunk.trim().starts_with(marker)
                && chunk.trim().bytes().all(|c| c == marker.as_bytes()[0])
            {
                end = prev;
                complete = true;
                break;
            }
        }
        let body = &text[start..end];
        if complete {
            line.block = copyable(body);
        }
        let label = if line.block.is_some() {
            tr("Ctrl+Y copy", "Ctrl+Y 复制")
        } else if complete {
            tr("Select manually", "手动选择")
        } else {
            tr("Incomplete", "未闭合")
        };
        line.tone = Tone::Detail;
        append(
            rows,
            line.clone(),
            &format!("┌ {}  ·  {label}", language.trim()),
            width,
        );
        line.tone = Tone::Code;
        line.offset = base_offset + start;
        for chunk in body.split_inclusive('\n') {
            let code = chunk.trim_end_matches(['\r', '\n']).replace('\t', "    ");
            append(rows, line.clone(), &code, width);
            line.offset += chunk.len();
        }
        if complete {
            line.tone = Tone::Detail;
            append(rows, line, "└─", width);
        }
    }
}
