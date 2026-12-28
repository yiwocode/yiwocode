//! The file picker edits a private working copy. Only the composer can send,
//! after a complete on-screen preview and a fresh target and audience check.
mod picker;
pub(super) mod view;

use super::{
    Command, Error, Event, Focus, Frame, Key, KeyEventKind, KeyModifiers, Lookup, Prompts, Room,
    Snapshot, Wire, command_id, tr, wrap,
};
use crate::{
    inputs::{
        Room as Access,
        composer::{Context, Item, Source, Upload},
        files::Local,
    },
    tui::{inputs::read, review::Scope, setup::capabilities},
    turns::{Intent, Submission},
};

pub(super) enum Panel {
    Unavailable,
    Unresolved {
        request: String,
        message: bool,
        uploads: bool,
    },
    Pick(Box<picker::Picker>),
    Effort {
        models: Vec<(String, Vec<String>)>,
        current: usize,
        index: usize,
    },
    Manage {
        index: usize,
        delete: bool,
    },
    Review {
        start: usize,
        page: usize,
        end: bool,
        width: usize,
    },
}

async fn workspace(room: &Access<'_>) -> Result<String, Error> {
    Scope::Session(room.state.session_id.as_str().into())
        .resolve(room.wire, room.token)
        .await
}

async fn local(path: &str) -> Result<Local, Error> {
    let path = path.to_owned();
    tokio::task::spawn_blocking(move || read(&path))
        .await
        .map_err(Error::LocalWorker)?
}

impl Room {
    pub(super) async fn open_composer(
        &mut self,
        key: char,
        wire: &Wire,
        token: &str,
        prompts: &mut Prompts,
    ) -> Result<(), Error> {
        let access = Access {
            wire,
            token,
            state: self.snapshot(),
        };
        if super::acp(access.state) {
            self.notice = tr(
                "ACP accepts plain text only. Nothing sent.",
                "ACP 仅接收纯文本。未发送。",
            )
            .into();
            return Ok(());
        }
        if super::grok(access.state) {
            self.notice = tr(
                "Grok accepts plain text only. Choose Codex for files and commands.",
                "Grok 仅接收纯文本。要发送文件或使用命令，请选择 Codex。",
            )
            .into();
            return Ok(());
        }
        if super::agy(access.state) {
            self.notice = tr(
                "AGY accepts plain text only. Choose Codex for files and commands.",
                "AGY 仅接收纯文本。要发送文件或使用命令，请选择 Codex。",
            )
            .into();
            return Ok(());
        }
        if self.menu_flags().project_only
            && !matches!(key, '@' | 'm')
            && !(key == 'h'
                && (super::claude(access.state)
                    || (super::pi(access.state) || super::rpi(access.state)))
                && (self.coding.capabilities.has("reasoning")
                    || self.coding.capabilities.cycle().len() > 1
                    || self.position.context.turn_model.is_some()))
        {
            self.notice = tr("Use @ to include project text.", "使用 @ 发送项目文本。").into();
            return Ok(());
        }
        let ctx = &self.position.context;
        let panel = match key {
            'm' => Panel::Manage {
                index: 0,
                delete: false,
            },
            'h' => {
                let mut models: Vec<_> = if super::pi(access.state) || super::rpi(access.state) {
                    self.coding
                        .capabilities
                        .cycle()
                        .iter()
                        .map(|r| (r.id.clone(), r.efforts.clone()))
                        .collect()
                } else {
                    let ws = workspace(&access).await?;
                    capabilities(&access, &ws, prompts)
                        .await?
                        .into_iter()
                        .take(if super::codex(access.state) {
                            usize::MAX
                        } else {
                            1
                        })
                        .map(|m| (m.id, m.efforts))
                        .collect()
                };
                if models.is_empty() {
                    return Err(Error::Status(422));
                }
                if super::claude(access.state)
                    || (super::pi(access.state) || super::rpi(access.state))
                {
                    let current = access.state.binding.effort.as_ref().map(|s| s.as_str());
                    let levels = &mut models[0].1;
                    if (super::pi(access.state) || super::rpi(access.state))
                        && let Some(at) = levels.iter().position(|v| Some(v.as_str()) == current)
                    {
                        levels.rotate_left(at);
                    }
                    levels.retain(|v| Some(v.as_str()) != current);
                }
                let current = models
                    .iter()
                    .position(|(id, _)| Some(id) == ctx.turn_model.as_ref())
                    .unwrap_or(0);
                let index = models[current]
                    .1
                    .iter()
                    .position(|s| Some(s) == ctx.reasoning.as_ref())
                    .map_or(0, |v| v + 1);
                Panel::Effort {
                    models,
                    current,
                    index,
                }
            }
            _ => Panel::Pick(Box::new(
                picker::Picker::open(&access, ctx, key == 'f', !self.menu_flags().project_only)
                    .await?,
            )),
        };
        self.notice.clear();
        self.coding.focus = Focus::Composer(panel);
        Ok(())
    }

