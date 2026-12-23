//! Directory names are service-relative. Browsing never accesses the client filesystem.
use super::{Action, Error, Event, Frame, Key, Wire, edit, key, projects, tr, wrap};
use crate::tui::navigation::command_id;
use serde::Deserialize;

#[derive(Deserialize)]
struct Directory {
    host: String,
    path: String,
    git: bool,
    directories: Vec<String>,
}

impl Directory {
    async fn read(wire: &Wire, token: &str, path: &str) -> Result<Self, Error> {
        let raw = wire
            .put(
                "projects/directories",
                serde_json::json!({"path":path}).to_string(),
                token,
                &command_id()?,
                None,
            )
            .await?;
        let page: Self = yiwocode_protocol::http::decode(1, &raw)?;
        if page.path != path
            || page.host.is_empty()
            || page.host.len() > 256
            || page.directories.len() > 200
            || page.directories.iter().any(|name| {
                name.is_empty()
                    || name.len() > 1024
                    || matches!(name.as_str(), "." | "..")
                    || name.contains(['/', '\\'])
                    || name.chars().any(char::is_control)
            })
        {
            return Err(Error::Protocol);
        }
        Ok(page)
    }

    fn entries(&self) -> usize {
        self.directories.len() + if self.path.is_empty() { 0 } else { 2 }
    }

    fn child(&self, index: usize) -> Option<String> {
        if self.path.is_empty() {
            return self.directories.get(index).cloned();
        }
        match index {
            0 => None,
            1 => Some(
                self.path
                    .rsplit_once('/')
                    .map_or("", |(parent, _)| parent)
                    .to_string(),
            ),
            _ => self
                .directories
                .get(index - 2)
                .map(|name| format!("{}/{name}", self.path)),
        }
    }
}

enum Mode {
    Browse,
    Name(String),
    Path(String),
    Denied { guide: bool, detail: bool },
    Unknown(String),
}

pub(in crate::tui) struct Registration {
    service: String,
    page: Option<Directory>,
    name: String,
    edited: bool,
    index: usize,
    mode: Mode,
    message: String,
}

impl Registration {
    pub(in crate::tui) async fn open(wire: &Wire, token: &str) -> Result<Self, Error> {
        let mut form = Self {
            service: wire.address.clone(),
            page: None,
            name: String::new(),
            edited: false,
            index: 0,
            mode: Mode::Browse,
            message: String::new(),
        };
        form.browse(wire, token, "").await?;
        Ok(form)
    }

    fn deny(&mut self, reason: &'static str) {
        self.message = reason.into();
        self.mode = Mode::Denied {
            guide: false,
            detail: false,
        };
    }

    async fn browse(&mut self, wire: &Wire, token: &str, path: &str) -> Result<(), Error> {
        match Directory::read(wire, token, path).await {
            Ok(page) => {
                if !self.edited && !path.is_empty() {
                    self.name = path
                        .rsplit('/')
                        .next()
                        .unwrap_or_default()
                        .chars()
                        .take(128)
                        .collect();
                }
                self.page = Some(page);
                self.index = 0;
                self.mode = Mode::Browse;
                self.message.clear();
            }
            Err(Error::Denied | Error::Status(400 | 404 | 422) | Error::Conflict) => {
                if path.is_empty() {
                    self.page = None;
                    self.deny(tr(
                        "Ask an administrator to check host access and the project root.",
                        "请联系管理员核对主机访问权限和项目根目录。",
                    ));
                } else {
                    self.verify_access(wire, token).await?;
                    self.deny(tr(
                        "Choose a directory within the allowed host project root.",
                        "请选择主机允许范围内的目录。",
                    ));
                }
            }
            Err(error) => return Err(error),
        }
        Ok(())
    }

    pub(super) async fn verify_access(&self, wire: &Wire, token: &str) -> Result<(), Error> {
        if let Some(page) = &self.page {
            let fresh = Directory::read(wire, token, "").await?;
            if fresh.host != page.host {
                return Err(Error::Conflict);
            }
        }
        Ok(())
    }

