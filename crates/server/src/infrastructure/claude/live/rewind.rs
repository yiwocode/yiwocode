//! Never infer file restoration from a native success flag. Require a
//! complete verified change set, matching dry run and post-restore reads.
use super::{
    Choice, ClaudeError, Error, Event, Live, Path, Report, Result, ToolStage, Value, Workspace,
    control, json,
};
use crate::domain::{native::safe_label, workspace::valid_path};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::sync::Arc;

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct File {
    path: String,
    before: Option<String>,
    after: String,
}

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct Point {
    message: String,
    files: Vec<File>,
}

fn hash(s: &str) -> String {
    data_encoding::HEXLOWER.encode(&Sha256::digest(s.as_bytes()))
}

fn record(message: &str, report: &Report) -> Option<String> {
    let files = report.continuous()?;
    if files.len() > 32 {
        return None;
    }
    let files = files
        .iter()
        .map(|image| {
            let after = image.after.as_ref()?;
            if image.before.as_ref() == Some(after) {
                return None;
            }
            Some(File {
                path: image.path.clone(),
                before: image.before.as_ref().map(|s| hash(s)),
                after: hash(after),
            })
        })
        .collect::<Option<Vec<_>>>()?;
    let point = Point {
        message: message.into(),
        files,
    };
    let encoded = serde_json::to_string(&point).ok()?;
    (point.valid() && encoded.len() <= 65536).then_some(encoded)
}

impl Point {
    fn valid(&self) -> bool {
        let digest = |s: &str| s.len() == 64 && s.bytes().all(|b| b.is_ascii_hexdigit());
        super::super::uuid(&self.message)
            && !self.files.is_empty()
            && self.files.len() <= 32
            && self.files.iter().enumerate().all(|(i, f)| {
                valid_path(&f.path)
                    && safe_label(&f.path)
                    && f.path
                        .split('/')
                        .all(|p| !p.starts_with('.') && p.trim() == p)
                    && digest(&f.after)
                    && f.before.as_ref().is_none_or(|s| digest(s) && s != &f.after)
                    && !self.files[..i].iter().any(|p| p.path == f.path)
            })
    }

    fn wire(&self, dry: bool) -> Result<Vec<u8>> {
        let mut wire=serde_json::to_vec(&json!({"type":"control_request","request_id":if dry{"preview"}else{"restore"},"request":{"subtype":"rewind_files","user_message_id":self.message,"dry_run":dry}})).map_err(ClaudeError::from)?;
        wire.push(b'\n');
        Ok(wire)
    }

    fn preview(&self, root: &Path, data: &Value) -> Option<String> {
        let paths = data["filesChanged"].as_array()?;
        if !clean(data) || paths.len() != self.files.len() {
            return None;
        }
        let mut text = format!(
            "Claude Code · Restore files from the last checkpoint\nConversation stays unchanged. Other host or shell effects are not undone.\n+{} −{} lines\n",
            data["insertions"].as_u64()?,
            data["deletions"].as_u64()?
        );
        for file in &self.files {
            let path = root.join(&file.path);
            let expected = path.to_str()?;
            if paths
                .iter()
                .filter(|p| p.as_str() == Some(expected))
                .count()
                != 1
            {
                return None;
            }
            let verb = if file.before.is_some() {
                "Restore previous contents"
            } else {
                "Delete newly created file"
            };
            text.push_str(&format!("{verb} · {}\n", file.path));
        }
        (text.len() <= 8192).then_some(text)
    }

    async fn check(self: Arc<Self>, workspace: Workspace, restored: bool) -> Result<Vec<String>> {
        super::checks::read(move || {
            let mut ids = Vec::new();
            for file in &self.files {
                let (id, text) = workspace.approval_source(&file.path)?;
                let expected = if restored {
                    file.before.as_ref()
                } else {
                    Some(&file.after)
                };
                if text.as_ref().map(|s| hash(s)).as_ref() != expected {
                    return Err(Error::Identity);
                }
                ids.push(id);
            }
            Ok(ids)
        })
        .await
    }
}

