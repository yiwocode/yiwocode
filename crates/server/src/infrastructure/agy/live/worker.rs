//! Fixed AGY launch profile for the dedicated subreaper.
use super::{Agy, models, options, process::commands, records};
use crate::infrastructure::supervisor::worker;
use std::process::{Command, ExitCode};

pub(super) fn wrap(
    native: &Command,
    rpc: &Agy,
    model: &str,
    effort: &str,
    embedded: bool,
    plan: bool,
) -> super::Result<Command> {
    let mut cmd = worker::wrap(native, "--internal-agy-worker");
    cmd.env(models::AGY_ENV, model)
        .env("YIWOCODE_AGY_WORKER_EFFORT", effort)
        .env(
            "YIWOCODE_AGY_WORKER_MODE",
            if plan { "plan" } else { "accept-edits" },
        )
        .env(
            "YIWOCODE_AGY_WORKER_EMBEDDED",
            if embedded { "1" } else { "0" },
        );
    if let Some(fields) = rpc.coding.as_ref().and_then(|t| t.fields.as_ref()) {
        cmd.env(
            "YIWOCODE_AGY_WORKER_FIELDS",
            serde_json::to_string(fields).map_err(super::AgyError::from)?,
        );
    }
    cmd.arg(if rpc.resumed {
        rpc.identity.conversation.as_str()
    } else {
        "-"
    });
    Ok(cmd)
}

pub(crate) fn run(parent: &str, conversation: &str) -> ExitCode {
    let id = (conversation != "-").then_some(conversation);
    if id.is_some_and(|s| !records::uuid(s)) {
        return ExitCode::from(2);
    }
    let Ok([mut cmd, _]) = commands() else {
        return ExitCode::from(2);
    };
    let Some(model) = models::agy() else {
        return ExitCode::from(2);
    };
    let effort = std::env::var("YIWOCODE_AGY_WORKER_EFFORT").unwrap_or_else(|_| "default".into());
    if !yiwocode_protocol::native::agy_effort(&effort) {
        return ExitCode::from(2);
    }
    let embedded = std::env::var("YIWOCODE_AGY_WORKER_EMBEDDED").as_deref() == Ok("1");
    let plan = match std::env::var("YIWOCODE_AGY_WORKER_MODE").as_deref() {
        Ok("plan") => true,
        Ok("accept-edits") => false,
        _ => return ExitCode::from(2),
    };
    cmd.args(Agy::arguments(id))
        .args(options(model, &effort, embedded, plan));
    if let Some(raw) = std::env::var_os("YIWOCODE_AGY_WORKER_AGENT") {
        let Some(name) = raw
            .to_str()
            .filter(|v| yiwocode_protocol::native::host::AgyAgent::valid_name(v))
        else {
            return ExitCode::from(2);
        };
        cmd.args(["--agent", name]);
    }
    if let Some(raw) = std::env::var_os("YIWOCODE_AGY_WORKER_FIELDS") {
        let Some(fields) = raw
            .to_str()
            .and_then(|s| serde_json::from_str::<super::Fields>(s).ok())
            .filter(|f| f.valid())
        else {
            return ExitCode::from(2);
        };
        cmd.arg("--json-schema").arg(fields.schema().to_string());
    }
    worker::run(parent, cmd, 1)
}