    pub(super) async fn input(
        &mut self,
        wire: &Wire,
        token: &str,
        event: &Event,
        ready: bool,
    ) -> Result<Option<Action>, Error> {
        let pressed = key(event);
        if let Mode::Path(text) | Mode::Name(text) = &mut self.mode
            && edit(text, event, 4096)
        {
            return Ok(None);
        }
        match &mut self.mode {
            Mode::Path(text) if pressed == Some(Key::Enter) => {
                let path = std::mem::take(text);
                self.browse(wire, token, &path).await?;
            }
            Mode::Name(text) if pressed == Some(Key::Enter) => {
                if projects::valid_name(text) {
                    self.name = std::mem::take(text);
                    self.edited = true;
                    self.message.clear();
                    self.mode = Mode::Browse;
                } else {
                    self.message = tr("Use 1–128 characters.", "请输入 1–128 个字符。").into();
                }
            }
            Mode::Name(_) | Mode::Path(_) => {
                if pressed == Some(Key::Esc) {
                    self.mode = Mode::Browse;
                    self.message.clear();
                    return Ok(None);
                }
            }
            Mode::Unknown(_) => {
                if matches!(pressed, Some(Key::Esc | Key::Enter)) {
                    return Ok(Some(Action::Projects));
                }
            }
            Mode::Denied { guide, detail } => match pressed {
                Some(Key::Char('j' | 'k') | Key::Up | Key::Down) => *guide = !*guide,
                Some(Key::Enter) if *guide && !*detail => *detail = true,
                Some(Key::Enter) => self.browse(wire, token, "").await?,
                _ => (),
            },
            Mode::Browse => {
                let page = self.page.as_ref().ok_or(Error::Conflict)?;
                match pressed {
                    Some(Key::Up | Key::Char('k')) => self.index = self.index.saturating_sub(1),
                    Some(Key::Down | Key::Char('j')) if self.index + 1 < page.entries() => {
                        self.index += 1
                    }
                    Some(Key::Char('e')) => self.mode = Mode::Name(String::new()),
                    Some(Key::Char('/')) => self.mode = Mode::Path(String::new()),
                    Some(Key::Enter) => {
                        if let Some(path) = page.child(self.index) {
                            self.browse(wire, token, &path).await?;
                        } else {
                            self.message = tr(
                                "Check the scope, then press a to register.",
                                "请核对范围后按 a 登记。",
                            )
                            .into();
                        }
                    }
                    Some(Key::Char('a')) if ready => {
                        let id = command_id()?;
                        match wire
                            .register_project(token, &self.name, &page.path, &id)
                            .await
                        {
                            Ok(project) => {
                                return Ok(Some(Action::Workspace(project, super::Agent::Codex)));
                            }
                            Err(Error::Conflict) => {
                                self.message = tr(
                                    "Already registered or in use. Esc to review projects.",
                                    "项目已登记或已被占用。按 Esc 查看项目。",
                                )
                                .into()
                            }
                            Err(Error::Denied | Error::Status(400 | 404 | 422)) => {
                                self.verify_access(wire, token).await?;
                                self.deny(tr(
                                    "Check the name and choose an allowed directory.",
                                    "请核对名称并重选允许的目录。",
                                ));
                            }
                            Err(e) => {
                                self.mode = Mode::Unknown(format!("{}   {id}", e.localized()))
                            }
                        }
                    }
                    _ => (),
                }
            }
        }
        if pressed == Some(Key::Char('q')) {
            return Ok(Some(Action::Quit));
        }
        if pressed == Some(Key::Esc) && matches!(self.mode, Mode::Browse | Mode::Denied { .. }) {
            return Ok(Some(Action::Projects));
        }
        Ok(None)
    }

