//! Produce only authorized recovery fields. A redacted event still advances
//! the contiguous cursor. A missing profile never receives a usable selector.

use super::Result;
use crate::application::login::replay::{
    Activity, Data, EPOCH, Event, Execution, Item, Origin, Page, Recovery,
};
use serde_json::{Value, json};
use time::{OffsetDateTime, format_description::well_known::Rfc3339};
use yiwocode_protocol::error::ErrorCode::{InvalidArgument, StorageUnavailable};

pub(super) fn decode(query: Option<&str>) -> Result<Page> {
    let (mut epoch, mut after, mut limit) = (None, None, None);
    for pair in query.ok_or(InvalidArgument)?.split('&') {
        let (key, value) = pair.split_once('=').ok_or(InvalidArgument)?;
        let number = || {
            value
                .bytes()
                .all(|b| b.is_ascii_digit())
                .then(|| value.parse::<i64>().ok())
                .flatten()
                .ok_or(InvalidArgument)
        };
        match key {
            "epoch" if epoch.is_none() && (1..=128).contains(&value.len()) => {
                epoch = Some(value.into())
            }
            "afterSeq" if after.is_none() => after = Some(number()?),
            "limit" if limit.is_none() => {
                limit = Some(u8::try_from(number()?).map_err(|_| InvalidArgument)?)
            }
            _ => return Err(InvalidArgument),
        }
    }
    let limit = limit.unwrap_or(100);
    let after = after.ok_or(InvalidArgument)?;
    if after > 9007199254740991 || !(1..=100).contains(&limit) {
        return Err(InvalidArgument);
    }
    Ok(Page {
        epoch: epoch.ok_or(InvalidArgument)?,
        after,
        limit,
    })
}

fn binding(exec: &Execution) -> Value {
    json!({"bindingId":exec.binding,"profileId":exec.profile,"profileRevision":exec.revision})
}

fn attribution(origin: &Origin) -> Value {
    let mut result = json!({"actor":{"actorId":origin.actor,"clientKind":origin.client}});
    if let Some(exec) = &origin.execution {
        let mut info = binding(exec);
        info["provider"] = json!(exec.provider);
        if let Some(model) = &origin.turn_model {
            info["turnModel"] = json!(model);
        }
        result["execution"] = info;
    }
    result
}

fn item(i: &Item) -> Value {
    let mut result =
        json!({"turnId":i.turn,"itemId":i.id,"role":i.role,"kind":"message","text":i.text});
    if let Some(origin) = &i.origin {
        result["attribution"] = attribution(origin);
    }
    result
}

