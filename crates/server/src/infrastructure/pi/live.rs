//! One supervised Pi SDK run per durable delivery. No transcript leaves the
//! native directory except authorized projections and explicit text exports.
mod branch;
mod export;
pub(crate) use branch::Branch;
pub(crate) use export::export;
pub(crate) mod dialogs;
mod process;
#[cfg(test)]
mod tests;

use crate::application::login::capabilities::PiReading;
use crate::{
    application::login::follow_up::{Key, LiveAction, Submission},
    domain::{
        display::{
            MAX,
            Measurement::{Estimated, Native},
            context::{ContextReading, ContextUpdate},
            usage::Count,
        },
        native::{Model, Probe, Status, rpi_target},
    },
    infrastructure::{
        coding::{ChildStage, Event, NativeTotals},
        data, supervisor,
    },
};
use serde::Deserialize;
use serde_json::json;
use std::{io, path::Path, time::Duration};
use tokio::time::timeout;
use yiwocode_protocol::native::tree::Navigation;

#[cfg(target_os = "linux")]
pub(crate) use process::agent_dir;
type Result<T> = std::result::Result<T, Error>;

#[derive(thiserror::Error)]
pub(crate) enum Error {
    #[error("Pi SDK or Node not installed")]
    Missing,
    #[error("Pi model unavailable")]
    Model,
    #[error("inconsistent Pi SDK observation")]
    Protocol,
    #[error("Pi export exceeds the download limit")]
    ExportSize,
    #[error("Pi SDK transport failed")]
    Io(#[from] io::Error),
    #[error("Pi SDK frame failed")]
    Json(#[from] serde_json::Error),
    #[error("Pi SDK timeout")]
    Timeout(#[from] tokio::time::error::Elapsed),
    #[error("Pi SDK process failed")]
    Process(#[from] supervisor::Error),
    #[error("Pi SDK directory failed")]
    Directory(#[from] data::DirectoryError),
    #[error("Pi SDK initialization failed")]
    Worker(#[from] tokio::task::JoinError),
}
impl std::fmt::Debug for Error {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        std::fmt::Display::fmt(self, f)
    }
}

#[derive(Deserialize)]
#[serde(tag = "type", rename_all = "snake_case", deny_unknown_fields)]
enum Frame {
    Branched {
        id: String,
        hash: String,
    },
    Exported {
        history: String,
        format: yiwocode_protocol::native::export::Format,
    },
    Catalog {
        defaults: Option<yiwocode_protocol::native::defaults::TurnDefaults>,
        tools: Vec<String>,
        version: Option<String>,
        #[serde(rename = "invalidResource")]
        invalid_resource: bool,
        resources: Vec<yiwocode_protocol::native::resource::Resource>,
        cycle: Vec<yiwocode_protocol::native::cycle::Choice>,
        models: Vec<Choice>,
        compactable: bool,
        reportable: bool,
        tree: Option<yiwocode_protocol::native::tree::Tree>,
    },
    Missing,
    Ready {
        #[serde(rename = "version")]
        _version: Option<String>,
        id: String,
        model: String,
        effort: String,
        used: Option<u64>,
        limit: u64,
    },
    ShellStarted,
    ExtensionStarted,
    Navigating {
        parent: String,
    },
    Compacting {
        parent: String,
    },
    Started {
        entry: String,
    },
    Withdrawn,
    DisplayClosed,
    Retry {
        attempt: u32,
    },
    Compressing,
    Display {
        request: serde_json::Value,
    },
    Extension {
        request: serde_json::Value,
    },
    Answered {
        key: u64,
    },
    ChildRequest,
    ChildStarted {
        id: String,
        call: String,
    },
    ChildEnded {
        id: String,
        call: String,
        state: String,
    },
    ThinkingStart,
    ThinkingEnd,
    ThinkingDelta {
        text: String,
    },
    Text {
        text: String,
    },
    Context {
        used: Option<u64>,
        limit: u64,
        totals: Option<[u64; 2]>,
    },
    Consumed {
        attempt: String,
        turn: String,
        generation: i64,
        mode: String,
        entry: String,
    },
    End {
        reason: String,
        #[serde(default)]
        removed: Vec<Removed>,
        hash: String,
        inputs: Option<u64>,
        outputs: Option<u64>,
    },
}

fn valid_id(id: &str) -> bool {
    id.len() == 36
        && id.bytes().enumerate().all(|(i, b)| match i {
            8 | 13 | 18 | 23 => b == b'-',
            _ => b.is_ascii_hexdigit(),
        })
}

pub(crate) struct Prior<'a> {
    pub service: i64,
    pub resource: Option<ResourceCheck<'a>>,
    pub bound: &'a str,
    pub subagent: bool,
    pub compact: bool,
    pub shell: bool,
    pub extension: bool,
    pub rename: bool,
    pub report: bool,
    pub navigate: Option<Navigation>,
    pub directory: &'a Path,
    pub id: &'a str,
    pub history: Option<&'a str>,
    pub generation: i64,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Choice {
    service: i64,
    image: bool,
    id: String,
    efforts: Vec<String>,
    default_effort: String,
}

fn catalog(choices: Vec<Choice>) -> Result<Vec<Model>> {
    let mut models = Vec::<Model>::new();
    for choice in choices {
        if rpi_target(&choice.id, &choice.default_effort).is_none() {
            continue;
        }
        if !(2..=9_007_199_254_740_991).contains(&choice.service)
            || models.len() >= 512
            || models.iter().any(|m| m.id == choice.id)
            || !choice.efforts.contains(&choice.default_effort)
            || choice.efforts.len() > 64
            || choice.efforts.iter().enumerate().any(|(i, e)| {
                rpi_target(&choice.id, e).is_none() || choice.efforts[..i].contains(e)
            })
        {
            return Err(Error::Protocol);
        }
        models.push(Model {
            service_revision: Some(choice.service),
            id: choice.id,
            efforts: choice.efforts,
            default_effort: choice.default_effort,
            inputs: if choice.image {
                vec!["text", "image"]
            } else {
                vec!["text"]
            },
        });
    }
    if models.is_empty() {
        return Err(Error::Model);
    }
    Ok(models)
}

#[derive(Clone, PartialEq, Eq)]
pub(crate) struct SealedBranch {
    pub service: i64,
    pub cwd: std::path::PathBuf,
    pub directory: std::path::PathBuf,
    pub id: String,
    pub history: String,
    pub model: String,
    pub effort: String,
}

fn search_tools() -> Vec<&'static str> {
    #[cfg(target_os = "linux")]
    return crate::infrastructure::coding::workspace::search_tools();
    #[cfg(not(target_os = "linux"))]
    vec![]
}

type ResourceCheck<'a> = (&'a yiwocode_protocol::native::resource::Resource, &'a str);

async fn discover(
    branch: Option<SealedBranch>,
    bound: Option<&str>,
    check: Option<ResourceCheck<'_>>,
) -> Result<(Vec<Model>, PiReading, Option<String>)> {
    let mut pipe = process::Pipe::launch(branch.as_ref().map(|b| b.directory.clone())).await?;
    let mut request = match branch {
        Some(b) => json!({"probe":true, "cwd":b.cwd, "directory":b.directory, "id":b.id,
            "history":b.history, "model":b.model, "effort":b.effort}),
        None => json!({"probe":true,"model":bound}),
    };
    if let Some((entry, text)) = check {
        request["resource"] = json!(entry);
        request["draft"] = json!(text);
    }
    let current = request["model"].as_str().unwrap_or_default().to_owned();
    let mut offered = search_tools();
    request["search"] = json!(offered);
    pipe.send(request).await?;
    let Frame::Catalog {
        defaults,
        tools,
        version,
        invalid_resource,
        resources,
        cycle,
        models,
        compactable,
        reportable,
        tree,
    } = pipe.read().await?
    else {
        return Err(Error::Protocol);
    };
    pipe.finish().await?;
    offered.extend(["read", "edit", "write", "bash"]);
    offered.retain(|name| tools.iter().any(|n| n == name));
    if offered.len() != tools.len()
        || !yiwocode_protocol::native::resource::Resource::catalog(&resources)
        || tree.as_ref().is_some_and(|t| !t.valid())
        || (compactable && tree.is_none())
    {
        return Err(Error::Protocol);
    }
    let models = catalog(models)?;
    let cycle: Vec<_> = cycle
        .into_iter()
        .filter(|r| models.iter().any(|m| m.id == r.id))
        .collect();
    if defaults.as_ref().is_some_and(|v| !v.valid()) {
        return Err(Error::Protocol);
    }
    if (!cycle.is_empty() || models.iter().any(|m| m.id == current))
        && !yiwocode_protocol::native::cycle::valid(&cycle, &current)
        || cycle.iter().any(|r| {
            !models.iter().any(|m| {
                m.id == r.id
                    && m.efforts.len() == r.efforts.len()
                    && r.efforts.iter().all(|e| m.efforts.contains(e))
            })
        })
    {
        return Err(Error::Protocol);
    }
    Ok((
        models,
        PiReading {
            defaults,
            invalid_resource,
            resources,
            cycle,
            compactable,
            reportable,
            tree,
            tools: offered,
        },
        version
            .as_deref()
            .and_then(super::super::agent_version::label),
    ))
}

async fn initialize(
    service: i64,
    cwd: &Path,
    prior: Option<&Prior<'_>>,
    selected: &str,
    level: &str,
) -> Result<Live> {
    rpi_target(selected, level).ok_or(Error::Model)?;
    let directory = prior.map(|p| p.directory.to_owned());
    let mut pipe = process::Pipe::launch(directory.clone()).await?;
    #[cfg(target_os = "linux")]
    let tools = if let Some(prior) = prior
        .filter(|p| !p.subagent && !p.compact && !p.rename && !p.report && p.navigate.is_none())
        && crate::infrastructure::coding::workspace::sandbox_available().await
    {
        crate::infrastructure::coding::workspace::Workspace::open(
            prior.directory.parent().ok_or(Error::Protocol)?,
            cwd,
            "Pi",
        )?
    } else {
        None
    };
    #[cfg(target_os = "linux")]
    let workspace = tools.as_ref().map(|tools| tools.directory());
    #[cfg(not(target_os = "linux"))]
    let workspace: Option<&Path> = None;
    pipe.send(json!({
        "service":service,
        "navigate":prior.and_then(|p|p.navigate),
        "extension":prior.is_some_and(|p|p.extension),
        "shell":prior.is_some_and(|p|p.shell),
        "report":prior.is_some_and(|p|p.report),
        "rename":prior.is_some_and(|p|p.rename),
        "compact":prior.is_some_and(|p|p.compact),
        "resource":prior.and_then(|p|p.resource.map(|(entry,_)|entry)),
        "draft":prior.and_then(|p|p.resource.map(|(_,text)|text)),
        "bound":prior.map(|p| p.bound), "model":selected,"effort":level,"workspace":workspace, "search": workspace.map(|_| search_tools()).unwrap_or_default(),
        "subagent":prior.is_some_and(|p|p.subagent),
        "cwd":cwd,"directory":directory,"id":prior.map(|p|p.id),
        "history":prior.and_then(|p|p.history)
    }))
    .await?;
    let frame = pipe.read().await?;
    if matches!(frame, Frame::Missing) {
        return Err(Error::Model);
    }
    let Frame::Ready {
        _version: _,
        id,
        model,
        effort,
        used,
        limit,
    } = frame
    else {
        return Err(Error::Protocol);
    };
    if model != selected || effort != level {
        return Err(Error::Model);
    }
    if !valid_id(&id)
        || prior.is_some_and(|p| p.id != id)
        || limit == 0
        || limit > MAX
        || used.is_some_and(|n| n > MAX)
    {
        return Err(Error::Protocol);
    }
    if prior.is_none() {
        pipe.finish().await?
    }
    Ok(Live {
        #[cfg(target_os = "linux")]
        tools,
        pipe,
        child: if prior.is_some_and(|p| p.subagent) {
            Child::Ready
        } else {
            Child::Disabled
        },
        id,
        generation: prior.map_or(0, |p| p.generation),
        retry: 0,
        denied: false,
        limit_failure: None,
        compressing: false,
        navigate: prior.and_then(|p| p.navigate),
        extension: prior.is_some_and(|p| p.extension),
        shell: prior.is_some_and(|p| p.shell),
        report: prior.is_some_and(|p| p.report),
        rename: prior.is_some_and(|p| p.rename),
        compact: prior.is_some_and(|p| p.compact),
        turn: None,
        entry: None,
        dialogs: dialogs::Dialogs::new(prior.map_or(0, |p| p.generation as u64)),
        extensions: Some(super::extensions::Entries::default()),
        receipt: Receipt::default(),
        interrupted: false,
        revision: 1,
        usage: LiveUsage::default(),
        used,
        limit,
        bytes: 0,
        terminal: None,
        history: None,
    })
}

pub(crate) async fn probe() -> Probe {
    probe_session(None, None, None).await.0
}

pub(crate) async fn probe_session(
    branch: Option<SealedBranch>,
    bound: Option<&str>,
    check: Option<ResourceCheck<'_>>,
) -> (Probe, PiReading) {
    let mut reading = PiReading::default();
    let (status, version, models) =
        match timeout(Duration::from_millis(3800), discover(branch, bound, check)).await {
            Ok(Ok((models, ready, label))) => {
                reading = ready;
                (Status::Ready, label, models)
            }
            Ok(Err(Error::Missing)) => (Status::Missing, None, vec![]),
            Ok(Err(Error::Model)) => (Status::MissingModel, None, vec![]),
            _ => (Status::Unavailable, None, vec![]),
        };
    (
        Probe {
            profile_revision: None,
            status,
            version,
            models,
        },
        reading,
    )
}

pub(crate) async fn create(cwd: &Path, model: &str, effort: &str, service: i64) -> Result<String> {
    let live = timeout(
        Duration::from_secs(5),
        initialize(service, cwd, None, model, effort),
    )
    .await??;
    Ok(live.id)
}

#[derive(Clone, Copy)]
pub(crate) enum LimitFailure {
    Rate,
    Context,
}

#[derive(Default)]
struct LiveUsage {
    totals: Option<[u64; 2]>,
    rate: crate::infrastructure::coding::ElapsedRate,
}

impl LiveUsage {
    fn observe(&mut self, totals: Option<[u64; 2]>, now: std::time::Instant) {
        let totals = totals.filter(|[input, output]| *input <= MAX && *output <= MAX);
        if totals.is_none() || self.totals != totals {
            self.rate.observe(totals.map(|pair| pair[1]), now);
            self.totals = totals;
        }
    }

    fn append(&self, items: &mut Vec<crate::domain::display::Item>, turn: &str) {
        if let Some([input, output]) = self.totals
            && let Some(counts) = (NativeTotals::Pi { input, output }).metrics("pi", turn)
        {
            items.extend(counts);
            self.rate
                .append(items, crate::domain::display::Scope::Turn(turn.into()));
        }
    }
}

pub(crate) struct Live {
    dialogs: dialogs::Dialogs,
    #[cfg(target_os = "linux")]
    tools: Option<crate::infrastructure::coding::workspace::Workspace>,
    child: Child,
    pipe: process::Pipe,
    id: String,
    pub generation: i64,
    compact: bool,
    shell: bool,
    extension: bool,
    rename: bool,
    report: bool,
    navigate: Option<Navigation>,
    compressing: bool,
    retry: u32,
    pub(crate) denied: bool,
    pub(crate) limit_failure: Option<LimitFailure>,
    turn: Option<String>,
    entry: Option<String>,
    extensions: Option<super::extensions::Entries>,
    receipt: Receipt,
    interrupted: bool,
    revision: u16,
    usage: LiveUsage,
    used: Option<u64>,
    limit: u64,
    bytes: usize,
    terminal: Option<Event>,
    pub history: Option<String>,
}

impl Live {
    pub(crate) async fn open(
        cwd: &Path,
        model: &str,
        effort: &str,
        prior: Prior<'_>,
    ) -> Result<Self> {
        if !valid_id(prior.id) || prior.generation <= 0 {
            return Err(Error::Protocol);
        }
        timeout(
            Duration::from_secs(6),
            initialize(prior.service, cwd, Some(&prior), model, effort),
        )
        .await?
    }
    pub(crate) fn display(&self, turn: &str) -> Vec<crate::domain::display::Item> {
        use crate::domain::display::{Content, Item, Kind};
        let mut items = self
            .extensions
            .as_ref()
            .map_or_else(Vec::new, |entries| entries.items().to_vec());
        if self.retry > 0 {
            items.push(Item {
                key: "ext.pi.retry".into(),
                content: Content::Text {
                    kind: Kind::Status,
                    text: format!("Pi · Retry {}", self.retry),
                },
            });
        }
        if self.revision < 1024 {
            self.usage.append(&mut items, turn);
        }
        items
    }

    pub(crate) fn reading(&self) -> (u16, ContextUpdate<'static>) {
        if self.compressing || (self.compact && self.entry.is_some()) {
            return (self.revision, ContextUpdate::Compressing);
        }
        let count = |tokens| Count {
            tokens,
            source: Native,
        };
        (
            self.revision,
            ContextUpdate::Reading(ContextReading {
                used: self.used.map(|tokens| Count {
                    tokens,
                    source: Estimated,
                }),
                limit: Some(count(self.limit)),
                aligned: true,
                complete_partition: false,
                parts: &[],
            }),
        )
    }
    pub(crate) async fn compact(&mut self, turn: &str) -> Result<()> {
        if self.turn.is_some() || !self.compact || self.generation < 2 {
            return Err(Error::Protocol);
        }
        self.turn = Some(turn.into());
        self.pipe
            .send(json!({"type":"compact","turn":turn,"generation":self.generation}))
            .await
    }
    pub(crate) async fn start(
        &mut self,
        delivery: &crate::infrastructure::coding::Delivery,
        turn: &str,
        attempt: &str,
    ) -> Result<()> {
        use crate::infrastructure::coding::{Delivery, Input};
        let Delivery::Message(parts) = delivery else {
            return Err(Error::Protocol);
        };
        let mut body = zeroize::Zeroizing::new(String::new());
        let mut images = Vec::new();
        for part in parts {
            match part {
                Input::Text(s) => body.push_str(s),
                Input::Png(bytes) => images.push(data_encoding::BASE64.encode(bytes)),
            }
        }
        let text = body.as_str();
        if self.compact
            || self.turn.is_some()
            || text.trim().is_empty()
            || text.contains('\0')
            || (!images.is_empty()
                && (self.extension
                    || self.shell
                    || self.report
                    || self.rename
                    || self.navigate.is_some()))
        {
            return Err(Error::Protocol);
        }
        if self.extension {
            let command = text.strip_prefix("/extension ").ok_or(Error::Protocol)?;
            if !yiwocode_protocol::native::local::Local::Extension(command.into()).valid() {
                return Err(Error::Protocol);
            }
            #[cfg(target_os = "linux")]
            self.tools
                .as_mut()
                .ok_or(Error::Protocol)?
                .direct_extension(command);
            self.turn = Some(turn.into());
            return self.pipe.send(json!({"type":"extension","command":command,"turn":turn,"generation":self.generation})).await;
        }
        if self.shell {
            let command = text.strip_prefix("/bash ").ok_or(Error::Protocol)?;
            if !yiwocode_protocol::native::local::Local::Bash(command.into()).valid() {
                return Err(Error::Protocol);
            }
            #[cfg(target_os = "linux")]
            self.tools
                .as_mut()
                .ok_or(Error::Protocol)?
                .direct_shell(command);
            self.turn = Some(turn.into());
            return self.pipe.send(json!({"type":"shell","command":command,"turn":turn,"generation":self.generation})).await;
        }
        if let Some(nav) = self.navigate {
            if text.strip_prefix("/tree ").and_then(Navigation::parse) != Some(nav) {
                return Err(Error::Protocol);
            }
            self.turn = Some(turn.into());
            return self.pipe.send(json!({"type":"navigate","navigate":nav,"turn":turn,"generation":self.generation})).await;
        }
        if self.report {
            let hint = text.strip_prefix("/bug-summary ").ok_or(Error::Protocol)?;
            if !yiwocode_protocol::native::local::Local::BugSummary(hint.into()).valid() {
                return Err(Error::Protocol);
            }
            self.turn = Some(turn.into());
            return self
                .pipe
                .send(json!({"type":"report","hint":hint,"turn":turn,"generation":self.generation}))
                .await;
        }
        if self.rename {
            let name = text.strip_prefix("/rename ").ok_or(Error::Protocol)?;
            if !yiwocode_protocol::native::local::Local::Rename(name.into()).valid() {
                return Err(Error::Protocol);
            }
            self.turn = Some(turn.into());
            return self
                .pipe
                .send(
                    json!({"type":"rename","title":name,"turn":turn,"generation":self.generation}),
                )
                .await;
        }
        self.turn = Some(turn.into());
        self.usage.rate.observe(Some(0), std::time::Instant::now());
        self.pipe.send(json!({"type":"start","text":text,"images":images,"turn":turn,"attempt":attempt,"generation":self.generation})).await
    }
    // Only used after an SDK end, history validation and process exit.
    pub(crate) fn removed(&self) -> &[(Key, LiveAction)] {
        if self.history.is_some() {
            &self.receipt.pending
        } else {
            &[]
        }
    }

    pub(crate) async fn interrupt(&mut self, _native: &str) -> Result<()> {
        self.interrupted = true;
        #[cfg(target_os = "linux")]
        drop(self.tools.take());
        self.pipe
            .send(json!({"type":"abort","turn":self.turn,"generation":self.generation}))
            .await
    }
    pub(crate) async fn grant_child(&mut self) -> Result<()> {
        if self.interrupted || !matches!(self.child, Child::Requested) {
            return Err(Error::Protocol);
        }
        self.child = Child::Allowed;
        self.pipe
            .send(json!({"type":"grant_child","turn":self.turn,"generation":self.generation}))
            .await
    }

    pub(crate) fn accepts_input(&self) -> bool {
        !self.compact
            && !self.rename
            && !self.report
            && !self.extension
            && !self.shell
            && self.navigate.is_none()
            && !self.compressing
            && self.retry == 0
            && self.entry.is_some()
            && self.receipt.pending.len() + self.receipt.entries.len() < 64
            && !self.interrupted
            && self.terminal.is_none()
    }
    pub(crate) async fn submit(&mut self, mode: LiveAction, input: Submission) -> Result<()> {
        if !self.accepts_input()
            || Some(&input.key.turn) != self.turn.as_ref()
            || input.key.generation != self.generation
            || !crate::infrastructure::coding::valid_prompt(&input.text)
        {
            return Err(Error::Protocol);
        }
        let op = match mode {
            LiveAction::Steer => "steer",
            LiveAction::FollowUp => "follow_up",
        };
        let frame = json!({"type":op,"turn":input.key.turn,"generation":input.key.generation,"attempt":input.key.attempt,"text":input.text.as_str()});
        self.receipt.pending.push((input.key, mode));
        self.pipe.send(frame).await
    }
    pub(crate) fn pending_read(&self, key: u64) -> Option<&str> {
        #[cfg(target_os = "linux")]
        return self.tools.as_ref()?.pending_read(key);
        #[cfg(not(target_os = "linux"))]
        {
            let _ = key;
            None
        }
    }

    #[cfg(target_os = "linux")]
    pub(crate) async fn decide(&mut self, key: u64, allow: bool) -> Result<()> {
        self.tools
            .as_mut()
            .ok_or(Error::Protocol)?
            .decide(key, allow)
            .await?;
        self.denied = (self.shell || self.extension) && !allow;
        Ok(())
    }

    pub(crate) async fn answer(&mut self, key: u64, value: &str) -> Result<()> {
        if self.interrupted || self.entry.is_none() {
            return Err(Error::Protocol);
        }
        let response = self.dialogs.answer(key, value)?;
        self.pipe.send(json!({"type":"answer","turn":self.turn,"generation":self.generation,"key":key,"response":response})).await
    }

    pub(crate) async fn next(&mut self) -> Result<Event> {
        loop {
            if self.terminal.is_some() {
                self.pipe.finish().await?;
                return self.terminal.take().ok_or(Error::Protocol);
            }
            #[cfg(target_os = "linux")]
            // The RPC response and the next tool arrive on separate transports.
            // Confirm the answer before admitting the next workspace request.
            let frame = if let Some(tools) = &mut self.tools
                && self.entry.is_some()
                && !self.dialogs.pending()
            {
                tokio::select! {biased;
                    event=tools.next()=>return Ok(event?),
                    frame=self.pipe.read()=>frame?,
                }
            } else {
                self.pipe.read().await?
            };
            #[cfg(not(target_os = "linux"))]
            let frame = self.pipe.read().await?;
            if let Some(event) = self.observe(frame)? {
                return Ok(event);
            }
        }
    }

    fn advance_reading(&mut self) -> Result<()> {
        if self.revision >= 1024 {
            return Err(Error::Protocol);
        }
        self.revision += 1;
        Ok(())
    }

    fn observe(&mut self, frame: Frame) -> Result<Option<Event>> {
        use crate::domain::display::thinking::Signal;
        match frame {
            Frame::ExtensionStarted if self.extension && self.entry.is_none() => {
                let native = format!("{}-extension-{}", self.id, self.generation);
                self.entry = Some(native.clone());
                return Ok(Some(Event::Started(native)));
            }
            Frame::ShellStarted if self.shell && self.entry.is_none() => {
                let native = format!("{}-shell-{}", self.id, self.generation);
                self.entry = Some(native.clone());
                return Ok(Some(Event::Started(native)));
            }
            Frame::Navigating { parent }
                if self.navigate.is_some() && self.entry.is_none() && valid_entry(&parent) =>
            {
                let native = format!("{}-tree-{}-{parent}", self.id, self.generation);
                self.entry = Some(parent);
                return Ok(Some(Event::Started(native)));
            }
            Frame::Compacting { parent }
                if self.compact && self.entry.is_none() && valid_entry(&parent) =>
            {
                let native = format!("{}-compact-{}-{parent}", self.id, self.generation);
                self.entry = Some(parent);
                return Ok(Some(Event::Started(native)));
            }
            Frame::Started { entry }
                if !self.compact
                    && !self.extension
                    && !self.shell
                    && self.navigate.is_none()
                    && self.entry.is_none()
                    && valid_entry(&entry) =>
            {
                let native = if self.report {
                    format!("{}-report-{}", self.id, self.generation)
                } else {
                    format!("{}-{entry}", self.id)
                };
                self.entry = Some(entry);
                return Ok(Some(Event::Started(native)));
            }
            _ if self.entry.is_none() => return Err(Error::Protocol),
            _ if self.extension
                && !matches!(
                    frame,
                    Frame::Text { .. }
                        | Frame::End { .. }
                        | Frame::Extension { .. }
                        | Frame::Answered { .. }
                        | Frame::Withdrawn
                        | Frame::Display { .. }
                        | Frame::DisplayClosed
                ) =>
            {
                return Err(Error::Protocol);
            }
            _ if self.report && !matches!(frame, Frame::End { .. } | Frame::Text { .. }) => {
                return Err(Error::Protocol);
            }
            _ if (self.compact || self.rename || self.shell || self.navigate.is_some())
                && !matches!(frame, Frame::End { .. })
                && !(matches!(frame, Frame::Retry { .. })
                    && (self.compact || self.navigate.is_some_and(|n| n.summarize))) =>
            {
                return Err(Error::Protocol);
            }
            Frame::Retry { attempt }
                if matches!(self.child, Child::Disabled)
                    && ((attempt == 0 && self.retry > 0)
                        || self.retry.checked_add(1) == Some(attempt)) =>
            {
                self.retry = attempt;
                self.advance_reading()?;
            }
            Frame::DisplayClosed if matches!(self.child, Child::Disabled) => {
                if self.extensions.take().is_some() {
                    self.advance_reading()?;
                }
            }
            Frame::Compressing if !self.compressing && matches!(self.child, Child::Disabled) => {
                self.compressing = true;
                self.advance_reading()?;
            }
            Frame::Context {
                used,
                limit,
                totals,
            } if limit == self.limit && used.is_none_or(|n| n <= MAX) => {
                self.usage.observe(totals, std::time::Instant::now());
                self.used = used;
                self.compressing = false;
                self.advance_reading()?;
            }
            Frame::Withdrawn if self.dialogs.pending() => {
                return Ok(Some(Event::UnsupportedQuestion));
            }
            Frame::Display { request } if matches!(self.child, Child::Disabled) => {
                // Reserve revision space for context readings between durable
                // events. Invalid or excessive passive output clears only the
                // display channel. A pending decision remains answerable.
                if !self.interrupted && self.extensions.is_some() {
                    self.advance_reading()?;
                    if self.revision >= 768
                        || self
                            .extensions
                            .as_mut()
                            .is_some_and(|entries| entries.display(&request).is_err())
                    {
                        self.extensions = None;
                    }
                }
            }
            Frame::Extension { request } if matches!(self.child, Child::Disabled) => {
                if !self.interrupted {
                    return self.dialogs.request(request).map(Some);
                }
            }
            Frame::Answered { key } => return self.dialogs.resolve(key).map(Some),
            Frame::ChildRequest if matches!(self.child, Child::Ready) => {
                self.child = Child::Requested;
                return Ok(Some(Event::ChildRequest));
            }
            child @ (Frame::ChildStarted { .. } | Frame::ChildEnded { .. }) => {
                return self
                    .child
                    .accept(&self.id, child)
                    .map(|stage| Some(Event::Child(stage)));
            }
            Frame::ThinkingStart => return Ok(Some(Event::Thinking(Signal::Start))),
            Frame::ThinkingEnd => return Ok(Some(Event::Thinking(Signal::End))),
            Frame::ThinkingDelta { text } => return Ok(Some(Event::Thinking(Signal::Delta(text)))),
            Frame::Text { text } if !text.is_empty() && self.bytes + text.len() <= 65536 => {
                self.bytes += text.len();
                return Ok(Some(Event::Text(text)));
            }
            input @ Frame::Consumed { .. } => {
                return self.receipt.consume(self.entry.as_deref(), input).map(Some);
            }
            Frame::End {
                reason,
                removed,
                hash,
                inputs,
                outputs,
            } if hash.len() == 64
                && hash
                    .bytes()
                    .all(|b| b.is_ascii_digit() || matches!(b, b'a'..=b'f'))
                && !self.compressing
                && self.retry == 0 =>
            {
                let totals = match (inputs, outputs) {
                    (Some(input), Some(output)) if input <= MAX && output <= MAX => {
                        Some(NativeTotals::Pi { input, output })
                    }
                    (None, None) => None,
                    _ => return Err(Error::Protocol),
                };
                if matches!(self.child, Child::Running { .. })
                    || (self.dialogs.pending() && !self.interrupted)
                {
                    return Err(Error::Protocol);
                }
                #[cfg(target_os = "linux")]
                if self.tools.as_ref().is_some_and(|tools| !tools.idle()) {
                    return Err(Error::Protocol);
                }
                self.receipt.verify_end(&removed)?;
                let ordinary = !self.compact
                    && !self.extension
                    && !self.shell
                    && !self.rename
                    && !self.report
                    && self.navigate.is_none();
                let terminal = match reason.as_str() {
                    "navigated"
                        if self.navigate.is_some_and(|nav| !nav.summarize) && totals.is_none() =>
                    {
                        Event::Completed(None)
                    }
                    "summarized" if self.navigate.is_some_and(|nav| nav.summarize) => {
                        Event::Completed(totals)
                    }
                    "extension" if self.extension && !self.denied && totals.is_none() => {
                        Event::Completed(None)
                    }
                    "shell" if self.shell && totals.is_none() => Event::Completed(None),
                    "reported" if self.report && self.bytes > 0 && totals.is_none() => {
                        Event::Completed(None)
                    }
                    "renamed" if self.rename && totals.is_none() => Event::Completed(None),
                    "compacted" if self.compact => Event::Completed(totals),
                    "stop" if ordinary && self.bytes > 0 => Event::Completed(totals),
                    "aborted" if self.interrupted => Event::Interrupted,
                    "limited" if ordinary => {
                        self.limit_failure = Some(LimitFailure::Rate);
                        Event::Failed
                    }
                    "overflow" if ordinary => {
                        self.limit_failure = Some(LimitFailure::Context);
                        Event::Failed
                    }
                    "error" => Event::Failed,
                    _ => return Err(Error::Protocol),
                };
                self.history = Some(hash);
                self.terminal = Some(terminal);
            }
            _ => return Err(Error::Protocol),
        }
        Ok(None)
    }
}

enum Child {
    Disabled,
    Ready,
    Requested,
    Allowed,
    Running { id: String, call: String },
    Ended,
}

impl Child {
    fn accept(&mut self, parent: &str, frame: Frame) -> Result<ChildStage> {
        match frame {
            Frame::ChildStarted { id, call }
                if matches!(self, Self::Allowed)
                    && valid_id(&id)
                    && !parent.eq_ignore_ascii_case(&id)
                    && !call.trim().is_empty()
                    && call.len() <= 256
                    && !call.chars().any(char::is_control) =>
            {
                *self = Self::Running { id, call };
                Ok(ChildStage::Spawned)
            }
            Frame::ChildEnded { id, call, state } if matches!(self, Self::Running {id:running,call:tool} if *running == id && *tool == call) =>
            {
                let stage = match state.as_str() {
                    "completed" => ChildStage::Completed,
                    "interrupted" => ChildStage::Interrupted,
                    "failed" => ChildStage::Failed,
                    _ => return Err(Error::Protocol),
                };
                *self = Self::Ended;
                Ok(stage)
            }
            _ => Err(Error::Protocol),
        }
    }
}

fn valid_entry(s: &str) -> bool {
    s.len() == 8 && s.bytes().all(|b| b.is_ascii_hexdigit())
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Removed {
    attempt: String,
    generation: i64,
    turn: String,
    mode: String,
}

#[derive(Default)]
struct Receipt {
    pending: Vec<(Key, LiveAction)>,
    entries: Vec<String>,
}

impl Receipt {
    // Steering may overtake a follow-up. Within each native queue the
    // receipts must be FIFO. No queued item can silently disappear.
    fn next(&self, mode: &str) -> Option<usize> {
        self.pending.iter().position(|(_, action)| {
            matches!(
                (action, mode),
                (LiveAction::Steer, "steer") | (LiveAction::FollowUp, "follow_up")
            )
        })
    }

    fn verify_end(&self, removed: &[Removed]) -> Result<()> {
        if self.pending.len() != removed.len() {
            return Err(Error::Protocol);
        }
        let queues = self
            .pending
            .iter()
            .filter(|(_, a)| matches!(a, LiveAction::Steer))
            .chain(
                self.pending
                    .iter()
                    .filter(|(_, a)| matches!(a, LiveAction::FollowUp)),
            );
        for ((key, action), item) in queues.zip(removed) {
            if key.attempt != item.attempt
                || key.generation != item.generation
                || key.turn != item.turn
                || !matches!(
                    (action, item.mode.as_str()),
                    (LiveAction::Steer, "steer") | (LiveAction::FollowUp, "follow_up")
                )
            {
                return Err(Error::Protocol);
            }
        }
        Ok(())
    }

    fn consume(&mut self, parent: Option<&str>, frame: Frame) -> Result<Event> {
        let Frame::Consumed {
            attempt,
            turn,
            generation,
            mode,
            entry,
        } = frame
        else {
            return Err(Error::Protocol);
        };
        let index = self.next(&mode).ok_or(Error::Protocol)?;
        let (key, _) = &self.pending[index];
        if !valid_entry(&entry)
            || parent.is_none_or(|id| id == entry)
            || self.entries.contains(&entry)
            || key.turn != turn
            || key.generation != generation
            || key.attempt != attempt
        {
            return Err(Error::Protocol);
        }
        self.entries.push(entry);
        let (key, action) = self.pending.remove(index);
        Ok(Event::Consumed(key, action))
    }
}
