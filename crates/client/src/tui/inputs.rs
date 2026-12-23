//! Only a locally entered path selects a file. Project references always
//! travel as data to the authorized remote resolver.
use super::{Error, Frame, Key, Prompts, history::confirm, navigation::command_id};
use crate::presentation::text as tr;
use crate::{
    inputs::{
        Room,
        files::{LIMIT, Local, Selection},
        native::Query,
        visible,
    },
    profiles::Overrides,
};
use crossterm::event::Event;
use serde_json::Value;
use std::{
    fs::{self, File},
    io::Read,
    path::Path,
};
use zeroize::Zeroizing;

#[cfg(unix)]
fn open(path: &Path) -> Result<File, Error> {
    use rustix::fs::{Mode, OFlags, open};
    Ok(File::from(
        open(
            path,
            OFlags::RDONLY | OFlags::CLOEXEC | OFlags::NOFOLLOW | OFlags::NONBLOCK | OFlags::NOCTTY,
            Mode::empty(),
        )
        .map_err(std::io::Error::from)?,
    ))
}

#[cfg(windows)]
fn open(path: &Path) -> Result<File, Error> {
    use std::os::windows::fs::OpenOptionsExt;
    Ok(fs::OpenOptions::new()
        .read(true)
        .share_mode(1)
        .custom_flags(0x0020_0000)
        .open(path)?)
}

pub(super) fn read(path: &str) -> Result<Local, Error> {
    if !visible(path) || path.trim() != path {
        return Err(Error::ScriptUsage);
    }
    #[cfg(windows)]
    if path.starts_with(['\\', '/']) || path.char_indices().any(|(i, c)| c == ':' && i != 1) {
        return Err(Error::ScriptUsage);
    }
    let path = Path::new(path);
    if !fs::symlink_metadata(path)?.is_file() {
        return Err(Error::ScriptUsage);
    }
    let name = path
        .file_name()
        .and_then(|s| s.to_str())
        .ok_or(Error::ScriptUsage)?;
    let file = open(path)?;
    let meta = file.metadata()?;
    if !meta.is_file() || meta.len() > LIMIT as u64 {
        return Err(Error::ScriptUsage);
    }
    let mut bytes = Zeroizing::new(Vec::with_capacity(meta.len() as usize));
    (&file).take(LIMIT as u64 + 1).read_to_end(&mut bytes)?;
    if bytes.len() as u64 != meta.len() || meta.modified()? != file.metadata()?.modified()? {
        return Err(Error::Conflict);
    }
    Local::new(name.into(), bytes)
}

#[derive(Default)]
pub(super) struct Inputs {
    invalid: bool,
    edit: Option<(bool, String)>,
    local: Option<String>,
    path: Option<String>,
    request: Option<String>,
    review: Option<Value>,
    notice: Vec<String>,
    callable: bool,
}

fn text(v: &Value) -> &str {
    v.as_str().unwrap_or_default()
}

impl Inputs {
    pub(super) fn leave(&self) -> bool {
        self.edit.is_none() && self.review.is_none()
    }
    pub(super) fn stale(&mut self) {
        self.review = None;
        self.callable = false;
        self.notice = vec![
            tr(
                "Review changed. Check the target and any prior uploads.",
                "审阅已变更。请核对目标和已上传内容。",
            )
            .into(),
        ];
    }

