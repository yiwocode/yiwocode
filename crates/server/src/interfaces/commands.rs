//! Shared command normalization after HTTP or socket authentication.

use crate::application::login::commands::{Intent, Queue, Submission};
use crate::domain::{authorization::SessionId, profiles::Overrides};
use serde_json::{Map, Value};
use yiwocode_protocol::{
    command::{Command, Operation, Part, Route},
    error::ErrorCode::{self, *},
};
use zeroize::Zeroizing;

pub(super) fn overrides(fields: &Map<String, Value>) -> Result<Overrides, ErrorCode> {
    if fields
        .keys()
        .any(|key| !matches!(key.as_str(), "model" | "reasoning"))
    {
        return Err(InvalidArgument);
    }
    let text = |key: &str| {
        fields
            .get(key)
            .map(|v| v.as_str().ok_or(InvalidArgument))
            .transpose()
    };
    Overrides::parse(text("model")?, text("reasoning")?).ok_or(InvalidArgument)
}

pub(crate) fn decode(route: Route<'_>, data: &[u8]) -> Result<Submission, ErrorCode> {
    let command = Command::decode(route, (), data).map_err(|e| e.code())?;
    let session = SessionId::decode(command.session_id().as_str()).ok_or(NotFound)?;
    let intent = match command.operation() {
        Operation::Start {
            content,
            overrides: settings,
        } => {
            if let [Part::NativeCommand { name, argument }] = content.as_slice()
                && name.as_str() != "compact"
            {
                use yiwocode_protocol::native::{local::Local, turn::Choice};
                let op = Local::parse(name.as_str(), argument.as_ref().map(|t| t.as_str()))
                    .ok_or(InvalidArgument)?;
                Intent::NativeChoice(Choice::Local(op))
            } else if let Some(fields) = settings.as_ref().filter(|o| {
                o.keys()
                    .any(|k| yiwocode_protocol::native::turn::Choice::field(k))
            }) {
                let choice: yiwocode_protocol::native::turn::Choice =
                    serde_json::from_value(Value::Object(fields.clone()))
                        .map_err(|_| InvalidArgument)?;
                if let yiwocode_protocol::native::turn::Choice::McpRead(item)
                | yiwocode_protocol::native::turn::Choice::McpReconnect(item) = &choice
                    && !matches!(content.as_slice(),[Part::Text{text}] if text.as_str()==item.name)
                {
                    return Err(InvalidArgument);
                }
                if matches!(
                    choice,
                    yiwocode_protocol::native::turn::Choice::RewindFiles(_)
                ) && !matches!(content.as_slice(),[Part::Text{text}] if text.as_str()=="latest")
                {
                    return Err(InvalidArgument);
                }
                if choice.prompt_command().is_some()
                    && !matches!(content.as_slice(),[Part::Text{text}] if yiwocode_protocol::native::turn::skill_text(text.as_str()))
                {
                    return Err(InvalidArgument);
                }
                if matches!(choice, yiwocode_protocol::native::turn::Choice::McpCall(_))
                    && !matches!(content.as_slice(),[Part::Text{text}] if yiwocode_protocol::native::turn::Choice::arguments(text.as_str()).is_some())
                {
                    return Err(InvalidArgument);
                }
                if !choice.valid() || !matches!(content.as_slice(), [Part::Text { .. }]) {
                    return Err(InvalidArgument);
                }
                Intent::NativeChoice(choice)
            } else if settings
                .as_ref()
                .is_some_and(|o| o.contains_key("subagent"))
            {
                if !settings
                    .as_ref()
                    .is_some_and(|o| o.len() == 1 && o["subagent"] == true)
                    || !matches!(content.as_slice(), [Part::Text { .. }])
                {
                    return Err(InvalidArgument);
                }
                Intent::Subagent
            } else if settings
                .as_ref()
                .is_some_and(|o| o.contains_key("modelForTurn") || o.contains_key("resource"))
            {
                Intent::Composed(None)
            } else if content.iter().all(|part| matches!(part, Part::Text { .. })) {
                match settings.as_ref().map(overrides).transpose() {
                    Ok(value) => Intent::TextStart(value),
                    Err(_)
                        if settings.as_ref().is_some_and(|o| {
                            o.len() == 1
                                && o.get("reasoning")
                                    .and_then(Value::as_str)
                                    .is_some_and(crate::domain::native::valid_effort)
                        }) =>
                    {
                        Intent::NativeEffort
                    }
                    Err(code) => return Err(code),
                }
            } else if content
                .iter()
                .any(|item| matches!(item, Part::FileReference { version: None, .. }))
            {
                Intent::Unsupported
            } else {
                Intent::Composed(None)
            }
        }
        Operation::Steer { turn_id, content }
            if content.iter().all(|part| matches!(part, Part::Text { .. })) =>
        {
            Intent::Live {
                action: crate::application::login::follow_up::LiveAction::Steer,
                turn: turn_id.as_str().into(),
            }
        }
        Operation::FollowUp { turn_id, content }
            if content.iter().all(|part| matches!(part, Part::Text { .. })) =>
        {
            Intent::Live {
                action: crate::application::login::follow_up::LiveAction::FollowUp,
                turn: turn_id.as_str().into(),
            }
        }
        Operation::QueueAdd {
            binding_id,
            content,
        } if content.iter().all(|part| matches!(part, Part::Text { .. })) => {
            Intent::Queue(Queue::Add {
                binding: binding_id.as_str().into(),
            })
        }
        Operation::QueueUpdate { entry_id, content }
            if content.iter().all(|part| matches!(part, Part::Text { .. })) =>
        {
            Intent::Queue(Queue::Update {
                entry: entry_id.as_str().into(),
            })
        }
        Operation::QueueCancel { entry_id } => Intent::Queue(Queue::Cancel {
            entry: entry_id.as_str().into(),
        }),
        Operation::ApprovalRespond {
            approval_id,
            decision,
        } => {
            if !matches!(decision.as_str(), "allow" | "deny") {
                return Err(InvalidArgument);
            }
            Intent::Respond {
                id: approval_id.as_str().into(),
                approval: true,
            }
        }
        Operation::InputRespond { input_id, .. } => Intent::Respond {
            id: input_id.as_str().into(),
            approval: false,
        },
        Operation::HandoffConfirm { preview_id } => Intent::Confirm {
            preview: preview_id.as_str().into(),
        },
        Operation::Interrupt { turn_id } => Intent::Interrupt {
            turn: turn_id.as_str().into(),
        },
        Operation::DispatchResolve {
            attempt_id,
            decision,
            acknowledge_risk: true,
        } if decision.as_str() == "closeWithoutRetry" => Intent::CloseWithoutRetry {
            attempt: attempt_id.as_str().into(),
        },
        _ => Intent::Unsupported,
    };
    let mut value = serde_json::to_value(&command).map_err(|_| InvalidArgument)?;
    let fields = value.as_object_mut().ok_or(InvalidArgument)?;
    fields.remove("kind");
    fields.remove("id");
    value.sort_all_objects();
    Ok(Submission {
        session,
        request: command.request_id().as_str().into(),
        expected_revision: i64::try_from(command.expected_revision())
            .map_err(|_| InvalidArgument)?,
        intent,
        canonical: Zeroizing::new(serde_json::to_vec(&value).map_err(|_| InvalidArgument)?),
        device_bound: false,
        checked_binding: None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn unnegotiated_action_never_becomes_a_prompt() {
        let session = "00000000000000000000000000000003";
        let body = serde_json::json!({
            "sessionId":session, "version":1, "kind":"command", "type":"native.action",
            "id":"req", "expectedRevision":1, "payload":{
                "bindingId":"binding", "generation":"generation", "operationId":"entry", "invocationId":"req",
                "input":{"kind":"command","arguments":"  raw input"}
            }
        });
        for route in [
            Route::WebSocket {
                negotiated_version: 1,
            },
            Route::Http {
                version: 1,
                session_id: session,
                idempotency_key: Some("req"),
            },
        ] {
            let submission = decode(route, &serde_json::to_vec(&body).unwrap()).unwrap();
            assert!(matches!(submission.intent, Intent::Unsupported));
        }
    }

    #[test]
    fn subagent_requires_a_single_explicit_turn_and_no_other_override() {
        let decode_start = |overrides: Value| {
            let body = serde_json::json!({"sessionId":"00000000000000000000000000000003","version":1,"kind":"command","type":"turn.start","id":"one","payload":{"content":[{"type":"text","text":"/subagent Check 19 + 28"}],"overrides":overrides},"expectedRevision":1});
            decode(
                Route::WebSocket {
                    negotiated_version: 1,
                },
                &serde_json::to_vec(&body).unwrap(),
            )
        };
        assert!(decode_start(serde_json::json!({"subagent":true})).is_ok());
        for invalid in [
            serde_json::json!({"subagent":false}),
            serde_json::json!({"subagent":"true"}),
            serde_json::json!({"subagent":true,"model":"another"}),
        ] {
            assert!(decode_start(invalid).is_err());
        }
    }

    #[test]
    fn claude_local_commands_are_not_overrides() {
        let session = "00000000000000000000000000000003";
        for route in [
            Route::WebSocket {
                negotiated_version: 1,
            },
            Route::Http {
                version: 1,
                session_id: session,
                idempotency_key: Some("req"),
            },
        ] {
            let mut body = serde_json::json!({"sessionId":session,"version":1,"kind":"command","type":"turn.start","id":"req","expectedRevision":1,"payload":{"content":[{"type":"native_command","name":"goal"}]}});
            assert!(matches!(
                decode(route, body.to_string().as_bytes()).unwrap().intent,
                Intent::NativeChoice(yiwocode_protocol::native::turn::Choice::Local(
                    yiwocode_protocol::native::local::Local::Goal
                ))
            ));
            body["payload"] = serde_json::json!({"content":[{"type":"text","text":"test"}],"overrides":{"local":"goal"}});
            assert!(matches!(
                decode(route, body.to_string().as_bytes()),
                Err(InvalidArgument)
            ));
        }
    }

    #[test]
    fn canonical_command_keeps_only_sorted_intent_fields() {
        let body=br#"{"sessionId":"00000000000000000000000000000003","version":1,"kind":"command","type":"turn.start","id":"one","payload":{"content":[{"type":"text","text":"b"},{"text":"a","type":"text"}]},"expectedRevision":1}"#;
        let input = decode(
            Route::WebSocket {
                negotiated_version: 1,
            },
            body,
        )
        .unwrap();
        let expected=br#"{"expectedRevision":1,"payload":{"content":[{"text":"b","type":"text"},{"text":"a","type":"text"}]},"sessionId":"00000000000000000000000000000003","type":"turn.start","version":1}"#;
        assert!(input.canonical.as_slice() == expected);
    }
}