    pub(in crate::tui) fn render(&self, frame: &mut Frame) -> bool {
        frame.title = tr(
            "Register project   [Choose directory]",
            "登记项目   [选目录]",
        )
        .into();
        let width = frame.width.max(2);
        wrap(
            &mut frame.rows,
            &ui_format!("Service   {}", "服务   {}", self.service),
            width,
        );
        if let Some(page) = &self.page {
            wrap(
                &mut frame.rows,
                &ui_format!("Host      {}", "主机   {}", page.host),
                width,
            );
        }
        if !self.message.is_empty() {
            wrap(&mut frame.rows, &self.message, width);
        }
        match &self.mode {
            Mode::Unknown(detail) => {
                frame.rows.push(
                    tr(
                        "! Result unknown. Check the project list before retrying.",
                        "! 登记结果未知。请先核对项目列表。",
                    )
                    .into(),
                );
                wrap(&mut frame.rows, detail, width);
                frame.keys = tr(" Enter projects ", " Enter 返回项目 ").into();
            }
            Mode::Denied { guide, detail } => {
                frame.title = tr("Directory unavailable   [Correct]", "目录不可用   [修正]").into();
                frame.rows.push(
                    tr(
                        "! No project registered. Permissions unchanged.",
                        "! 未登记项目。未改变目录权限。",
                    )
                    .into(),
                );
                frame.rows.push(String::new());
                frame.rows.push(tr("Next step", "下一步").into());
                for (i, label) in [
                    tr("Choose another directory", "重新选择允许的目录"),
                    tr("Host configuration guide", "查看主机配置指引"),
                ]
                .iter()
                .enumerate()
                {
                    frame.rows.push(format!(
                        "{} {label}",
                        if *guide == (i == 1) { ">" } else { " " }
                    ));
                }
                if *detail {
                    wrap(
                        &mut frame.rows,
                        tr(
                            "Ask the host owner to check the permitted project root. Select an existing subdirectory there, or ask for a shared project.",
                            "请联系主机所有者核对项目根目录。在允许范围内选择已有子目录，或申请共享项目。",
                        ),
                        width,
                    );
                }
                frame.rows.push(String::new());
                wrap(
                    &mut frame.rows,
                    &ui_format!("Kept name   {}", "保留名称   {}", self.name),
                    width,
                );
                frame.keys = tr(
                    " j/k move   Enter continue   Esc projects ",
                    " j/k 选择   Enter 继续   Esc 项目 ",
                )
                .into();
            }
            Mode::Path(text) | Mode::Name(text) => {
                let label = if matches!(self.mode, Mode::Path(_)) {
                    tr("Relative directory", "相对目录")
                } else {
                    tr("Project name", "项目名称")
                };
                wrap(&mut frame.rows, &format!("> {label}   {text}_"), width);
                frame.keys = tr(" Enter apply   Esc cancel ", " Enter 应用   Esc 取消 ").into();
            }
            Mode::Browse => {
                let Some(page) = &self.page else {
                    return false;
                };
                wrap(
                    &mut frame.rows,
                    &ui_format!(
                        "Directory   project root / {}",
                        "服务目录   项目根目录 / {}",
                        page.path
                    ),
                    width,
                );
                if !self.name.is_empty() {
                    wrap(
                        &mut frame.rows,
                        &ui_format!("Name        {}", "项目名     {}", self.name),
                        width,
                    );
                }
                if !page.path.is_empty() {
                    frame.rows.push(
                        if page.git {
                            tr("Type        Git repository", "类型       Git 仓库")
                        } else {
                            tr("Type        Plain directory", "类型       普通目录")
                        }
                        .into(),
                    );
                    frame.rows.push(
                        tr(
                            "Scope       This directory and its contents · approved members only",
                            "范围       当前目录及其内容 · 仅限获准成员",
                        )
                        .into(),
                    );
                }
                frame.rows.push(String::new());
                let offset = (self.index + frame.rows.len() + 4).saturating_sub(frame.height);
                for i in
                    (offset..page.entries()).take(frame.height.saturating_sub(frame.rows.len() + 3))
                {
                    let label = match (page.path.is_empty(), i) {
                        (false, 0) => {
                            tr(".     Use current directory", ".     使用当前目录").to_owned()
                        }
                        (false, 1) => tr("..    Parent directory", "..    返回上级目录").to_owned(),
                        (root, index) => format!(
                            "{}/",
                            page.directories[if root { index } else { index - 2 }]
                        ),
                    };
                    frame.rows.push(format!(
                        "{} {label}",
                        if self.index == i { ">" } else { " " }
                    ));
                }
                if page.entries() == 0 {
                    frame.rows.push(
                        tr(
                            "No subdirectories. Enter a relative path with /.",
                            "暂无子目录。按 / 输入相对路径。",
                        )
                        .into(),
                    );
                }
                frame.rows.push(String::new());
                frame.rows.push(
                    tr(
                        "  e edit name   / enter path   ·   No project code will run.",
                        "  e 修改名称   / 输入路径   ·   不会执行仓库内的程序。",
                    )
                    .into(),
                );
                let ready = self.index == 0
                    && !page.path.is_empty()
                    && projects::valid_name(&self.name)
                    && frame.rows.len() <= frame.height
                    && frame.width >= 40;
                frame.keys = if ready {
                    tr(
                        " j/k move   Enter browse   a register current directory   Esc projects ",
                        " j/k 选择   Enter 进入   a 登记当前目录   Esc 返回 ",
                    )
                } else {
                    tr(
                        " j/k move   Enter browse   / path   e name   Esc projects ",
                        " j/k 选择   Enter 进入   / 路径   e 名称   Esc 返回 ",
                    )
                }
                .into();
                return ready;
            }
        }
        false
    }
}