    pub(super) fn render(
        &self,
        frame: &mut Frame,
        state: &yiwocode_protocol::events::snapshot::Snapshot,
    ) -> bool {
        frame.title = tr("Files and native commands", "文件与原生命令").into();
        frame
            .rows
            .push(format!("Server   {}", state.server_id.as_str()));
        frame
            .rows
            .push(format!("Session  {}", state.session_id.as_str()));
        frame.rows.push(format!(
            "Binding  {}   {}@{}   revision {}",
            state.binding.binding_id.as_str(),
            state.binding.profile_id.as_str(),
            state.binding.profile_revision,
            state.revision
        ));
        if let Some((local, value)) = &self.edit {
            frame.rows.push(
                if *local {
                    tr("Local path (regular file)", "本地路径（普通文件）")
                } else {
                    tr("Project path (relative)", "项目路径（相对路径）")
                }
                .into(),
            );
            if self.invalid {
                frame.keys = tr(
                    " Invalid path or paste. Esc cancel ",
                    " 路径或粘贴无效。Esc 取消 ",
                )
                .into();
                return false;
            }
            frame.rows.push(format!("> {value}"));
            frame.keys = tr(
                " Enter select   Esc cancel   Empty clears ",
                " Enter 选择   Esc 取消   留空清除 ",
            )
            .into();
            return false;
        }
        if let Some(local) = &self.local {
            frame.rows.push(format!("Local file    {local}"));
        }
        if let Some(path) = &self.path {
            frame.rows.push(format!("Project file  {path}"));
        }
        if let Some(review) = &self.review {
            frame.rows.push(format!(
                "Target   {} / {}",
                text(&review["model"]),
                text(&review["reasoning"])
            ));
            for item in review["files"].as_array().into_iter().flatten() {
                frame.rows.push(format!(
                    "{}   {}   {} B   {}",
                    text(&item["source"]),
                    text(&item["name"]),
                    item["size"],
                    text(&item["mediaType"])
                ));
                frame
                    .rows
                    .push(format!("SHA-256  {}", text(&item["sha256"])));
            }
            frame
                .rows
                .push(format!("Request  {}", text(&review["requestId"])));
            frame.rows.push(
                tr(
                    "Review only. No files sent to an agent.",
                    "仅供审阅。没有向 Agent 发送文件。",
                )
                .into(),
            );
            if self.local.is_some() {
                frame.rows.push(
                    tr(
                        "Upload stores the file. Session readers with its ID can download it.",
                        "上传会存储文件。知道附件 ID 的会话读者可以下载。",
                    )
                    .into(),
                );
                return confirm(
                    frame,
                    tr(
                        " y upload and verify   Esc cancel ",
                        " y 上传并验证   Esc 取消 ",
                    )
                    .into(),
                );
            }
            return confirm(
                frame,
                tr(
                    " y verify reference   Esc cancel ",
                    " y 验证引用   Esc 取消 ",
                )
                .into(),
            );
        }
        frame.rows.extend(self.notice.iter().cloned());
        frame.keys = tr(
            " l local   p project   v review   c catalog   s /status   Esc discard selection ",
            " l 本机   p 项目   v 审阅   c 目录   s /status   Esc 放弃选择 ",
        )
        .into();
        false
    }

    async fn run(
        &mut self,
        key: char,
        room: &Room<'_>,
        settings: &Overrides,
        prompts: &mut Prompts,
    ) -> Result<(), Error> {
        let state = room.state;
        self.notice.clear();
        match key {
            'c' => {
                self.callable = false;
                let catalog = room.catalog().await?;
                for entry in catalog["entries"].as_array().into_iter().flatten() {
                    self.notice.push(format!(
                        "{} {}   {}",
                        text(&entry["kind"]),
                        text(&entry["name"]),
                        text(&entry["status"])
                    ));
                    self.callable |= entry["kind"] == "command" && entry["name"] == "/status";
                }
                if self.notice.is_empty() {
                    self.notice.push("No extension interface".into());
                }
            }
            's' if self.callable => {
                let result = room
                    .status(&Query {
                        session_id: state.session_id.as_str().into(),
                        request_id: command_id()?,
                        command: "/status".into(),
                        binding_id: state.binding.binding_id.as_str().into(),
                        expected_revision: state.revision,
                    })
                    .await?;
                self.notice
                    .push(format!("Request  {}", text(&result["requestId"])));
                self.notice.push(format!(
                    "Session /status {} / {}",
                    text(&result["result"]["model"]),
                    text(&result["result"]["reasoning"])
                ));
            }
            's' => self.notice.push("Load a supporting catalog first".into()),
            'v' | 'y' => {
                let previous = self.review.take();
                let expected = if key == 'y' {
                    Some(
                        previous
                            .as_ref()
                            .and_then(|v| v["digest"].as_str())
                            .ok_or(Error::Conflict)?,
                    )
                } else {
                    None
                };
                let local = if let Some(path) = self.local.clone() {
                    Some(
                        tokio::task::spawn_blocking(move || read(&path))
                            .await
                            .map_err(Error::LocalWorker)??,
                    )
                } else {
                    None
                };
                if self.request.is_none() {
                    self.request = Some(command_id()?);
                }
                let selection = Selection::new(
                    self.request.clone().ok_or(Error::Conflict)?,
                    local,
                    self.path.clone(),
                )?;
                let replay = room
                    .wire
                    .snapshot(room.token, state.session_id.as_str())
                    .await?;
                let fresh = replay.snapshot();
                if fresh.epoch != state.epoch
                    || !crate::inputs::same_binding(fresh, state)
                    || fresh.revision != state.revision
                    || fresh.state != state.state
                    || fresh.shared != state.shared
                {
                    return Err(Error::Conflict);
                }
                let result = room
                    .files(&selection, settings, expected, prompts.check())
                    .await?;
                if key == 'v' {
                    self.review = Some(result);
                } else {
                    self.request = None;
                    self.notice.push(
                        tr(
                            "Files verified. No agent delivery.",
                            "文件已核验。没有向 Agent 发送。",
                        )
                        .into(),
                    );
                    if let Some(id) = result["attachmentId"].as_str() {
                        self.notice.push(format!("Attachment  {id}"));
                    }
                    self.notice
                        .push(format!("Selection   {}", text(&result["selectionDigest"])));
                }
            }
            _ => (),
        }
        Ok(())
    }