    pub(super) async fn composer_input(
        &mut self,
        event: Event,
        confirmed: bool,
        wire: &Wire,
        token: &str,
        prompts: &mut Prompts,
    ) -> Result<Command, Error> {
        let Focus::Composer(panel) = &mut self.coding.focus else {
            return Ok(Command::Stay);
        };
        let key = match &event {
            Event::Key(k)
                if k.kind == KeyEventKind::Press
                    && k.modifiers.difference(KeyModifiers::SHIFT).is_empty() =>
            {
                k.code
            }
            Event::Paste(_) if matches!(panel, Panel::Pick(_)) => Key::Null,
            _ => return Ok(Command::Stay),
        };
        let access = Access {
            wire,
            token,
            state: self.replay.snapshot(),
        };
        if key == Key::Char('@')
            && (matches!(panel, Panel::Unavailable)
                || matches!(panel, Panel::Pick(p) if p.query.is_empty() && !p.device))
        {
            self.notice.clear();
            self.insert_coding("@");
            return Ok(Command::Back);
        }
        if matches!(panel, Panel::Unavailable) && key != Key::Esc {
            return Ok(Command::Stay);
        }
        self.notice.clear();
        if key == Key::Esc {
            return Ok(Command::Back);
        }
        let ctx = &mut self.position.context;
        match panel {
            Panel::Unavailable => return Ok(Command::Back),
            Panel::Unresolved { request, .. } => {
                if key == Key::Char('x') && confirmed {
                    let request = request.clone();
                    self.stop_tracking(&request);
                    return Ok(Command::Back);
                }
            }
            Panel::Pick(picker) => {
                if let Some(context) = picker.input(&access, key, event, prompts).await? {
                    *ctx = context;
                    return Ok(Command::Back);
                }
            }
            Panel::Effort {
                models,
                current,
                index,
            } => match key {
                Key::Left | Key::Right => {
                    let step = if key == Key::Left {
                        models.len() - 1
                    } else {
                        1
                    };
                    *current = (*current + step) % models.len();
                    *index = usize::from(*current != 0);
                }
                Key::Up | Key::Down
                    if (super::pi(self.replay.snapshot())
                        || super::codex(self.replay.snapshot())
                        || super::rpi(self.replay.snapshot())) =>
                {
                    let first = usize::from(*current != 0);
                    let last = models[*current].1.len();
                    *index = if key == Key::Down {
                        if *index >= last { first } else { *index + 1 }
                    } else if *index <= first {
                        last
                    } else {
                        *index - 1
                    };
                }
                Key::Up => *index = index.saturating_sub(1),
                Key::Down => *index = (*index + 1).min(models[*current].1.len()),
                Key::Enter => {
                    if (super::claude(self.replay.snapshot())
                        || (super::pi(self.replay.snapshot())
                            || super::rpi(self.replay.snapshot())))
                        && matches!(self.draft.trim(), "/model" | "/effort")
                    {
                        self.draft.clear();
                        self.position.caret = None;
                    }
                    let (name, choices) = &models[*current];
                    ctx.reasoning = index.checked_sub(1).and_then(|i| choices.get(i).cloned());
                    ctx.turn_model =
                        (*current != 0 && ctx.reasoning.is_some()).then(|| name.clone());
                    return Ok(Command::Back);
                }
                _ => (),
            },
            Panel::Review {
                start, page, end, ..
            } => match key {
                Key::Up | Key::PageUp => *start = start.saturating_sub(*page),
                Key::Down | Key::PageDown if !*end => *start += *page,
                Key::Enter if confirmed && *end => return Ok(Command::Reviewed),
                _ => (),
            },
            Panel::Manage { index, delete } => {
                let Some(item) = ctx.items.get_mut(*index) else {
                    return Ok(Command::Back);
                };
                if *delete {
                    if key == Key::Enter && confirmed {
                        *delete = false;
                        prompts.check().await?;
                        access.remove_upload(item).await?;
                        ctx.items.remove(*index);
                        self.notice = tr("Deleted stored attachment.", "已删除服务端附件。").into();
                        return Ok(Command::Back);
                    }
                } else {
                    match key {
                        Key::Up => *index = index.saturating_sub(1),
                        Key::Down => *index = (*index + 1).min(ctx.items.len() - 1),
                        Key::Char('x') => {
                            if matches!(item.upload(), Some(Upload::Stored(_) | Upload::Unknown)) {
                                self.notice = tr(
                                    "Removed from draft only. A stored copy remains readable.",
                                    "仅从草稿移除。服务端副本仍可读取。",
                                )
                                .into();
                            }
                            ctx.items.remove(*index);
                            return Ok(Command::Back);
                        }
                        Key::Char('r')
                            if matches!(
                                item.upload(),
                                Some(Upload::Stored(_) | Upload::Unknown)
                            ) =>
                        {
                            access.lookup_upload(item).await?;
                            self.notice =
                                tr("Storage verified. No bytes resent.", "存储已核对，未重传。")
                                    .into();
                        }
                        Key::Char('d')
                            if matches!(item.upload(), Some(Upload::Stored(_)))
                                && self.position.uncertain.is_none() =>
                        {
                            *delete = true
                        }
                        Key::Enter => return Ok(Command::Back),
                        _ => (),
                    }
                }
            }
        }
        Ok(Command::Stay)
    }

