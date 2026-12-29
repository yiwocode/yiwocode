//! A catalog read or an explicit, correlated adapter status query.
//! Never expose launch environment fields or unfiltered provider frames.
use super::{Result, response::Reply};
use crate::{
    application::login::native::{self, Entry, Observation, Query},
    domain::authorization::SessionId,
};
use serde::Deserialize;
use serde_json::{Value, json};
use yiwocode_protocol::{error::ErrorCode::*, http};

#[derive(Deserialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
struct Invocation {
    request_id: String,
    binding_id: String,
    expected_revision: i64,
    command: String,
}

pub(super) fn session(path: &str) -> Option<SessionId> {
    path.strip_prefix("sessions/")
        .and_then(|s| s.strip_suffix("/native"))
        .and_then(SessionId::decode)
}

pub(super) fn decode(bytes: &[u8]) -> Result<Query> {
    let input: Invocation = http::decode(http::VERSION, bytes).map_err(|_| InvalidArgument)?;
    Ok(Query {
        request: input.request_id,
        binding: input.binding_id,
        revision: input.expected_revision,
        command: input.command,
    })
}

fn entry(item: &Entry) -> Value {
    let (kind, name, status) = match *item {
        Entry::ConnectedMcp(name) => ("mcp", name, "connected"),
        Entry::Skill(name) => ("skill", name, "enabled"),
        Entry::Hook(name) => ("hook", name, "enabled"),
        Entry::Plugin(name) => ("plugin", name, "enabled"),
        Entry::Extension(name) => ("extension", name, "enabled"),
        Entry::Command(command) => ("command", command.name(), "available"),
    };
    json!({"kind":kind,"name":name,"status":status})
}

pub(super) fn reply(result: native::Reply) -> Reply {
    let mut body = json!({"sessionId":result.session.encode(),"bindingId":result.binding,
        "profileId":result.profile,"profileRevision":result.profile_revision,
        "revision":result.revision,"owner":"adapter"});
    match result.observation {
        Observation::Catalog(Some(entries)) => {
            body["state"] = json!("available");
            body["entries"] = Value::Array(entries.iter().map(entry).collect());
        }
        Observation::Catalog(None) => {
            body["state"] = json!("unavailable");
            body["reason"] = json!("unsupported");
            body["entries"] = json!([]);
        }
        Observation::Status(id, command, launch) => {
            body["requestId"] = json!(id);
            body["command"] = json!(command.name());
            body["result"] = json!({"model":launch.model(),"reasoning":launch.reasoning()});
        }
    }
    Reply::new(body.to_string())
}

pub(super) fn composer(provider: crate::domain::native::Provider) -> Value {
    json!({
        "project": provider.project_input(),
        "device": provider.device_input(),
        "catalogModels": provider.catalog_models(),
        "profileSlots": provider.profile_slots(),
        "optionalReads": provider.optional_reads(),
        "sessionApprovals": true,
        "plan": provider.plan_input(),
        "bang": provider.bang_input(),
        "syntax": provider.command_syntax(),
        "forkBeforeUser": provider.fork_before_user(),
        "handoffTargets": provider.handoff_targets(),
        "handoffEffort": provider.handoff_effort(),
    })
}

pub(super) fn capabilities(report: crate::application::login::capabilities::Report) -> Reply {
    use crate::domain::native::Status;
    let s = report.scope;
    let status = match report.status {
        Status::Ready => "ready",
        Status::Missing => "missing",
        Status::MissingModel => "missingModel",
        Status::SignedOut => "signedOut",
        Status::UnsupportedLogin => "unsupportedLogin",
        Status::Unsupported => "unsupported",
        Status::Unavailable => "unavailable",
    };
    let mut body = json!({
        "sessionId":s.session.encode(),"bindingId":s.binding,"profileId":s.profile,"profileRevision":s.profile_revision,
        "model":s.model,"effort":s.effort,"revision":s.revision,"generation":s.generation,
        "status":status,"version":report.version,"state":s.state,"literal":report.literal,
        "composer":composer(s.provider), "capabilityCatalog":report.catalog
    });
    if let Some(role) = report.agy_role {
        body["agyRole"] = json!(role);
    }
    if let Some((used, limit)) = report.grok_context {
        body["grokContext"] = json!({"used":used,"limit":limit});
    }
    if report.grok_plan {
        body["grokPlan"] = json!(true);
    }
    if let Some(host) = report.agy {
        body["agyHost"] = json!(host);
    }
    if let Some(defaults) = &report.defaults {
        body["turnDefaults"] = json!(defaults);
    }
    if !report.resources.is_empty() {
        body["promptResources"] = json!(report.resources);
    }
    if !report.pi_cycle.is_empty() {
        body["turnCycle"] = json!(report.pi_cycle);
    }
    if let Some(tree) = report.tree {
        body["sessionTree"] = json!(tree);
    }
    if let Some(session) = report.claude {
        body["claudeSession"] = json!(session);
    }
    if s.provider == crate::domain::native::Provider::Rpi && report.status == Status::Ready {
        body["observedMcpTools"] = json!(s.observed_mcp);
    }
    Reply::new(body.to_string())
}
