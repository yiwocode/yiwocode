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