pub(super) fn event(id: &str, e: &Event) -> Result<Value> {
    let timestamp = OffsetDateTime::from_unix_timestamp(e.timestamp)
        .map_err(|_| StorageUnavailable)?
        .format(&Rfc3339)
        .map_err(|_| StorageUnavailable)?;
    let mut result = json!({"version":1,"kind":"event","sessionId":id,"seq":e.seq,
        "timestamp":timestamp,"type":"event.redacted","payload":{}});
    if let Some(body) = &e.body {
        result["type"] = json!(body.kind);
        if body.kind.starts_with("queue.") {
            result["payload"]["entryId"] = json!(body.turn);
        }
        if !body.kind.starts_with("queue.") || body.kind == "queue.dispatched" {
            result["turnId"] = json!(body.turn);
        }
        result["requestId"] = json!(body.request);
        result["attribution"] = attribution(&body.origin);
        if let Some(usage) = &body.usage {
            let binding = &body
                .origin
                .execution
                .as_ref()
                .ok_or(StorageUnavailable)?
                .binding;
            let items = usage.metrics().ok_or(StorageUnavailable)?;
            result["payload"]["usage"] =
                json!({"bindingId":binding,"items":super::display::items(&items)});
        }
        if let Some(activity) = &body.activity {
            match activity {
                Activity::ContextOverflow => result["payload"]["contextOverflow"] = json!(true),
                Activity::RateLimited => result["payload"]["rateLimited"] = json!(true),
                Activity::PermissionDenied => result["payload"]["permissionDenied"] = json!(true),
                Activity::UnsupportedQuestion => {
                    result["payload"]["unsupportedQuestion"] = json!(true)
                }
                Activity::Interaction(id, allow) => {
                    let approval = body.kind.starts_with("approval.");
                    result["payload"][if approval { "approvalId" } else { "inputId" }] = json!(id);
                    if body.kind.ends_with(".requested") {
                        if approval {
                            result["payload"]["options"] = if *allow {
                                json!(["allow", "deny"])
                            } else {
                                json!(["deny"])
                            };
                        } else {
                            let native = body
                                .origin
                                .execution
                                .as_ref()
                                .is_some_and(|e| e.provider == "codex");
                            result["payload"]["prompt"] = json!(if native {
                                "Agent question"
                            } else {
                                "Mock input"
                            });
                        }
                    }
                }
                Activity::NotDispatched { start_request } => {
                    result["payload"]["notDispatched"] = json!(true);
                    if body.kind == "turn.interrupted" {
                        result["payload"]["startRequestId"] = json!(start_request);
                    }
                }
                Activity::ToolName(name) => result["payload"]["name"] = json!(name),
                Activity::ModelRetry => result["payload"]["notice"] = json!("modelRetry"),
                Activity::Exit(code) => result["payload"]["exitCode"] = json!(code),
                Activity::Child { id, state } => {
                    result["payload"]["agentId"] = json!(id);
                    if let Some(state) = state {
                        result["payload"]["state"] = json!(state);
                    }
                }
            }
        }
        if let Some(id) = &body.item {
            result["itemId"] = json!(id);
            if let Some(text) = &body.text {
                result["payload"]["text"] = json!(text);
            }
            if let Some(role) = &body.role {
                result["payload"]["role"] = json!(role);
            }
        } else {
            result["payload"]["revision"] = json!(body.revision);
            if let Some((id, operation)) = &body.dispatch {
                let execution = body.origin.execution.as_ref().ok_or(StorageUnavailable)?;
                result["payload"]["attemptId"] = json!(id);
                result["payload"]["operation"] = json!(operation);
                result["payload"]["bindingId"] = json!(execution.binding);
            }
        }
    }
    Ok(result)
}

