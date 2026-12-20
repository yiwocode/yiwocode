//! Read the authorized source twice around bounded workspace I/O. This
//! operation has no adapter, writer, command or dispatch capability.
use super::{
    LoginFlow, PasswordSession,
    preflight::{self, Source},
    projects::{Error, ProjectResult},
    sessions::SessionStore,
};
use crate::domain::{
    handoff::{Content, Message, Mode, eligible},
    profiles::{Alias, Launch},
};

pub(crate) struct Query {
    pub inputs: preflight::Query,
    pub target: String,
    pub mode: Mode,
    pub first: Option<String>,
}

#[derive(PartialEq, Eq)]
pub(crate) struct Destination {
    pub profile: String,
    pub revision: i64,
    pub launch: Launch,
}

impl Destination {
    pub(crate) fn capacity(&self) -> usize {
        if self.launch.model() == "compact" {
            4096
        } else {
            64 * 1024
        }
    }
}

#[derive(PartialEq, Eq)]
pub(crate) struct History {
    pub destination: Destination,
    pub messages: Vec<Message>,
    pub through: i64,
    pub queue: Vec<String>,
}

pub(crate) struct Plan {
    pub inputs: preflight::Plan,
    pub history: History,
}

pub(crate) struct Preview {
    pub inputs: preflight::Preview,
    pub destination: Destination,
    pub through: i64,
    pub queue: Vec<String>,
    pub content: Content,
    pub first: Option<String>,
}

impl<S: SessionStore> LoginFlow<S> {
    pub(crate) async fn handoff_plan(
        &mut self,
        actor: &PasswordSession,
        q: &Query,
    ) -> ProjectResult<Plan> {
        self.require_access(actor, actor.binding)?;
        if !q.mode.valid()
            || q.first.as_deref().is_some_and(|s| s.trim().is_empty())
            || (q.target != "mock" && Alias::parse(q.target.clone()).is_none())
            || q.inputs.sources.len() > 8
            || (!q.inputs.sources.is_empty() && !matches!(q.mode, Mode::Summary(_)))
        {
            return Err(Error::Invalid);
        }
        for (i, source) in q.inputs.sources.iter().enumerate() {
            let Source::Project(path) = source else {
                return Err(Error::Invalid);
            };
            if !preflight::valid_path(path) || q.inputs.sources[..i].contains(source) {
                return Err(Error::Invalid);
            }
            if !eligible(path) {
                return Err(Error::Unsupported);
            }
        }
        if matches!(&q.mode,Mode::Summary(Some(s)) if !eligible(s))
            || q.first.as_deref().is_some_and(|s| !eligible(s))
        {
            return Err(Error::Unsupported);
        }
        self.store.handoff_plan(actor, q, &*self.clock).await
    }
}

impl Plan {
    pub(crate) fn release(
        self,
        current: Self,
        q: Query,
        files: Vec<preflight::ProjectFile>,
    ) -> ProjectResult<Preview> {
        if self.history != current.history {
            return Err(Error::Conflict);
        }
        let inputs = self.inputs.release_for(
            current.inputs,
            q.inputs,
            files,
            self.history.destination.launch,
        )?;
        let content = q
            .mode
            .build(self.history.messages)
            .ok_or(Error::Unsupported)?;
        Ok(Preview {
            inputs,
            destination: self.history.destination,
            through: self.history.through,
            queue: self.history.queue,
            content,
            first: q.first,
        })
    }
}
