//! Derive reviewable changes only from the CLI's own matching file images.
//! No second filesystem read and no attribution of arbitrary shell effects.
use super::{Event, GrokError, Outcome, Result, ToolStage, Value, Zeroizing, field};
use crate::{
    domain::native::safe_label,
    infrastructure::coding::changes::{Image, Report},
};
use std::collections::BTreeMap;

#[derive(Default)]
pub(super) struct Edits {
    files: BTreeMap<String, Zeroizing<String>>,
    changes: Report,
    patch: Option<String>,
    partial: bool,
    bytes: usize,
    excerpts: String,
}
fn safe(text: &str) -> bool {
    text.split('\n')
        .all(|line| safe_label(&line.replace('\t', " ")))
}

impl Edits {
    pub fn read(&mut self, path: String, file: &Value) -> Result<()> {
        self.files.remove(&path);
        let text = field(&file["raw_output"])?;
        if file["offset"].is_null()
            && file["total_lines"].as_u64() == Some(text.lines().count() as u64)
            && safe(text)
        {
            self.files.insert(path, Zeroizing::new(text.into()));
        }
        Ok(())
    }

    pub fn apply<'a>(
        &mut self,
        path: Option<String>,
        edit: &'a Value,
        input: &Value,
        block: &Value,
        write: bool,
    ) -> Result<Outcome<'a>> {
        let old = field(&edit["old_string"])?;
        let new = field(&edit["new_string"])?;
        let output = field(&edit["tool_output_for_prompt"])?;
        if block["type"] != "diff"
            || block["path"] != edit["absolute_path"]
            || block["oldText"] != old
            || block["newText"] != new
            || if write {
                input["content"] != new
            } else {
                input["old_string"] != old || input["new_string"] != new
            }
        {
            return Err(GrokError::Protocol);
        }
        let Some(path) = path else {
            self.partial = true;
            return Ok((
                ToolStage::Completed(None),
                "Grok reported an edit outside review scope.".into(),
                output,
            ));
        };
        if self.compare(&path, old, new, write).is_none() {
            self.partial = true;
            if let Some(excerpt) = excerpt(&path, old, new, &block["_meta"]["details"])
                && self.excerpts.len() + excerpt.len() <= 32000
            {
                self.excerpts.push_str(&excerpt);
            }
        }
        Ok((
            ToolStage::Reported(path),
            "Grok reported an edit. Review the worktree.".into(),
            output,
        ))
    }

    fn compare(&mut self, path: &str, old: &str, new: &str, write: bool) -> Option<()> {
        let prior = self.files.remove(path);
        if !safe(new) || !safe(old) || old == new {
            return None;
        }
        let (before, after) = if write {
            (
                (!old.is_empty()).then(|| Zeroizing::new(old.to_owned())),
                new.to_owned(),
            )
        } else {
            let prior = prior?;
            if old.is_empty() || prior.matches(old).count() != 1 {
                return None;
            }
            let after = prior.replacen(old, new, 1);
            (Some(prior), after)
        };
        self.bytes += after.len();
        if self.bytes > 1024 * 1024 {
            return None;
        }
        let after = Zeroizing::new(after);
        self.files.insert(path.into(), after.clone());
        self.patch = self.changes.record(Image {
            path: path.into(),
            before,
            after: Some(after),
        });
        Some(())
    }

    pub fn finish(self) -> Option<Event> {
        let mut text = self.patch.unwrap_or_default();
        if text.len() + self.excerpts.len() <= 32640 {
            text.push_str(&self.excerpts);
        }
        if text.is_empty() {
            return None;
        }
        if self.partial {
            text.insert_str(0, "Partial change report. Review all worktree changes.\n");
        }
        Some(Event::Diff { revision: 1, text })
    }
}

// A follow-up may edit a file read in a previous process. Show the
// reported fragments without a blob index or any staging authority.
fn excerpt(path: &str, old: &str, new: &str, details: &Value) -> Option<String> {
    let [entry] = details.as_array()?.as_slice() else {
        return None;
    };
    if entry["old_string"] != old
        || entry["new_string"] != new
        || old == new
        || !safe(old)
        || !safe(new)
    {
        return None;
    }
    let start = |key: &str| {
        entry[key]
            .as_u64()
            .filter(|n| *n > 0 && *n <= u32::MAX as u64)
    };
    let mut text = format!(
        "diff --git a/{path} b/{path}\nGrok edit excerpt. Partial lines only.\n--- a/{path}\n+++ b/{path}\n@@ -{},{} +{},{} @@\n",
        start("old_line")?,
        old.lines().count(),
        start("new_line")?,
        new.lines().count()
    );
    for (prefix, fragment) in [('-', old), ('+', new)] {
        for line in fragment.lines() {
            text.push(prefix);
            text.push_str(line);
            text.push('\n');
            if text.len() > 15000 {
                return None;
            }
        }
    }
    Some(text)
}