fn clean(data: &Value) -> bool {
    data["canRewind"] == true
        && data["error"].is_null()
        && ["skippedLinks", "skippedForFailedBackup"]
            .iter()
            .all(|k| data.get(*k).is_none_or(|v| v == 0))
}

enum Phase {
    Idle,
    Preview,
    Checking(String),
    Waiting(Vec<String>),
    Applying,
    Applied,
    Verified,
    Declined,
    Stale,
}

pub(super) struct Restore {
    point: Arc<Point>,
    phase: Phase,
    // The scheduler polls and drops next(). Keep the single blocking read alive.
    checking: Option<tokio::task::JoinHandle<Result<Vec<String>>>>,
}

impl Restore {
    // A control request has no ordinary tool ticket. Even after the disk
    // check we still need EOF and a clean exit before reporting success.
    pub(super) fn unconfirmed_write(&self) -> bool {
        matches!(
            self.phase,
            Phase::Applying | Phase::Applied | Phase::Verified
        )
    }

    pub(super) fn load(raw: Option<String>, choice: Option<&Choice>) -> Result<Option<Self>> {
        if !matches!(choice, Some(Choice::RewindFiles(_))) {
            return Ok(None);
        }
        let point: Point =
            serde_json::from_str(&raw.ok_or(Error::Identity)?).map_err(ClaudeError::from)?;
        if !point.valid() {
            return Err(Error::Identity);
        }
        Ok(Some(Self {
            point: Arc::new(point),
            phase: Phase::Idle,
            checking: None,
        }))
    }

    pub(super) fn start(&mut self, text: &str) -> Result<Vec<u8>> {
        if text != "latest" || !matches!(self.phase, Phase::Idle) {
            return Err(Error::Identity);
        }
        self.phase = Phase::Preview;
        self.point.wire(true)
    }

    pub(super) fn observe(&mut self, frame: &Value, root: &Path) -> Result<()> {
        self.phase = match self.phase {
            Phase::Preview => match self
                .point
                .preview(root, control::response(frame, "preview")?)
            {
                Some(detail) => Phase::Checking(detail),
                None => Phase::Stale,
            },
            Phase::Applying => {
                let data = control::response(frame, "restore")?;
                if !clean(data) || data["skippedLinks"] != 0 {
                    return Err(Error::Identity);
                }
                Phase::Applied
            }
            _ => return Err(Error::Identity),
        };
        Ok(())
    }

    pub(super) fn decision(
        &self,
        key: u64,
        reader: Option<Workspace>,
    ) -> impl Future<Output = bool> + Send + Sync + use<> {
        let selection = match &self.phase {
            Phase::Waiting(ids) if key == 1 => reader.map(|r| (self.point.clone(), r, ids.clone())),
            _ => None,
        };
        async move {
            let Some((point, reader, ids)) = selection else {
                return false;
            };
            matches!(point.check(reader,false).await,Ok(now) if now==ids)
        }
    }

    pub(super) async fn decide(
        &mut self,
        key: u64,
        reader: Option<Workspace>,
        allow: bool,
    ) -> Result<Option<Vec<u8>>> {
        if !matches!(self.phase, Phase::Waiting(_)) || key != 1 {
            return Err(Error::Identity);
        }
        if !allow {
            self.phase = Phase::Declined;
            return Ok(None);
        }
        if !self.decision(key, reader).await {
            return Err(Error::Identity);
        }
        self.phase = Phase::Applying;
        self.point.wire(false).map(Some)
    }
}

impl Live {
    pub(crate) fn restore_point(&self) -> Option<String> {
        record(self.origin.as_deref()?, &self.changes)
    }

