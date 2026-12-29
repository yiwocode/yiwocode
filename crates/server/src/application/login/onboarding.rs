//! Authorize a host observation, release the service while waiting, then
//! check the same grant again before returning metadata or saving a choice.
use super::Failure;
use super::projects::{Error, ProjectResult};
use crate::domain::{
    authorization::{ProjectId, WorkspaceId},
    native::{Probe, Profile, Provider},
    workspace::valid_path,
};
use std::{future::Future, io, pin::Pin, sync::Arc};
use tokio::sync::Semaphore;

pub(crate) enum Intent {
    Inspect(Provider, Option<WorkspaceId>),
    Select(WorkspaceId, Profile),
    Save(WorkspaceId, Profile, String),
}

pub(crate) enum Request {
    Agent(Provider),
    Browse(String),
    Native(ProjectId, Intent),
}

impl Request {
    pub fn validate(&self) -> ProjectResult<()> {
        let ok = match self {
            Self::Agent(_) => true,
            Self::Browse(path) => path.is_empty() || valid_path(path),
            Self::Native(_, Intent::Inspect(..)) => true,
            Self::Native(_, Intent::Select(_, p)) => p.valid(),
            Self::Native(_, Intent::Save(_, p, _)) => p.valid() && p.slot != 0,
        };
        if !ok {
            return Err(Error::Invalid);
        }
        Ok(())
    }
}

#[derive(PartialEq, Eq)]
pub(crate) struct Grant {
    pub server: String,
    pub parent: String,
    pub root: String,
    pub identity: Option<String>,
    pub workspace: Option<String>,
    pub acl: i64,
    pub manage: bool,
}

pub(crate) struct Directory {
    pub host: String,
    pub git: bool,
    pub directories: Vec<String>,
}

#[derive(Default, Clone, Copy)]
pub(crate) struct GrokOptions {
    pub selection: bool,
    pub bundled_directory: bool,
    pub fork: bool,
    pub plan: bool,
    pub schema: bool,
    pub rules: bool,
}

pub(crate) trait Host: Send + Sync {
    fn hostname(&self) -> io::Result<String>;
    fn agy_agents(
        &self,
    ) -> Pin<
        Box<
            dyn Future<Output = Option<Vec<yiwocode_protocol::native::host::AgyAgent>>> + Send + '_,
        >,
    >;
    fn grok_options(&self) -> Pin<Box<dyn Future<Output = GrokOptions> + Send + '_>> {
        Box::pin(std::future::ready(GrokOptions::default()))
    }
    fn grok_host(
        &self,
        _root: String,
        _identity: String,
    ) -> Pin<Box<dyn Future<Output = Option<yiwocode_protocol::native::GrokHost>> + Send + '_>>
    {
        Box::pin(std::future::ready(None))
    }
    fn claude_shell(&self) -> Pin<Box<dyn Future<Output = bool> + Send + '_>> {
        Box::pin(std::future::ready(false))
    }
    fn workspace_tools(
        &self,
        provider: Provider,
    ) -> Pin<Box<dyn Future<Output = bool> + Send + '_>>;
    fn inspect(&self, path: &str, identity: Option<&str>) -> io::Result<Directory>;
    fn probe(&self, provider: Provider) -> Pin<Box<dyn Future<Output = Probe> + Send + '_>>;
}

pub(crate) struct Plan {
    pub request: Request,
    pub grant: Grant,
    pub host: Arc<dyn Host>,
}

pub(crate) struct Observation {
    pub agy_agents: Option<Vec<yiwocode_protocol::native::host::AgyAgent>>,
    pub grok_host: Option<yiwocode_protocol::native::GrokHost>,
    pub workspace_tools: Option<bool>,
    pub request: Request,
    pub grant: Grant,
    pub directory: Directory,
    pub probe: Option<Probe>,
}

pub(crate) struct Catalog {
    pub provider: Provider,
    pub agy_agents: Option<Vec<yiwocode_protocol::native::host::AgyAgent>>,
    pub grok_host: Option<yiwocode_protocol::native::GrokHost>,
    pub workspace_tools: Option<bool>,
    pub grant: Grant,
    pub directory: Directory,
    pub probe: Option<Probe>,
    pub profiles: Vec<Profile>,
}

impl Plan {
    async fn directory(&self) -> ProjectResult<Directory> {
        static READERS: Semaphore = Semaphore::const_new(4);
        let permit = READERS.try_acquire().map_err(|_| Failure::Busy)?;
        let host = self.host.clone();
        let root = self.grant.root.clone();
        let expected = self.grant.identity.clone();
        tokio::task::spawn_blocking(move || {
            let _permit = permit;
            host.inspect(&root, expected.as_deref())
        })
        .await
        .map_err(|e| Failure::Storage(Box::new(e)))?
        .map_err(Error::Directory)
    }

    pub async fn inspect(self) -> ProjectResult<Observation> {
        if let Request::Agent(provider) = self.request {
            let host = self.host.hostname().map_err(Error::Directory)?;
            let probe = self.host.probe(provider).await;
            return Ok(Observation {
                grant: self.grant,
                request: self.request,
                directory: Directory {
                    host,
                    git: false,
                    directories: Vec::new(),
                },
                probe: Some(probe),
                agy_agents: None,
                grok_host: None,
                workspace_tools: None,
            });
        }
        let mut directory = self.directory().await?;
        let mut grok_host = None;
        let mut probe = if matches!(self.request, Request::Native(..)) {
            let probe = self
                .host
                .probe(match self.request {
                    Request::Native(_, Intent::Inspect(provider, _)) => provider,
                    _ => Provider::Codex,
                })
                .await;
            if matches!(
                self.request,
                Request::Native(_, Intent::Inspect(Provider::Grok, _))
            ) && self.grant.manage
                && let Some(identity) = &self.grant.identity
            {
                grok_host = self
                    .host
                    .grok_host(self.grant.root.clone(), identity.clone())
                    .await;
            }
            directory = self.directory().await?;
            Some(probe)
        } else {
            None
        };
        let workspace_tools = if let Request::Native(
            _,
            Intent::Inspect(provider @ (Provider::Pi | Provider::Rpi), _),
        ) = self.request
            && probe
                .as_ref()
                .is_some_and(|p| p.status == crate::domain::native::Status::Ready)
        {
            Some(self.host.workspace_tools(provider).await)
        } else {
            None
        };
        if matches!(
            self.request,
            Request::Native(_, Intent::Inspect(Provider::Rpi, _))
        ) && workspace_tools == Some(false)
            && let Some(catalog) = &mut probe
        {
            for model in &mut catalog.models {
                model.inputs.retain(|&input| input == "text");
            }
        }
        let agy_agents = if matches!(
            self.request,
            Request::Native(_, Intent::Inspect(Provider::Agy, _))
        ) && probe
            .as_ref()
            .is_some_and(|p| p.status == crate::domain::native::Status::Ready)
        {
            self.host.agy_agents().await
        } else {
            Some(Vec::new())
        };
        Ok(Observation {
            agy_agents,
            grok_host,
            workspace_tools,
            request: self.request,
            grant: self.grant,
            directory,
            probe,
        })
    }
}