pub(super) fn view(recovery: Recovery) -> Result<Value> {
    let id = recovery.session.encode();
    let mut result =
        json!({"serverId":recovery.server,"sessionId":id,"epoch":EPOCH,"throughSeq":recovery.high});
    if recovery.display.is_some() {
        result["display"] = super::display::frame(&recovery)?;
        // Keep the negotiated display frame unchanged for strict v1 readers.
        // Only annotate the very same authorized private HTTP snapshot.
        if matches!(&recovery.data, Data::Snapshot { .. })
            && let Some(t) = recovery.display.as_ref().and_then(|d| d.thinking.as_ref())
            && !t.blocks.is_empty()
            && t.blocks.iter().all(|b| b.after <= recovery.high)
        {
            result["thinkingBlocks"] = json!({
                "turnId":t.turn,
                "revision":t.revision,
                "parts":t.blocks.iter().map(|b| json!({"afterSeq":b.after,"offset":b.offset})).collect::<Vec<_>>()
            });
        }
    }
    match recovery.data {
        Data::Events { after, items } => {
            result["highSeq"] = json!(recovery.high);
            result["throughSeq"] = json!(items.last().map_or(after, |e| e.seq));
            result["items"] =
                Value::Array(items.iter().map(|e| event(&id, e)).collect::<Result<_>>()?);
        }
        Data::Snapshot {
            follow_ups,
            prompts,
            coding,
            queue,
            archived,
            shared,
            handoff,
            revision,
            binding: execution,
            active,
            open,
            recent,
        } => {
            if shared {
                result["shared"] = json!(true);
            } else if recovery.owner_access_loss > 0 {
                // Only the owner needs to invalidate local drafts across a
                // revoke and regrant that happened entirely while offline.
                result["draftReset"] = json!(recovery.owner_access_loss);
            }
            result["revision"] = json!(revision);
            result["state"] = json!(if archived { "archived" } else { "active" });
            result["binding"] = binding(&execution);
            if let Some(scope) = &coding {
                let b = &mut result["binding"];
                b["provider"] = json!(execution.provider);
                b["host"] = json!(scope.host);
                b["root"] = json!(scope.root);
                b["model"] = json!(scope.model);
                b["effort"] = json!(scope.effort);
            }
            result["dispatches"] = Value::Array(
                active
                    .as_ref()
                    .and_then(|t| t.attempt.as_ref())
                    .into_iter()
                    .chain(&follow_ups)
                    .map(super::commands::attempt)
                    .collect(),
            );
            result["activeTurn"] = active.map(|t| {
                let mut item = json!({"turnId":t.turn,"state":t.state,"attribution":attribution(&t.origin)});
                if coding.is_some() && !archived && t.queue_allowed {
                    item["platformQueue"] = json!(true);
                }
                if t.steer && t.origin.execution.as_ref().is_some_and(|e|e.provider=="codex"){item["liveActions"]=json!(["turn.steer"]);}else if t.follow_up {
                    item["liveActions"] = if t.steer { json!(["turn.steer","turn.follow_up"]) } else { json!(["turn.follow_up"]) };
                }
                item
            }).unwrap_or(Value::Null);
            result["openItems"] = Value::Array(open.iter().map(item).collect());
            result["recentItems"] = Value::Array(recent.iter().map(item).collect());
            result["queue"] = Value::Array(
                queue
                    .iter()
                    .map(|q| {
                        let mut value = json!({"entryId":q.entry,"bindingId":q.binding,
                "revision":q.revision,"state":q.state,"attribution":attribution(&q.origin)});
                        if let Some(text) = &q.text {
                            value["text"] = json!(text.as_str());
                        }
                        value
                    })
                    .collect(),
            );
            for field in ["approvals", "inputs"] {
                result[field] = json!([]);
            }
            for prompt in prompts {
                let (field, value) = if prompt.approval {
                    ("approvals", {
                        let mut value = json!({"approvalId":prompt.id,"turnId":prompt.turn,"canRespond":true,"options":["allow","deny"]});
                        if let Some(detail) = prompt.detail {
                            value["detail"] = json!(detail);
                        }
                        if !prompt.allow {
                            value["options"] = json!(["deny"]);
                        }
                        value
                    })
                } else {
                    let mut value = json!({"inputId":prompt.id,"turnId":prompt.turn,
                        "prompt":prompt.detail.as_deref().unwrap_or("Mock input")});
                    if let Some(count) = prompt.question_count {
                        value["questionCount"] = json!(count);
                    }
                    if let Some(format) = prompt.reply_format {
                        value["replyFormat"] = json!(format);
                    }
                    ("inputs", value)
                };
                result[field]
                    .as_array_mut()
                    .ok_or(StorageUnavailable)?
                    .push(value);
            }
            use crate::application::login::replay::HoldState;
            result["handoff"] = if let Some(h) = handoff {
                match h.state {
                    HoldState::Previewed(expiry) => {
                        json!({"targetProfileId":h.target,"mode":h.mode,"state":"previewed","expiresAt":super::response::timestamp(expiry)?})
                    }
                    HoldState::Unknown(id) => {
                        json!({"targetProfileId":h.target,"mode":h.mode,"state":"unknown","attemptId":id})
                    }
                }
            } else {
                Value::Null
            };
        }
    }
    Ok(result)
}