    pub(super) fn composer_error(&mut self, err: Error) -> Result<(), Error> {
        self.notice = match err {
            Error::Denied => return Err(err),
            Error::Io(ref e) if e.kind() == std::io::ErrorKind::Interrupted => return Err(err),
            Error::TransferSize(_) | Error::Status(413) => tr(
                "Limit: 8 files, 256 KiB each, 512 KiB total. Select fewer or smaller files.",
                "最多 8 个，每个 256 KiB，合计 512 KiB。请选择更少或更小的文件。",
            ),
            Error::TransferContent(_)
            | Error::ScriptUsage
            | Error::FileUsage
            | Error::Status(400) => tr(
                "Check the path. Choose a regular UTF-8 text file or PNG up to 256 KiB.",
                "请核对路径。请选择不超过 256 KiB 的常规 UTF-8 文本或 PNG。",
            ),
            Error::UploadUnconfirmed(..) => tr(
                "Storage unknown. Tab /manage then r to check. No automatic retry.",
                "存储结果未知。Tab /manage 后按 r 核对，不会自动重传。",
            ),
            Error::Status(422) => tr(
                "Unsupported input or target unavailable. Check the model and selection.",
                "不支持该输入或目标不可用。请核对模型和选择。",
            ),
            Error::Conflict | Error::PreviewExpired(_) => tr(
                "Target or file changed. Check Tab /manage, remove and reselect.",
                "目标或文件有变化。请在 Tab /manage 中移除并重选。",
            ),
            Error::Status(404) => tr(
                "File or receipt unavailable. Check selection and access. No retry.",
                "文件或回执不可用。请核对选择和权限。未重试。",
            ),
            _ => tr(
                "Could not verify. Check connection, file and access. No retry.",
                "无法核验。请检查连接、文件和访问权限。未重试。",
            ),
        }
        .into();
        Ok(())
    }

