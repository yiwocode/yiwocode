//! Verify a selected endpoint without asking for credentials or exposing host paths.
use crate::{Error, directory::Directory, presentation::text as tr, wire::Wire};
use serde::Deserialize;
use std::{ffi::OsString, io::Write};

#[derive(Deserialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub(super) struct Status {
    pub web: bool,
    pub project_root_configured: bool,
}

#[derive(Deserialize)]
struct Health {
    ready: bool,
}

impl Wire {
    pub(super) async fn readiness(&self, token: &str) -> Result<Option<Status>, Error> {
        match self.request("auth/status", None, Some(token), 200).await {
            Ok(raw) => Ok(Some(yiwocode_protocol::http::decode(1, &raw)?)),
            Err(Error::Status(404)) => Ok(None),
            Err(e) => Err(e),
        }
    }
}

pub(super) fn run(args: impl Iterator<Item = OsString>) -> Result<(), Error> {
    let machine = match args.collect::<Vec<_>>().as_slice() {
        [] => false,
        [flag] if flag == "--json" => true,
        _ => return Err(Error::StatusUsage),
    };
    let mut book = Directory::open()?.read()?;
    let target = book.selected().ok_or(Error::NoSelection)?;
    let mut wire = Wire::new(target);
    let scheme = if target.tls.is_some() {
        "https"
    } else {
        "http"
    };
    let address = format!("{scheme}://{}", target.address());
    let mut out = std::io::stdout().lock();
    if !machine {
        writeln!(out, "{}  {address}  {}", target.name(), target.account())?;
    }
    let (signed, status) = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()?
        .block_on(async {
            wire.verify_target().await?;
            let raw = wire.request("health", None, None, 200).await?;
            let health: Health = yiwocode_protocol::http::decode(1, &raw)?;
            if !health.ready {
                return Err(Error::Protocol);
            }
            if !wire.restore_login(&mut book, false).await? {
                return Ok((false, None));
            }
            let session = book.session(&wire.server, &wire.user)?;
            let token = session.token().ok_or(Error::Denied)?;
            Ok::<_, Error>((true, wire.readiness(token).await?))
        })?;
    let web = status.as_ref().map(|s| s.web);
    let projects = status.map(|s| s.project_root_configured);
    if machine {
        writeln!(
            out,
            "{}",
            serde_json::json!({"address":address,"ready":true,"authenticated":signed,
            "web":web,"projectRootConfigured":projects})
        )?;
    } else {
        let flag = |v| match v {
            Some(true) => tr("ready", "就绪"),
            Some(false) => tr("not configured", "未配置"),
            None => tr("unknown", "未知"),
        };
        writeln!(
            out,
            "{}    {}    Web {}    {} {}",
            tr("Service ready", "服务就绪"),
            if signed {
                tr("Signed in", "已登录")
            } else {
                tr("Sign in with yiwo login", "请用 yiwo login 登录")
            },
            flag(web),
            tr("Project directory", "项目目录"),
            flag(projects)
        )?;
        if projects == Some(false) {
            writeln!(out, "{}", Error::NoRoot.localized())?;
        }
    }
    Ok(())
}
