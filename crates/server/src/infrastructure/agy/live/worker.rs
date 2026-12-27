//! Fixed AGY launch profile for the dedicated subreaper.
use super::{Agy, models, options, process::commands, records};
use crate::infrastructure::supervisor::worker;
use std::process::{Command, ExitCode};

pub(super) fn wrap(native: &Command, rpc: &Agy) -> Command {
    let mut cmd = worker::wrap(native, "--internal-agy-worker");
    if let Some(model) = models::agy() {
        cmd.env(models::AGY_ENV, model);
    }
    cmd.arg(if rpc.resumed {
        rpc.identity.conversation.as_str()
    } else {
        "-"
    });
    cmd
}

pub(crate) fn run(parent: &str, conversation: &str) -> ExitCode {
    let id = (conversation != "-").then_some(conversation);
    if id.is_some_and(|s| !records::uuid(s)) {
        return ExitCode::from(2);
    }
    let Ok([mut cmd, _, _]) = commands() else {
        return ExitCode::from(2);
    };
    let Some(model) = models::agy() else {
        return ExitCode::from(2);
    };
    cmd.args(Agy::arguments(id)).args(options(model));
    worker::run(parent, cmd, 1)
}