    pub(super) async fn prepare(
        &mut self,
        wire: &Wire,
        token: &str,
        lookup: &Lookup,
        prompts: &mut Prompts,
    ) -> Result<Option<Submission>, Error> {
        let state = self.replay.snapshot();
        let access = Access { state, wire, token };
        let ctx = &mut self.position.context;
        if super::plain_input(state)
            || (super::rpi(state)
                && ctx.items.iter().any(Item::device)
                && !self.coding.capabilities.has("input.file"))
        {
            return Err(Error::Status(422));
        }
        if ctx
            .items
            .iter()
            .any(|i| matches!(i.upload(), Some(Upload::Unknown)))
        {
            self.notice = tr(
                "Storage unknown. Tab /manage then r to check. No automatic retry.",
                "存储结果未知。Tab /manage 后按 r 核对，不会自动重传。",
            )
            .into();
            return Ok(None);
        }
        let payload = ctx.payload(&self.draft, true)?;
        if let Err(e) = lookup.command(state.revision, Intent::Composed(&payload)) {
            if !matches!(e, Error::ScriptUsage) {
                return Err(e);
            }
            self.coding.size_hint = Some(tr(
                "Command exceeds 16 KiB. Shorten text or remove files. No new upload.",
                "请求超过 16 KiB。请缩短文字或移除文件。未新增上传。",
            ));
            return Ok(None);
        }
        let ws = workspace(&access).await?;
        let models = capabilities(&access, &ws, prompts).await?;
        let model = if let Some(id) = &ctx.turn_model {
            if !super::codex(state)
                && (!(super::pi(state) || super::rpi(state))
                    || !self
                        .coding
                        .capabilities
                        .cycle()
                        .iter()
                        .skip(1)
                        .any(|r| &r.id == id))
            {
                return Err(Error::Status(422));
            }
            models
                .iter()
                .find(|m| &m.id == id)
                .ok_or(Error::Status(422))?
        } else {
            &models[0]
        };
        if ctx
            .reasoning
            .as_ref()
            .is_some_and(|s| !model.efforts.contains(s))
            || ctx.items.iter().any(|i| i.info.media_type == "image/png")
                && !model.inputs.iter().any(|s| s == "image")
        {
            return Err(Error::Status(422));
        }
        let mut pending = Vec::new();
        for (i, item) in ctx.items.iter_mut().enumerate() {
            match item.upload() {
                Some(Upload::Pending) => {
                    let file = local(&item.path)
                        .await
                        .map_err(|e| Error::PreviewExpired(Box::new(e)))?;
                    item.check(&file)?;
                    pending.push((i, file));
                }
                Some(Upload::Stored(_)) => access.lookup_upload(item).await?,
                Some(Upload::Unknown) => return Err(Error::Conflict),
                None => (),
            }
        }
        access.verify_references(&ctx.items).await?;
        let fresh = access.file_snapshot().await?;
        let now = fresh.snapshot();
        if state.epoch != now.epoch
            || state.binding != now.binding
            || state.revision != now.revision
            || !super::enabled(now)
            || now.active_turn.is_some()
            || now.handoff.is_some()
        {
            return Err(Error::Conflict);
        }
        if !ctx.items.is_empty() {
            let readers = access.audience().await?;
            if ctx.audience.as_ref() != Some(&readers) {
                ctx.audience = Some(readers);
                self.notice = tr(
                    "Readers changed. Review before sending. No new upload.",
                    "读者已变化，请核对后再发送。未新增上传。",
                )
                .into();
                return Ok(None);
            }
            for (i, file) in pending {
                prompts.check().await?;
                access
                    .store(&mut ctx.items[i], &file, readers.revision)
                    .await?;
            }
        }
        lookup
            .command(
                state.revision,
                Intent::Composed(&ctx.payload(&self.draft, false)?),
            )
            .map(Some)
    }
}

#[cfg(test)]
mod tests {
    use super::super::{
        history::Entry,
        tests::{render, room},
    };
    use super::*;
    use crate::{
        connections::{SessionDrafts, SubmittedDraft},
        inputs::{composer::Audience, files::Info},
    };
    use crossterm::event::KeyEvent;

    fn context() -> Context {
        let mut ctx = Context {
            reasoning: Some("high".into()),
            audience: Some(Audience {
                site: "host:9876".into(),
                owner: "alice".into(),
                others: vec!["bob".into()],
                revision: 7,
            }),
            ..Context::default()
        };
        let project = Item {
            path: "same.txt".into(),
            source: Source::Project {
                lines: None,
                version: "1".repeat(64),
            },
            info: Info {
                name: "same.txt".into(),
                media_type: "text/plain".into(),
                size: 10,
                sha256: "2".repeat(64),
            },
            sample: "project-marker".into(),
        };
        let device = Item {
            path: "device/same.txt".into(),
            source: Source::Device {
                key: "3".repeat(32),
                upload: Upload::Pending,
            },
            info: Info {
                sha256: "4".repeat(64),
                ..project.info.clone()
            },
            sample: "device-marker".into(),
        };
        ctx.push(project).unwrap();
        ctx.push(device).unwrap();
        ctx
    }