    pub(super) async fn advance_restore(&mut self) -> Result<Option<Event>> {
        let Some(restore) = self.restore.as_mut() else {
            return Ok(None);
        };
        let reader = self.reader.clone().ok_or(Error::Identity)?;
        if matches!(restore.phase, Phase::Checking(_) | Phase::Applied) {
            let after = matches!(restore.phase, Phase::Applied);
            let task = restore
                .checking
                .get_or_insert_with(|| tokio::spawn(restore.point.clone().check(reader, after)));
            let verified = task.await?;
            restore.checking = None;
            if let Phase::Checking(detail) = &restore.phase {
                if let Ok(ids) = verified {
                    self.pending.push_back(Event::Approval {
                        optional: None,
                        key: 1,
                        detail: detail.clone(),
                        allow: true,
                    });
                    restore.phase = Phase::Waiting(ids);
                    return Ok(Some(Event::Tool {
                        ordinal: 1,
                        stage: ToolStage::Started("Claude Code"),
                        text: "Review file restoration\n".into(),
                    }));
                }
                restore.phase = Phase::Stale;
            } else {
                verified?;
                restore.phase = Phase::Verified;
            }
        }
        let (event, ok, text) = match restore.phase {
            Phase::Stale => (
                false,
                false,
                "No files restored. Check the native checkpoint and current files.",
            ),
            Phase::Declined => (true, false, "File restoration declined. Files unchanged."),
            Phase::Verified => (true, true, "Files restored and verified on disk."),
            _ => return Ok(None),
        };
        self.input.take();
        use tokio::io::AsyncBufReadExt;
        if !self.output.fill_buf().await?.is_empty() {
            return Err(Error::Identity);
        }
        drop(self.owner.join().await?);
        if event {
            self.pending.push_back(Event::Resolved(1));
        }
        self.pending.push_back(Event::Tool {
            ordinal: 1,
            stage: if !event {
                ToolStage::Snapshot("Claude Code")
            } else if ok {
                ToolStage::Completed(None)
            } else {
                ToolStage::Failed
            },
            text: text.into(),
        });
        self.pending.push_back(if ok {
            Event::Completed(None)
        } else {
            Event::Failed
        });
        self.restore = None;
        Ok(self.pending.pop_front())
    }
}

#[test]
fn claude_restore_requires_every_path_and_refuses_extra_and_skipped_targets() {
    let root = Path::new("/project");
    let p = Point {
        message: "11111111-1111-4111-8111-111111111111".into(),
        files: vec![File {
            path: "notice.txt".into(),
            before: None,
            after: hash("ok"),
        }],
    };
    let path = root.join("notice.txt");
    let mut data = json!({"canRewind":true,"filesChanged":[path],"insertions":0,"deletions":1});
    assert!(
        p.valid()
            && p.preview(root, &data)
                .unwrap()
                .contains("Delete newly created file")
    );
    data["filesChanged"] = json!([path, path]);
    assert!(p.preview(root, &data).is_none());
    data["filesChanged"] = json!([root.join("other")]);
    assert!(p.preview(root, &data).is_none());
    data["filesChanged"] = json!([path]);
    data["skippedForFailedBackup"] = json!(1);
    assert!(p.preview(root, &data).is_none());
    assert!(!clean(&json!({"canRewind":true,"skippedLinks":1})));
}

#[test]
fn claude_restore_interruption_is_uncertain_from_dispatch_through_verified_exit() {
    let mut restore = Restore {
        point: Arc::new(Point {
            message: "11111111-1111-4111-8111-111111111111".into(),
            files: vec![],
        }),
        phase: Phase::Preview,
        checking: None,
    };
    for phase in [
        Phase::Idle,
        Phase::Preview,
        Phase::Checking(String::new()),
        Phase::Waiting(vec![]),
        Phase::Declined,
        Phase::Stale,
    ] {
        restore.phase = phase;
        assert!(!restore.unconfirmed_write());
    }
    restore.phase = Phase::Applying;
    assert!(restore.unconfirmed_write());
    let receipt = json!({"type":"control_response","response":{"request_id":"restore","subtype":"success","response":{"canRewind":true,"skippedLinks":0}}});
    restore.observe(&receipt, Path::new("/atlas")).unwrap();
    assert!(restore.unconfirmed_write());
    restore.phase = Phase::Verified;
    assert!(restore.unconfirmed_write());
}
