//! A reply can summarize only its own latest complete native diff.
use super::{Entry, Line, Rows, Tone, history, push};

pub(super) fn append_review(rows: &mut Rows, log: &history::History, width: usize, latest: &str) {
    let Some(Entry::Tool { seq, text:patch, truncated:false, result:Some(_), .. }) = log.entries.iter().rev().find(|entry| {
        matches!(entry, Entry::Tool{turn,id,..} if turn == latest && id.strip_prefix(latest).is_some_and(|suffix|suffix.starts_with("-diff-")))
    }) else {return};
    let mut files = Vec::new();
    for chunk in patch.split("\ndiff --git ") {
        let mut headers = chunk.lines().take_while(|s| !s.starts_with("@@ "));
        let old = headers.find_map(|s| s.strip_prefix("--- "));
        let new = headers.next().and_then(|s| s.strip_prefix("+++ "));
        let path = match new {
            Some("/dev/null") => old.and_then(|s| s.strip_prefix("a/")),
            Some(path) => path.strip_prefix("b/"),
            None => None,
        };
        let Some(path) = path.filter(|path| !path.is_empty()) else {
            return;
        };
        files.push((path.trim_end_matches('\t'), chunk));
    }
    let Some((first, excerpt)) = files.first() else {
        return;
    };
    let key = format!("diff:{seq}");
    let mut add = |tone, text: &str| {
        let mut line = Line::new(&key, 0);
        line.row = rows
            .back()
            .filter(|last| last.item == line.item)
            .map_or(0, |last| last.row + 1);
        line.tone = tone;
        line.text = crate::tui::screen::visible(text, width);
        push(rows, line);
    };
    if patch.contains("\nGrok edit excerpt.") {
        add(
            Tone::Heading,
            super::tr(
                "Grok edit excerpts · Check full lines in the worktree",
                "Grok 编辑片段 · 请在工作树中核对完整行",
            ),
        );
    }
    if patch.contains("\nAGY reported path.") {
        add(
            Tone::Heading,
            super::tr(
                "AGY paths · Workspace diff may include other edits",
                "AGY 报告的路径 · 工作区差异可能包含其他编辑",
            ),
        );
    }
    add(Tone::Heading, &format!("  {first}"));
    for row in excerpt
        .lines()
        .skip_while(|s| !s.starts_with("@@ "))
        .take_while(|s| !s.starts_with("diff --git "))
        .filter(|s| s.starts_with(['+', '-']))
        .take(2)
    {
        add(
            if row.starts_with('+') {
                Tone::Add
            } else {
                Tone::Remove
            },
            row,
        );
    }
    if let Some((next, _)) = files.get(1) {
        add(Tone::Heading, &format!("  {next}"));
    }
    let count = files.len();
    let (added, removed) = crate::review::totals(patch);
    add(
        Tone::Heading,
        &ui_format!(
            "  {count} files  +{added} −{removed}    Tab /diff review",
            "  {count} 个文件  +{added} −{removed}    Tab /diff 审阅"
        ),
    );
}

#[cfg(test)]
mod tests {
    use super::*;

    const REMOVED: &str = "diff --git a/a b/a\n--- a/a\n+++ /dev/null\n@@ -1 +0,0 @@\n-old\n";
    const EDITED: &str = "diff --git a/b b/b\n--- a/b\n+++ b/b\n@@ -1 +1 @@\n-before\n+after\n";

    fn patch(text: &str, seq: u64, truncated: bool) -> Entry {
        Entry::Tool {
            turn: "turn".into(),
            id: format!("turn-diff-{seq}"),
            seq,
            name: None,
            text: text.into(),
            truncated,
            result: Some("Completed".into()),
        }
    }

    fn render(entries: Vec<Entry>, latest: &str) -> Vec<String> {
        let mut log = history::History::default();
        log.entries = entries;
        let mut rows = Rows::default();
        append_review(&mut rows, &log, 100, latest);
        rows.into_iter().map(|line| line.text).collect()
    }

    #[test]
    fn review_summary_requires_the_latest_complete_report_for_this_reply() {
        let current = || patch(EDITED, 1, false);
        assert!(!render(vec![current()], "turn").is_empty());
        assert!(render(vec![current()], "later").is_empty());
        assert!(render(vec![current(), patch("", 2, false)], "turn").is_empty());
        assert!(render(vec![current(), patch(EDITED, 2, true)], "turn").is_empty());
    }

    #[test]
    fn review_summary_keeps_deleted_paths_and_excerpts_together() {
        let both = format!("{REMOVED}{EDITED}");
        let rows = render(vec![patch(&both, 1, false)], "turn");
        assert_eq!(rows[..3], ["  a", "-old", "  b"]);
        assert!(rows[3].contains("2 ") && rows[3].contains("+1 −2"));
        let removed = render(vec![patch(REMOVED, 1, false)], "turn");
        assert_eq!(removed[..2], ["  a", "-old"]);
    }
}