    #[test]
    fn destination_versions_sources_and_readers_survive_switch_and_resize() {
        let mut before = room(3, "Hello");
        before.position.scope = Some(before.scope());
        before.position.context = context();
        before.insert_coding("compare");
        let mut after = room(4, "updated");
        after.resume(&before.draft, before.position.clone());
        for (width, height) in [(117, 32), (77, 20)] {
            let frame = render(&mut after, width, height);
            let visible = frame.rows.join("\n");
            for marker in [
                "host:9876",
                "host / root",
                "codex / model",
                "11111111",
                "44444444",
                "device-marker",
                "project-marker",
                "alice, bob",
                "high",
                "> compare▏",
            ] {
                assert!(visible.contains(marker), "{marker}");
            }
            assert!(after.coding.context_visible);
            assert!(
                frame
                    .keys
                    .contains(tr("Enter upload and send", "Enter 上传并发送"))
            );
        }
        before.position.scope.as_mut().unwrap().host = Some("different".into());
        let mut changed = room(4, "updated");
        changed.resume(&before.draft, before.position);
        assert!(!changed.position.context.active());
        assert!(changed.draft.is_empty());
        after.position.restrict();
        assert!(!after.position.context.active());
    }

    #[test]
    fn compact_upload_keeps_latest_answer_above_three_files_and_two_draft_lines() {
        let mut room = room(4, "A long answer\nLatest answer");
        room.activity.history.entries.push(Entry::Outcome {
            rate_limited: false,
            context_overflow: false,
            permission_denied: false,
            turn: "turn".into(),
            kind: "turn.completed".into(),
            usage: Some("input 20389 tokens native ".repeat(17)),
        });
        let mut ctx = context();
        let mut image = ctx.items[1].clone();
        image.path = "picture.png".into();
        image.info.name = image.path.clone();
        image.info.media_type = "image/png".into();
        image.sample = "PNG".into();
        ctx.push(image).unwrap();
        room.position.context = ctx;
        room.insert_coding("Review\n漢字 qi");
        let frame = render(&mut room, 77, 20);
        let text = frame.rows.join("\n");
        for marker in [
            "Latest answer",
            "picture.png",
            "device-marker",
            "project-marker",
            "alice, bob",
            "Review",
            "> 漢字 qi▏",
        ] {
            assert!(text.contains(marker), "missing {marker} in {text}");
        }
        assert!(room.coding.context_visible);
        assert!(text.contains("Ctrl+O"));
        room.position.expanded = true;
        room.position.context = Context::default();
        let full = render(&mut room, 77, 20).rows.join("");
        assert!(full.contains("20389 tokens native"));
    }

    #[test]
    fn paged_preview_restarts_after_reflow_and_never_confirms_hidden_readers() {
        let mut room = room(1, "");
        let mut ctx = context();
        ctx.audience.as_mut().unwrap().others = vec!["reader".repeat(18); 20];
        let mut frame = render(&mut room, 77, 20);
        let mut review = Panel::Review {
            start: 80,
            page: 1,
            end: true,
            width: 117,
        };
        assert!(!review.render(&mut frame, &ctx, room.snapshot(), "", 16));
        assert!(frame.rows.iter().any(|s| s.contains("project-marker")));
        assert!(matches!(
            review,
            Panel::Review {
                start: 0,
                end: false,
                ..
            }
        ));
        assert!(frame.keys.contains("PgDn"));
        frame.width = 117;
        frame.height = 32;
        assert!(review.render(&mut frame, &ctx, room.snapshot(), "", 16));
        assert!(
            frame
                .keys
                .contains(tr("Enter upload and send", "Enter 上传并发送"))
        );
    }

