//! Closed PATCH input and metadata for administrator clients.
use super::{Reply, Result, State, projects, public, request::single, setup};
use crate::application::login::{
    PasswordSession, SetupStore,
    settings::{Decision, Save},
};
use crate::domain::settings::{self, Changes, Limit, Settings, Value};
use hyper::{Method, Request, Response};
use serde_json::json;
use yiwocode_protocol::{error::ErrorCode::*, http};

#[derive(serde::Deserialize)]
#[serde(deny_unknown_fields)]
struct Patch {
    changes: http::OverrideFields,
}

fn changes(data: &[u8]) -> Result<Changes> {
    let Patch {
        changes: http::OverrideFields(mut raw),
    } = http::decode(http::VERSION, data).map_err(|_| InvalidArgument)?;
    let mut changes = Changes::new();
    for field in settings::fields() {
        if let Some(value) = raw.remove(field.name) {
            if matches!(field.limit, Limit::Fixed) {
                return Err(InvalidArgument);
            }
            let new = if value.is_null() {
                None
            } else {
                Some(
                    value
                        .as_u64()
                        .and_then(|n| field.number(n))
                        .or_else(|| value.as_str().and_then(|s| field.choice(s)))
                        .ok_or(InvalidArgument)?,
                )
            };
            changes.insert(field.name, new);
        }
    }
    if !raw.is_empty() || changes.is_empty() {
        return Err(InvalidArgument);
    }
    Ok(changes)
}

fn wire(value: Value) -> serde_json::Value {
    match value {
        Value::Choice(text) => text.into(),
        Value::Number(n) => n.into(),
    }
}

fn reply(
    settings: &Settings,
    current: &Settings,
    host: crate::MockLimits,
    boot: Option<Value>,
) -> Reply {
    let limits = host.resolve(current);
    let mut items = serde_json::Map::new();
    for field in settings::fields() {
        let saved = settings.overrides().get(field.name).copied();
        let active = if field.name == "restart" {
            boot
        } else {
            current.overrides().get(field.name).copied()
        };
        let effective = match field.name {
            "activeTurns" => Value::Number(limits.turns().into()),
            "residentAgents" => Value::Number(limits.residents().into()),
            _ => active.unwrap_or(field.default),
        };
        let ceiling = host.ceiling(field.name);
        let budget = matches!(field.name, "activeTurns" | "residentAgents");
        let source = if budget {
            match (current.overrides().get(field.name), ceiling) {
                (Some(Value::Number(n)), Some(cap)) if *n > u16::from(cap) => "host",
                (Some(_), _) => "administrator",
                (None, Some(_)) => "host",
                (None, None) => "default",
            }
        } else if active.is_some() {
            "administrator"
        } else {
            "default"
        };
        let mut item = json!({
            "value":wire(saved.unwrap_or(field.default)), "default":wire(field.default),
            "source":if saved.is_some() {"administrator"} else {"default"},
            "effective":wire(effective), "activation":field.activation,
            "effectiveSource":source,
            "editable":!matches!(field.limit,Limit::Fixed),
            "enforced":true,
        });
        if let Some(cap) = ceiling {
            item["hostMax"] = cap.into();
        }
        match field.limit {
            Limit::Range(low, high) => {
                item["min"] = low.into();
                item["max"] = high.into();
            }
            Limit::Choices(options) => item["choices"] = json!(options),
            Limit::Fixed => (),
        }
        items.insert(field.name.to_owned(), item);
    }
    Response::new(
        json!({"revision":settings.revision(),"scope":"server","items":items}).to_string(),
    )
}

impl<S: SetupStore> State<'_, S> {
    pub(super) async fn settings(
        &mut self,
        actor: &PasswordSession,
        listener: std::net::SocketAddr,
        request: &Request<()>,
        body: &[u8],
    ) -> Result<Reply> {
        if request.uri().query().is_some() {
            return Err(InvalidArgument);
        }
        let input = if request.method() == Method::PATCH {
            let key = projects::key(request)?;
            if !key
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-'))
            {
                return Err(InvalidArgument);
            }
            let proof = single(request.headers(), "x-recent-auth")?
                .map(|raw| setup::proof(actor, raw).map_err(|_| Forbidden))
                .transpose()?
                .filter(|proof| self.contexts.issued_proofs(listener, proof, actor));
            Some(Save {
                revision: projects::revision(request)?,
                key,
                proof,
                changes: changes(body)?,
            })
        } else {
            None
        };
        match self.flow.settings(actor, input).await.map_err(public)? {
            Decision::Read(settings) => Ok(reply(
                &settings,
                &settings,
                self.flow.limits,
                self.flow.boot_restart,
            )),
            Decision::Replay { saved, current } => Ok(reply(
                &saved,
                &current,
                self.flow.limits,
                self.flow.boot_restart,
            )),
            Decision::Denied => Err(Forbidden),
            Decision::Invalid => Err(InvalidArgument),
            Decision::Conflict => Err(Conflict),
            Decision::KeyConflict => Err(IdempotencyConflict),
        }
    }
}
