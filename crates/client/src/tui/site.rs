//! Add a trusted TLS record or another account for an existing pinned service.
use super::{
    Desk, Directory, Error, Event, Frame, Key, KeyEventKind, Panel, Target, Wire, screen::wrap,
    setup::edit, tr,
};

pub(super) enum Add {
    File(String),
    Account {
        imported: Option<Target>,
        account: String,
    },
    Review(Target),
}

impl Add {
    pub(super) fn render(&self, frame: &mut Frame) -> bool {
        frame.title = tr("Add trusted service", "添加可信服务").into();
        let width = frame.width.max(2);
        match self {
            Self::File(path) => {
                frame.rows.push(
                    tr(
                        "Use a trusted connect.json from the service owner.",
                        "请使用服务所有者提供的可信 connect.json。",
                    )
                    .into(),
                );
                wrap(
                    &mut frame.rows,
                    &ui_format!("> Local file   {path}_", "> 本机文件   {path}_"),
                    width,
                );
            }
            Self::Account { account, .. } => {
                wrap(
                    &mut frame.rows,
                    &ui_format!("> Account   {account}_", "> 账号   {account}_"),
                    width,
                );
            }
            Self::Review(target) => {
                frame
                    .rows
                    .push(tr("Verify service and account", "核对服务与账号").into());
                wrap(&mut frame.rows, target.name(), width);
                wrap(&mut frame.rows, &target.identity(), width);
                let fits = frame.rows.len() <= frame.height && frame.width >= 40;
                frame.keys = if fits {
                    tr(
                        " Enter save and sign in   Esc cancel ",
                        " Enter 保存并登录   Esc 取消 ",
                    )
                } else {
                    tr(" Enlarge terminal   Esc cancel ", " 请放大终端   Esc 取消 ")
                }
                .into();
                return fits;
            }
        }
        frame.keys = tr(" Enter continue   Esc back ", " Enter 继续   Esc 返回 ").into();
        false
    }
}

impl Desk {
    pub(super) async fn add_site(&mut self, event: &Event, ready: bool) -> Result<bool, Error> {
        let Panel::AddSite(panel) = &mut self.panel else {
            return Err(Error::Conflict);
        };
        let input = match panel.as_mut() {
            Add::File(text) | Add::Account { account: text, .. } => Some(text),
            Add::Review(_) => None,
        };
        if let Some(text) = input
            && edit(text, event, 4096)
        {
            return Ok(false);
        }
        let Event::Key(k) = event else {
            return Ok(false);
        };
        if k.kind != KeyEventKind::Press || !k.modifiers.is_empty() {
            return Ok(false);
        }
        match k.code {
            Key::Esc => {
                self.panel = Panel::Services;
                return Ok(false);
            }
            Key::Enter => (),
            _ => return Ok(false),
        }
        match panel.as_mut() {
            Add::File(path) => {
                let target = crate::quick::trusted_record(std::path::Path::new(path))?;
                **panel = Add::Account {
                    imported: Some(target),
                    account: String::new(),
                };
            }
            Add::Account { imported, account } => {
                let alias = (1..=65)
                    .map(|i| format!("service-{i}"))
                    .find(|name| self.book.targets().iter().all(|t| t.name() != name))
                    .ok_or(Error::Conflict)?;
                let target = if let Some(target) = imported.take() {
                    target.imported(std::mem::take(account), alias)?
                } else {
                    self.book
                        .targets()
                        .get(self.index)
                        .ok_or(Error::Conflict)?
                        .for_account(&alias, account)?
                };
                **panel = Add::Review(target);
            }
            Add::Review(target) if ready => {
                Wire::new(target).verify_target().await?;
                let directory = Directory::open()?;
                let mut latest = directory.read()?;
                latest.add(target.for_account(target.name(), target.account())?)?;
                self.book
                    .add(target.for_account(target.name(), target.account())?)?;
                if let Err(error) = directory.write(&latest) {
                    self.book.remove(target.name(), &target.identity())?;
                    return Err(error);
                }
                self.index = self.book.targets().len() - 1;
                return Ok(true);
            }
            _ => (),
        }
        Ok(false)
    }
}