    #[test]
    fn proven_refusal_preserves_a_newer_draft_and_restores_matching_context_only() {
        let mut room = room(1, "");
        room.insert_coding("newer");
        room.position.drafts = Some(Box::new(SessionDrafts {
            epoch: "epoch".into(),
            binding: "b".into(),
            saved: Default::default(),
            submitted: Some(SubmittedDraft {
                turn: "turn".into(),
                request: "req".into(),
                text: "earlier".into(),
                context: context(),
            }),
        }));
        room.activity.history.entries.push(Entry::Refused {
            interrupted: false,
            turn: "turn".into(),
            request: "req".into(),
        });
        room.check_submission();
        assert_eq!(room.draft, "newer");
        assert!(!room.position.context.active());
        room.open_menu();
        let key = Event::Key(KeyEvent::new(Key::Char('d'), KeyModifiers::NONE));
        assert!(matches!(room.edit_coding(key, false), Command::Back));
        assert_eq!(room.draft, "earlier");
        assert_eq!(room.position.context.items.len(), 2);
    }

    #[test]
    fn completion_is_for_a_typed_trigger_only() {
        let mut room = room(1, "");
        let key = Event::Key(KeyEvent::new(Key::Char('@'), KeyModifiers::NONE));
        assert!(matches!(
            room.edit_coding(key.clone(), false),
            Command::Open('@')
        ));
        assert!(matches!(
            room.edit_coding(Event::Paste("@file /compact".into()), true),
            Command::Stay
        ));
        assert!(matches!(room.edit_coding(key, false), Command::Stay));
        assert_eq!(room.draft, "@file /compact@");
        room.open_menu();
        let compact = Event::Key(KeyEvent::new(Key::Char('c'), KeyModifiers::NONE));
        assert!(matches!(room.edit_coding(compact, false), Command::Compact));
        assert_eq!(room.draft, "@file /compact@");
    }

    fn uncertain() -> Room {
        let mut room = room(1, "");
        room.insert_coding("original");
        let mut original = context();
        if let Source::Device { upload, .. } = &mut original.items[1].source {
            *upload = Upload::Stored("5".repeat(32));
        }
        room.position.uncertain = Some(Box::new(crate::connections::UncertainTurn {
            control: None,
            request: "req".into(),
            revision: 1,
            message: Some((room.draft.clone(), original.clone())),
        }));
        room.position.context = original;
        room
    }

    #[test]
    fn upload_receipt_and_size_warning_describe_different_actions() {
        let mut room = uncertain();
        room.position.uncertain = None;
        room.edit_coding(Event::Paste("x".repeat(8192)), false);
        let warning = render(&mut room, 117, 32).rows.join("\n");
        assert!(warning.contains(tr("Draft limit reached", "已达草稿长度上限")));
        room.edit_coding(
            Event::Key(KeyEvent::new(Key::Backspace, KeyModifiers::NONE)),
            false,
        );
        let corrected = render(&mut room, 117, 32).rows.join("\n");
        assert!(!corrected.contains(tr("Draft limit reached", "已达草稿长度上限")));
        assert!(corrected.contains(tr("Uploaded", "已上传")));
        assert_eq!(room.draft, "origina");
    }

    fn receipt(state: &'static str, attempted: bool) -> crate::turns::Readback {
        crate::turns::Readback::Turn(crate::turns::Outcome {
            operation: "turn.start".into(),
            state,
            turn: "turn".into(),
            revision: 2,
            attempt: attempted.then(|| "attempt".into()),
        })
    }

    #[test]
    fn late_acceptance_tracks_the_draft_until_dispatch_or_refusal() {
        let mut room = uncertain();
        let context = room.position.context.clone();
        room.reconcile_receipt(Ok(receipt("accepted", false)))
            .unwrap();
        assert!(room.position.uncertain.is_none());
        assert!(room.draft.is_empty() && !room.position.context.active());
        room.activity.history.entries.push(Entry::Refused {
            interrupted: false,
            turn: "turn".into(),
            request: "req".into(),
        });
        room.check_submission();
        assert_eq!(room.draft, "original");
        assert!(room.position.context == context);
    }

    #[test]
    fn a_pre_attempt_failure_or_interruption_keeps_both_drafts() {
        for state in ["failed", "interrupted"] {
            let mut room = uncertain();
            let original = room.position.context.clone();
            room.insert_coding(" edits");
            room.position.context.items.pop();
            let edited = room.position.context.clone();
            room.reconcile_receipt(Ok(receipt(state, false))).unwrap();
            assert_eq!(room.draft, "original edits");
            assert!(room.position.context == edited);
            assert_eq!(room.saved_drafts(), 1);
            room.open_menu();
            let key = Event::Key(KeyEvent::new(Key::Char('d'), KeyModifiers::NONE));
            assert!(matches!(room.edit_coding(key, false), Command::Back));
            assert_eq!(room.draft, "original");
            assert!(room.position.context == original);
            let mut attempted = uncertain();
            attempted
                .reconcile_receipt(Ok(receipt(state, true)))
                .unwrap();
            assert!(attempted.draft.is_empty() && !attempted.position.context.active());
            assert_eq!(attempted.saved_drafts(), 0);
        }
    }

