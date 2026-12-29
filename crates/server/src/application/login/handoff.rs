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
use sha2::{Digest, Sha256};

#[derive(Clone)]
pub(crate) struct Query {
    pub inputs: preflight::Query,
    pub target: String,
    pub native: Option<Native>,
    pub mode: Mode,
    pub first: Option<String>,
}

#[derive(Clone, PartialEq, Eq)]
pub(crate) struct Native {
    pub revision: i64,
    pub model: String,
    pub effort: String,
}

#[derive(PartialEq, Eq)]
pub(crate) struct Destination {
    pub native: Option<Native>,
    pub source_model: String,
    pub profile: String,
    pub revision: i64,
    pub launch: Launch,
}

impl Destination {
    pub(crate) fn model(&self) -> &str {
        self.native
            .as_ref()
            .map_or(self.launch.model(), |n| n.model.as_str())
    }
    pub(crate) fn capacity(&self) -> usize {
        if self.launch.model() == "compact" {
            4096
        } else {
            64 * 1024
        }
    }
}

#[derive(PartialEq, Eq)]
pub(crate) struct Coverage {
    pub previous: Option<i64>,
    pub missing: Vec<String>,
}

#[derive(PartialEq, Eq)]
pub(crate) struct History {
    pub destination: Destination,
    pub messages: Vec<Message>,
    pub share_revision: i64,
    pub through: i64,
    pub coverage: Coverage,
    pub queue: Vec<String>,
}

impl History {
    // An extractive summary can hide a changed suffix or an older item.
    // Bind the complete ordered input privately, outside the public draft.
    pub(crate) fn hold_digest(&self, draft: [u8; 32]) -> [u8; 32] {
        let mut hash = Sha256::new();
        hash.update(b"yiwo.handoff.hold.v1\0");
        hash.update(draft);
        for message in &self.messages {
            for field in [&message.id, &message.role, &message.text] {
                hash.update((field.len() as u64).to_be_bytes());
                hash.update(field.as_bytes());
            }
        }
        hash.finalize().into()
    }
}

pub(crate) struct Plan {
    pub inputs: preflight::Plan,
    pub history: History,
}

pub(crate) struct Preview {
    pub inputs: preflight::Preview,
    pub destination: Destination,
    pub through: i64,
    pub coverage: Coverage,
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
        let valid_target = match (&q.native, q.target.as_str()) {
            (Some(n), "rpi") => {
                (1..=9_007_199_254_740_991).contains(&n.revision)
                    && crate::domain::native::rpi_target(&n.model, &n.effort).is_some()
            }
            (Some(n), "claude") => {
                n.revision == 1
                    && yiwocode_protocol::native::model_id(&n.model)
                    && crate::domain::native::Provider::Claude.handoff_effort()
                        == Some(n.effort.as_str())
            }
            (None, "mock") => true,
            (None, _) => Alias::parse(q.target.clone()).is_some(),
            _ => false,
        };
        if !q.mode.valid()
            || q.first.as_deref().is_some_and(|s| s.trim().is_empty())
            || !valid_target
            || q.inputs.sources.len() > 8
            || (!q.inputs.sources.is_empty() && !matches!(q.mode, Mode::Summary(_)))
        {
            return Err(Error::Invalid);
        }
        for (i, source) in q.inputs.sources.iter().enumerate() {
            let Source::Project(path) = source else {
                return Err(Error::Invalid);
            };
            if !crate::domain::workspace::valid_path(path) || q.inputs.sources[..i].contains(source)
            {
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
        current: &Self,
        q: Query,
        files: Vec<preflight::ProjectFile>,
        reserve: bool,
    ) -> ProjectResult<Preview> {
        if self.history != current.history {
            return Err(Error::Conflict);
        }
        let inputs = self.inputs.release_for(
            &current.inputs,
            q.inputs,
            files,
            self.history.destination.launch,
            reserve,
        )?;
        if self.history.destination.native.is_some()
            && inputs.parts.iter().any(|(_, o)| o.media() != "text/plain")
        {
            return Err(Error::Unsupported);
        }
        let content = q
            .mode
            .build(self.history.messages)
            .ok_or(Error::Unsupported)?;
        Ok(Preview {
            inputs,
            destination: self.history.destination,
            through: self.history.through,
            coverage: self.history.coverage,
            queue: self.history.queue,
            content,
            first: q.first,
        })
    }
}