    pub(super) async fn input(
        &mut self,
        event: Event,
        confirmed: bool,
        room: Room<'_>,
        settings: &Overrides,
        prompts: &mut Prompts,
    ) -> Result<(), Error> {
        if let Some((local, value)) = &mut self.edit {
            match event {
                Event::Key(k) => match k.code {
                    Key::Esc => self.edit = None,
                    _ if self.invalid => (),
                    Key::Enter => {
                        let slot = if *local {
                            &mut self.local
                        } else {
                            &mut self.path
                        };
                        *slot = (!value.is_empty()).then(|| std::mem::take(value));
                        self.edit = None;
                        self.request = None;
                        self.notice.clear();
                    }
                    Key::Backspace => {
                        value.pop();
                    }
                    Key::Char(c) if !c.is_control() && value.len() + c.len_utf8() <= 4096 => {
                        value.push(c)
                    }
                    Key::Char(_) => self.invalid = true,
                    _ => (),
                },
                Event::Paste(s) if visible(&s) && value.len() + s.len() <= 4096 => {
                    value.push_str(&s)
                }
                Event::Paste(_) => self.invalid = true,
                _ => (),
            }
            return Ok(());
        }
        let Event::Key(k) = event else { return Ok(()) };
        if k.code == Key::Esc {
            self.review = None;
            return Ok(());
        }
        if !k.modifiers.is_empty() {
            return Ok(());
        }
        let Key::Char(key) = k.code else {
            return Ok(());
        };
        if self.review.is_some() {
            if !confirmed || key != 'y' || !self.render(&mut Frame::new()?, room.state) {
                return Ok(());
            }
        } else if matches!(key, 'l' | 'p') {
            self.invalid = false;
            self.edit = Some((key == 'l', String::new()));
            return Ok(());
        } else if !matches!(key, 'v' | 'c' | 's') {
            return Ok(());
        }
        match self.run(key, &room, settings, prompts).await {
            Err(Error::Conflict) => self.stale(),
            Err(Error::Status(422)) => self.notice.push(
                tr(
                    "Unsupported selection or command. Nothing sent to an agent.",
                    "不支持该选择或命令。没有向 Agent 发送。",
                )
                .into(),
            ),
            Err(Error::ScriptUsage | Error::Status(400)) => self.notice.push(
                tr(
                    "Invalid file or reference. Check selection and prior uploads.",
                    "文件或引用无效。请核对选择和已上传内容。",
                )
                .into(),
            ),
            Err(e) => return Err(e),
            Ok(()) => (),
        }
        Ok(())
    }
}
