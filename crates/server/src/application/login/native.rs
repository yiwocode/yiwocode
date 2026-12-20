//! Only pure, synchronous, in-process observations belong here. Stateful
//! commands or external I/O require the durable dispatch and recovery path.
use super::{
    LoginFlow, PasswordSession,
    commands::valid_request_id,
    projects::{Error, ProjectResult},
    sessions::SessionStore,
};
use crate::domain::{authorization::SessionId, profiles::Launch};

#[derive(Clone, Copy)]
pub(crate) enum Command {
    Status,
}

impl Command {
    pub(crate) fn name(self) -> &'static str {
        match self {
            Self::Status => "/status",
        }
    }
}

pub(crate) enum Entry {
    ConnectedMcp(&'static str),
    Skill(&'static str),
    Hook(&'static str),
    Plugin(&'static str),
    Extension(&'static str),
    Command(Command),
}

pub(crate) trait ReadOnlyAdapter {
    fn entries(&self) -> Option<&'static [Entry]>;
    fn invoke(&self, command: Command) -> ProjectResult<Launch>;
}

pub(crate) struct Target<A> {
    pub binding: String,
    pub revision: i64,
    pub profile: String,
    pub profile_revision: i64,
    pub adapter: A,
}

pub(crate) struct Query {
    pub request: String,
    pub binding: String,
    pub revision: i64,
    pub command: String,
}

pub(crate) enum Observation {
    Catalog(Option<&'static [Entry]>),
    Status(String, Command, Launch),
}

pub(crate) struct Reply {
    pub session: SessionId,
    pub binding: String,
    pub revision: i64,
    pub profile: String,
    pub profile_revision: i64,
    pub observation: Observation,
}

impl<S: SessionStore> LoginFlow<S> {
    pub(crate) async fn native(
        &mut self,
        actor: &PasswordSession,
        session: SessionId,
        query: Option<Query>,
    ) -> ProjectResult<Reply> {
        self.require_access(actor, actor.binding)?;
        if let Some(q) = query.as_ref()
            && (!valid_request_id(&q.request) || q.revision < 0)
        {
            return Err(Error::Invalid);
        }
        let target = self
            .store
            .native_reader(actor, session, &*self.clock)
            .await?;
        // The service remains exclusively borrowed through this local read.
        target.read(session, query)
    }
}

impl<A: ReadOnlyAdapter> Target<A> {
    fn read(self, session: SessionId, query: Option<Query>) -> ProjectResult<Reply> {
        let entries = self.adapter.entries();
        let observation = match query {
            None => Observation::Catalog(entries),
            Some(q) => {
                if q.binding != self.binding || q.revision != self.revision {
                    return Err(Error::Conflict);
                }
                let command = entries
                    .into_iter()
                    .flatten()
                    .find_map(|entry| match entry {
                        Entry::Command(command) if command.name() == q.command => Some(*command),
                        _ => None,
                    })
                    .ok_or(Error::Unsupported)?;
                Observation::Status(q.request, command, self.adapter.invoke(command)?)
            }
        };
        Ok(Reply {
            session,
            binding: self.binding,
            revision: self.revision,
            profile: self.profile,
            profile_revision: self.profile_revision,
            observation,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::RefCell;

    struct Recording<'a>(&'a RefCell<Vec<&'static str>>, bool);
    impl ReadOnlyAdapter for Recording<'_> {
        fn entries(&self) -> Option<&'static [Entry]> {
            Some(if self.1 {
                &[Entry::Command(Command::Status)]
            } else {
                &[Entry::Skill("/status")]
            })
        }

        fn invoke(&self, command: Command) -> ProjectResult<Launch> {
            self.0.borrow_mut().push(command.name());
            Err(Error::Busy)
        }
    }

    #[test]
    fn only_advertised_commands_reach_the_adapter_and_failure_is_preserved() {
        let calls = RefCell::new(Vec::new());
        let read = |advertised, name: &str, revision| {
            Target {
                binding: "binding".into(),
                revision: 2,
                profile: "mock".into(),
                profile_revision: 1,
                adapter: Recording(&calls, advertised),
            }
            .read(
                SessionId::from(1),
                Some(Query {
                    request: "req".into(),
                    binding: "binding".into(),
                    revision,
                    command: name.into(),
                }),
            )
        };
        assert!(matches!(read(false, "/status", 2), Err(Error::Unsupported)));
        assert!(matches!(
            read(true, "/status extra", 2),
            Err(Error::Unsupported)
        ));
        assert!(matches!(read(true, "/status", 1), Err(Error::Conflict)));
        assert!(calls.borrow().is_empty());
        assert!(matches!(read(true, "/status", 2), Err(Error::Busy)));
        assert_eq!(*calls.borrow(), ["/status"]);
    }
}
