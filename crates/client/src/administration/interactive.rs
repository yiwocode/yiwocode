//! Ordinary commands and keyboard confirmations share the same reviewed intent.
use super::{Change, Directory, Error, Value, Wire};
use crate::{auth, presentation::text as tr, prompt::Prompts, review::safe_json};
use std::{ffi::OsString, io::Write};
use yiwocode_protocol::http::ReauthAction;

pub(crate) fn identity(wire: &Wire) -> String {
    format!("{}/{}@{}", wire.server, wire.user, wire.address)
}

pub(crate) const fn scopes() -> [&'static str; 4] {
    ["view", "execute", "gitWrite", "executeAndGitWrite"]
}

pub(crate) struct Proposal {
    change: Change,
    key: String,
}

impl Proposal {
    pub fn new(change: Change) -> Result<Self, Error> {
        let mut bytes = [0; 16];
        getrandom::fill(&mut bytes)?;
        let key = format!("{:032x}", u128::from_le_bytes(bytes));
        change
            .validate(&key)
            .map_err(|_| Error::AdministrationUsage)?;
        Ok(Self { change, key })
    }

    pub fn summary(&self) -> Result<String, Error> {
        Ok(match &self.change {
            Change::Member {
                project,
                user,
                scope,
                revision,
            } => {
                let action = match scope.as_deref() {
                    Some("view") => tr("view", "只读"),
                    Some("execute") => tr("execute", "执行"),
                    Some("gitWrite") => tr("gitWrite", "写 Git"),
                    Some("executeAndGitWrite") => tr("executeAndGitWrite", "执行并写 Git"),
                    None => tr("remove", "移除"),
                    _ => return Err(Error::AdministrationUsage),
                };
                ui_format!(
                    "Project {project}   ACL {revision}\r\nUser {user}   {action}\r\nGrants replace existing access. Shared execution requires mutual trust.",
                    "项目 {project}   授权版本 {revision}\r\n账号 {user}   {action}\r\n授权会替换已有权限。共享执行环境要求互相信任。"
                )
            }
            Change::Revoke { owner, login } => ui_format!(
                "Revoke login {login}\r\nOwner {owner}   All credentials for this login will stop working.",
                "撤销登录 {login}\r\n账号 {owner}   该次登录的所有凭据都将失效。"
            ),
            _ => return Err(Error::AdministrationUsage),
        })
    }

    pub async fn submit(
        self,
        wire: &Wire,
        token: &str,
        prompts: &mut Prompts,
    ) -> Result<Value, Error> {
        let recent = match &self.change {
            Change::Revoke { .. } => {
                Some(auth::proof(ReauthAction::RevokeDevice, wire, token, prompts).await?)
            }
            Change::Member { .. } => None,
            _ => return Err(Error::AdministrationUsage),
        };
        prompts.check().await?;
        match self
            .change
            .apply(wire, token, &self.key, recent.as_ref().map(|s| s.as_str()))
            .await
        {
            Ok(value) => Ok(value),
            Err(Error::Status(400)) => Err(Error::AdministrationUsage),
            Err(
                e @ (Error::Denied | Error::Conflict | Error::Status(404) | Error::RateLimited),
            ) => Err(e),
            Err(e) => Err(Error::AdministrationUnknown(Box::new(e))),
        }
    }
}

enum Command<'a> {
    List(Directory, Option<&'a str>),
    Write(Proposal),
}

fn command<'a>(group: &str, words: &[&'a str]) -> Result<Command<'a>, Error> {
    let change = match (group, words) {
        ("member", ["grant", project, user, scope, rev]) => Change::Member {
            project: (*project).into(),
            user: (*user).into(),
            scope: Some((*scope).into()),
            revision: rev.parse().map_err(|_| Error::AdministrationUsage)?,
        },
        ("member", ["remove", project, user, rev]) => Change::Member {
            project: (*project).into(),
            user: (*user).into(),
            scope: None,
            revision: rev.parse().map_err(|_| Error::AdministrationUsage)?,
        },
        ("device", ["revoke", owner, login]) => Change::Revoke {
            owner: (*owner).into(),
            login: (*login).into(),
        },
        (_, ["list", rest @ ..]) => {
            let (args, cursor) = match rest {
                [args @ .., "--cursor", id] => (args, Some(*id)),
                _ => (rest, None),
            };
            let query = match (group, args) {
                ("user", []) => Directory::Users,
                ("audit", []) => Directory::Audit,
                ("member", [project]) => Directory::Members((*project).into()),
                ("device", [owner]) => Directory::Devices((*owner).into()),
                _ => return Err(Error::AdministrationUsage),
            };
            query.path(cursor).map_err(|_| Error::AdministrationUsage)?;
            return Ok(Command::List(query, cursor));
        }
        _ => return Err(Error::AdministrationUsage),
    };
    Ok(Command::Write(Proposal::new(change)?))
}

pub(crate) fn run(group: &str, args: impl Iterator<Item = OsString>) -> Result<(), Error> {
    let args = args
        .map(|a| a.into_string().map_err(|_| Error::AdministrationUsage))
        .collect::<Result<Vec<_>, _>>()?;
    let words: Vec<_> = args.iter().map(String::as_str).collect();
    let machine = words.last() == Some(&"--json");
    let (args, name) = match words.strip_suffix(&["--json"]).unwrap_or(&words) {
        [args @ .., "--server", name] => (args, Some(*name)),
        args => (args, None),
    };
    let op = command(group, args)?;
    let result = auth::once(name, async move |wire, token, prompts| match op {
        Command::List(query, cursor) => match query.page(wire, token, cursor).await {
            Err(Error::Status(400)) => Err(Error::AdministrationUsage),
            other => other,
        },
        Command::Write(change) => {
            let message = format!(
                "{}\r\n{}\r\n{}",
                identity(wire),
                change.summary()?,
                tr("Type yes: ", "输入 yes 确认：")
            );
            if prompts.ask(&message).await?.as_str() != "yes" {
                return Err(Error::Denied);
            }
            change.submit(wire, token, prompts).await
        }
    })?;
    writeln!(std::io::stdout().lock(), "{}", safe_json(&result, machine)?)?;
    Ok(())
}
