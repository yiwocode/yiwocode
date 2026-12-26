//! AGY reports paths without hunks. Compare bounded workspace samples only
//! for files read then edited in this turn. Other writers can contribute.
use crate::{
    domain::native::safe_label,
    infrastructure::{
        coding::{
            Event, ToolStage,
            changes::{Image, Report},
        },
        roots::inputs::Workspace,
    },
};
use std::collections::{BTreeMap, VecDeque};
use tokio::task::JoinHandle;
use zeroize::Zeroizing;

type Sample = (String, bool, Option<Zeroizing<String>>);
#[derive(Default)]
pub(super) struct Review {
    pub reader: Option<Workspace>,
    pending: Option<JoinHandle<Sample>>,
    files: BTreeMap<String, Image>,
    bytes: usize,
    partial: bool,
}

impl Review {
    pub fn start(&mut self, path: String, edit: bool) {
        let Some(reader) = self.reader.clone() else {
            return;
        };
        if edit && !self.files.contains_key(&path) {
            self.partial = true;
            return;
        }
        self.pending = Some(tokio::task::spawn_blocking(move || {
            let sample = reader
                .approval_source(&path)
                .ok()
                .and_then(|(_, s)| s)
                .filter(|s| {
                    s.split('\n')
                        .all(|line| safe_label(&line.replace('\t', " ")))
                });
            (path, edit, sample)
        }));
    }

    pub async fn poll(&mut self) -> Result<(), tokio::task::JoinError> {
        let Some(task) = &mut self.pending else {
            return Ok(());
        };
        let (path, edit, sample) = task.await?;
        self.pending = None;
        let size = sample.as_ref().map_or(0, |s| s.len());
        self.bytes += size;
        if self.bytes > 1024 * 1024
            || sample.is_none()
            || self.files.len() >= 64 && !self.files.contains_key(&path)
        {
            if let Some(image) = self.files.remove(&path) {
                self.partial |= edit || image.after.is_some();
            }
        } else if edit {
            if let Some(image) = self.files.get_mut(&path) {
                image.after = sample;
            }
        } else {
            self.files.entry(path.clone()).or_insert(Image {
                path,
                before: sample,
                after: None,
            });
        }
        Ok(())
    }

    pub fn finish(&mut self, events: &mut VecDeque<Event>) {
        let mut report = Report::default();
        let mut patch = None;
        let mut revision = 0;
        for event in events.iter() {
            if let Event::Tool {
                ordinal,
                stage: ToolStage::Reported(path),
                ..
            } = event
            {
                revision = *ordinal;
                if let Some(file) = self.files.remove(path) {
                    if file.before == file.after || file.after.is_none() {
                        self.partial = true;
                        continue;
                    }
                    patch = report.record(file);
                }
            }
        }
        if let Some(text) = patch {
            // Keep these comparisons distinct from provider-supplied hunks.
            // A review of the actual worktree is required before staging.
            let mut text = text.replace(
                "\nindex ",
                "\nAGY reported path. Workspace diff may include other edits.\nindex ",
            );
            if self.partial {
                text.insert_str(0, "Partial workspace comparison. Review all changes.\n");
            }
            if text.len() <= 32768 {
                events.push_back(Event::Diff {
                    revision: revision.into(),
                    text,
                });
            }
        }
    }
}
