//! The deterministic Mock owns the catalog and its sole read-only command.
use crate::{
    application::login::{
        native::{Command, Entry, ReadOnlyAdapter},
        projects::{Error, ProjectResult},
    },
    domain::profiles::Launch,
};

pub(crate) struct Reader(pub Launch);

impl ReadOnlyAdapter for Reader {
    fn entries(&self) -> Option<&'static [Entry]> {
        const ENTRIES: &[Entry] = &[
            Entry::ConnectedMcp("fixture"),
            Entry::Skill("summary"),
            Entry::Hook("before-turn"),
            Entry::Plugin("sample"),
            Entry::Extension("metrics"),
            Entry::Command(Command::Status),
        ];
        (self.0.model() == "deterministic").then_some(ENTRIES)
    }

    fn invoke(&self, command: Command) -> ProjectResult<Launch> {
        match command {
            Command::Status if self.entries().is_some() => Ok(self.0),
            _ => Err(Error::Unsupported),
        }
    }
}
