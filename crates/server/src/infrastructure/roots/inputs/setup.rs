//! Enumerate one directory through the same pinned handles used for file
//! reads. Only registration may list the parent. Never return file names.
use super::{Parent, Workspace, invalid, valid_path};
use crate::application::login::onboarding::{Directory, Host};
use crate::domain::native::{Probe, Provider, safe_label};
use std::{
    future::Future,
    io,
    pin::Pin,
    sync::Arc,
    time::{Duration, Instant},
};

pub(crate) struct SetupHost(pub Arc<Parent>);

pub(crate) fn hostname() -> io::Result<String> {
    #[cfg(unix)]
    let host = rustix::system::uname()
        .nodename()
        .to_str()
        .map_err(|_| invalid())?
        .to_owned();
    #[cfg(windows)]
    let host = std::env::var("COMPUTERNAME").map_err(|_| invalid())?;
    if host.is_empty() || host.len() > 255 || !safe_label(&host) {
        return Err(invalid());
    }
    Ok(host)
}

impl Host for SetupHost {
    fn hostname(&self) -> io::Result<String> {
        hostname()
    }
    fn agy_agents(
        &self,
    ) -> Pin<
        Box<
            dyn Future<Output = Option<Vec<yiwocode_protocol::native::host::AgyAgent>>> + Send + '_,
        >,
    > {
        Box::pin(crate::infrastructure::agy::live::agents())
    }
    fn grok_options(
        &self,
    ) -> Pin<Box<dyn Future<Output = crate::application::login::onboarding::GrokOptions> + Send + '_>>
    {
        Box::pin(crate::infrastructure::grok::live::options())
    }
    fn grok_host(
        &self,
        root: String,
        identity: String,
    ) -> Pin<Box<dyn Future<Output = Option<yiwocode_protocol::native::GrokHost>> + Send + '_>>
    {
        let parent = self.0.clone();
        Box::pin(async move {
            let path = tokio::task::spawn_blocking(move || parent.coding_path(&root, &identity))
                .await
                .ok()?
                .ok()?;
            crate::infrastructure::grok::live::configuration(path).await
        })
    }
    fn claude_shell(&self) -> Pin<Box<dyn Future<Output = bool> + Send + '_>> {
        Box::pin(crate::infrastructure::claude::live::shell_available())
    }
    fn workspace_tools(
        &self,
        _provider: Provider,
    ) -> Pin<Box<dyn Future<Output = bool> + Send + '_>> {
        #[cfg(target_os = "linux")]
        return if _provider == Provider::Rpi {
            Box::pin(crate::infrastructure::rpi::live::available(
                self.0.scratch.clone(),
            ))
        } else {
            Box::pin(crate::infrastructure::coding::workspace::available())
        };
        #[cfg(not(target_os = "linux"))]
        Box::pin(std::future::ready(false))
    }

    fn probe(&self, provider: Provider) -> Pin<Box<dyn Future<Output = Probe> + Send + '_>> {
        match provider {
            Provider::Rpi => Box::pin(crate::infrastructure::rpi::live::probe()),
            Provider::Acp => Box::pin(crate::infrastructure::acp::live::probe()),
            Provider::Pi => Box::pin(crate::infrastructure::pi::live::probe()),
            Provider::Agy => Box::pin(crate::infrastructure::agy::live::probe()),
            Provider::Grok => Box::pin(crate::infrastructure::grok::live::probe()),
            Provider::Claude => Box::pin(crate::infrastructure::claude::live::probe()),
            Provider::Codex => Box::pin(crate::infrastructure::codex::probe::probe()),
        }
    }

    fn inspect(&self, path: &str, expected: Option<&str>) -> io::Result<Directory> {
        let identity = if path.is_empty() && expected.is_none() {
            self.0.identity.clone()
        } else if safe_label(path) && valid_path(path) {
            self.0.identify(path)?
        } else {
            return Err(invalid());
        };
        if expected.is_some_and(|id| id != identity) {
            return Err(invalid());
        }
        let workspace = Workspace {
            managed: None,
            parent: self.0.clone(),
            root: path.into(),
            identity,
        };
        let node = workspace.open_node("", true)?;
        let git = !path.is_empty()
            && (workspace.open_node(".git", true).is_ok()
                || workspace.open_node(".git", false).is_ok());
        let mut directories = Vec::new();
        if expected.is_none() {
            let start = Instant::now();
            let mut visit = |name: &str| {
                if !name.starts_with('.')
                    && safe_label(name)
                    && valid_path(name)
                    && workspace.open_node(name, true).is_ok()
                {
                    directories.push(name.to_owned());
                }
            };
            #[cfg(unix)]
            for entry in rustix::fs::Dir::read_from(&node.file)?.take(4096) {
                if start.elapsed() > Duration::from_secs(1) {
                    return Err(io::ErrorKind::TimedOut.into());
                }
                let entry = entry?;
                if matches!(
                    entry.file_type(),
                    rustix::fs::FileType::Directory | rustix::fs::FileType::Unknown
                ) && let Ok(name) = entry.file_name().to_str()
                {
                    visit(name);
                }
            }
            #[cfg(windows)]
            {
                let _guards = node;
                for entry in std::fs::read_dir(self.0.directory.join(path))?.take(4096) {
                    if start.elapsed() > Duration::from_secs(1) {
                        return Err(io::ErrorKind::TimedOut.into());
                    }
                    let entry = entry?;
                    if entry.file_type()?.is_dir()
                        && let Some(name) = entry.file_name().to_str()
                    {
                        visit(name);
                    }
                }
            }
            directories.sort_unstable();
            directories.truncate(200);
            workspace.open_node("", true)?;
        }
        Ok(Directory {
            host: hostname()?,
            git,
            directories,
        })
    }
}