    #[tokio::test(flavor = "current_thread")]
    async fn missing_receipt_allows_only_explicit_local_release_and_keeps_uploads() {
        let target =
            crate::Target::new("local", "http://127.0.0.1:1", &"a".repeat(32), "admin").unwrap();
        let wire = Wire::new(&target);
        let mut prompts = Prompts::open().unwrap();
        let mut room = uncertain();
        let original = room.position.context.clone();
        room.reconcile_receipt(Err(Error::Protocol)).unwrap();
        assert!(!room.composer_open() && room.position.uncertain.is_some());
        room.reconcile_receipt(Err(Error::Status(404))).unwrap();
        assert!(room.composer_open());
        let mut frame = render(&mut uncertain(), 77, 20);
        assert!(room.render_coding(&mut frame));
        assert!(frame.rows.join("").contains("req") && frame.keys.contains('x'));
        for (key, confirmed) in [
            (Key::Enter, true),
            (Key::Char('x'), false),
            (Key::Esc, true),
        ] {
            let key = Event::Key(KeyEvent::new(key, KeyModifiers::NONE));
            room.coding_input(&wire, "", key, confirmed, &mut prompts)
                .await
                .unwrap();
            assert!(room.position.uncertain.is_some());
        }
        assert!(!room.composer_open());
        room.reconcile_receipt(Err(Error::Status(404))).unwrap();
        let key = Event::Key(KeyEvent::new(Key::Char('x'), KeyModifiers::NONE));
        room.coding_input(&wire, "", key, true, &mut prompts)
            .await
            .unwrap();
        assert!(room.position.uncertain.is_none() && !room.composer_open());
        assert!(room.draft.is_empty());
        room.open_menu();
        let key = Event::Key(KeyEvent::new(Key::Char('d'), KeyModifiers::NONE));
        assert!(matches!(room.edit_coding(key, false), Command::Back));
        assert_eq!(room.draft, "original");
        assert!(room.position.context == original);
    }

    #[test]
    fn only_a_matched_receipt_can_reconcile_or_disclose_an_unknown_attempt() {
        use crate::turns::Readback;
        let mut room = uncertain();
        for (op, revision) in [("turn.interrupt", 2), ("turn.start", 3)] {
            let Readback::Turn(mut result) = receipt("interrupted", false) else {
                unreachable!()
            };
            result.operation = op.into();
            result.revision = revision;
            room.reconcile_receipt(Ok(Readback::Turn(result))).unwrap();
            assert!(!room.composer_open() && room.position.uncertain.is_some());
        }
        assert!(matches!(
            room.reconcile_receipt(Err(Error::Denied)),
            Err(Error::Denied)
        ));
        room.reconcile_receipt(Ok(receipt("unknown", true)))
            .unwrap();
        assert!(room.composer_open() && room.position.uncertain.is_some());
        assert_eq!(room.draft, "original");
        assert_eq!(room.saved_drafts(), 0);
    }

    #[test]
    fn a_compact_receipt_never_consumes_the_editor() {
        let mut room = uncertain();
        let context = room.position.context.clone();
        room.position.uncertain.as_mut().unwrap().message = None;
        room.reconcile_receipt(Ok(receipt("accepted", false)))
            .unwrap();
        assert!(room.position.uncertain.is_none() && room.position.drafts.is_none());
        assert_eq!(room.draft, "original");
        assert!(room.position.context == context);
    }

    #[test]
    fn preflight_rejects_overlong_json_before_upload() {
        let ctx = context();
        let lookup = Lookup {
            session_id: "a".repeat(32),
            request_id: "b".repeat(32),
        };
        let check = |text| lookup.command(1, Intent::Composed(&ctx.payload(text, true).unwrap()));
        assert!(check("hello").is_ok());
        assert!(matches!(check(&"\"".repeat(8100)), Err(Error::ScriptUsage)));
    }
}
