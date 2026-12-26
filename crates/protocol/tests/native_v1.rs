use yiwocode_protocol::native::slash::{Entry, Route, Source, resolve};

#[test]
fn explicit_selection_is_scoped_and_never_falls_back_to_chat() {
    let entries = [
        Entry {
            id: "c",
            generation: "g",
            name: "compact",
            source: Source::Native,
        },
        Entry {
            id: "s",
            generation: "g",
            name: "compact",
            source: Source::Skill,
        },
    ];
    let route = |text, choice| resolve(text, &entries, choice);
    assert!(matches!(route("/other", None), Route::Unknown));
    assert!(matches!(route("/Compact", None), Route::Unknown));
    assert!(matches!(route("/compact", None), Route::Ambiguous));
    assert!(matches!(
        route("/compact", Some(("old", "c"))),
        Route::Stale
    ));
    assert!(matches!(route("  /compact  \"三 四\"\n+", Some(("g","s"))),
        Route::Action { entry, arguments:"  \"三 四\"\n+" } if entry.source == Source::Skill));
    assert!(matches!(route(" //compact", None), Route::Literal(text) if text == " /compact"));
    assert!(matches!(route("/tmp/hello",None), Route::Literal(text) if text == "/tmp/hello"));
    for text in [
        "see /compact",
        "\x60\x60\x60\n/compact\n\x60\x60\x60",
        "> /compact",
    ] {
        assert!(matches!(route(text, None), Route::Text(_)));
    }
}

use serde_json::{Value, json};
use yiwocode_protocol::capabilities::{FEATURES, Offer, Origin, Sources};
use yiwocode_protocol::command::{Command, Route as Transport};
use yiwocode_protocol::native::{Definition, Invocation, Parameters, family};

#[test]
fn vocabulary_has_a_closed_classification() {
    let reference: std::collections::BTreeMap<String, Vec<String>> =
        serde_json::from_str(include_str!("fixtures/native-families-v1.json")).unwrap();
    let mut seen = std::collections::BTreeSet::new();
    for (class, names) in reference {
        for name in names {
            assert!(seen.insert(name.clone()));
            assert_eq!(format!("{:?}", family(&name).unwrap()), class);
        }
    }
    assert!(seen.iter().map(String::as_str).eq(FEATURES.iter().copied()));
    assert!(family("session.future").is_none());
}

use yiwocode_protocol::{error::ErrorCode, native::Signal};
fn cases() -> Value {
    serde_json::from_str(include_str!("fixtures/native-actions-v1.json")).unwrap()
}
fn inputs() -> Sources {
    let all = || Offer::support(FEATURES, &[]);
    Sources {
        server: all(),
        adapter: all(),
        client: all(),
        model: all(),
        policy: all(),
    }
}
fn decode(value: &Value) -> Command<()> {
    let bytes = serde_json::to_vec(value).unwrap();
    let command = Command::decode(
        Transport::Http {
            version: 1,
            session_id: "ses_1",
            idempotency_key: value["id"].as_str(),
        },
        (),
        &bytes,
    )
    .unwrap();
    let ws = Command::decode(
        Transport::WebSocket {
            negotiated_version: 1,
        },
        (),
        &serde_json::to_vec(&command).unwrap(),
    )
    .unwrap();
    command.check_retry(&ws).unwrap();
    assert_eq!(serde_json::to_value(&ws).unwrap(), *value);
    ws
}
use yiwocode_protocol::native::Proof;
fn definition(feature: &str) -> Definition<'_> {
    let parameters = match feature {
        "session.name.set" | "nativeCommands.invoke" | "agent.delegate" | "skills.invoke" => {
            Parameters::Text {
                required: feature != "skills.invoke",
                max_bytes: 128,
            }
        }
        "model.set" => Parameters::Options(&["target"]),
        "tools.test" => Parameters::Tool("p"),
        "session.fork" => Parameters::Resource {
            resource: "target",
            proposal: "p",
        },
        _ => Parameters::None,
    };
    Definition {
        session: "ses_1",
        binding: "b",
        generation: "g",
        operation: "op",
        feature,
        proof: match feature {
            "model.set" => Proof::Applied,
            "tools.test" => Proof::Exit,
            "model.list" | "skills.invoke" | "nativeCommands.invoke" => Proof::Data,
            _ => Proof::Effect,
        },
        parameters,
    }
}

#[test]
fn requests_and_effects_roundtrip_without_implicit_grants() {
    let sources = inputs();
    let absent = Offer::support(&[], &[]);
    for (provider, case) in cases().as_object().unwrap() {
        let cmd = decode(&case["command"]);
        let feature = case["feature"].as_str().unwrap();
        let yes = Offer::support(&[feature], &[]);
        let origin = if provider == "acp" {
            Origin::Acp(&yes)
        } else {
            Origin::Native(&yes)
        };
        let def = definition(feature);
        assert!(sources.check_command(&cmd).is_err());
        assert!(matches!(
            Invocation::begin(&cmd, &def, &sources, Origin::Acp(&absent)),
            Err(ErrorCode::UnsupportedCapability)
        ));
        let mut stale = definition(feature);
        stale.generation = "new";
        assert!(matches!(
            Invocation::begin(&cmd, &stale, &sources, origin),
            Err(ErrorCode::BindingChanged)
        ));
        let mut live = Invocation::begin(&cmd, &def, &sources, origin).unwrap();
        for event in [&case["started"], &case["ended"]] {
            let bytes = serde_json::to_vec(event).unwrap();
            let signal = live.apply(&bytes).unwrap();
            assert_eq!(
                serde_json::to_value(&signal).unwrap(),
                event["payload"]["signal"]
            );
            assert!(live.apply(&bytes).is_err());
        }
    }
}

fn event(seq: u64, signal: Value) -> Vec<u8> {
    let mut value = cases()["codex"]["started"].take();
    value["seq"] = json!(seq);
    value["payload"]["signal"] = signal;
    serde_json::to_vec(&value).unwrap()
}
fn control(id: &str, input: Value) -> Command<()> {
    let mut value = cases()["codex"]["command"].take();
    value["id"] = json!(id);
    value["expectedRevision"] = json!(4);
    value["payload"]["input"] = input;
    decode(&value)
}

#[test]
fn controls_require_current_origin_options_and_unconsumed_interaction() {
    let sources = inputs();
    let def = definition("session.compact.start");
    let feature = Offer::support(&[def.feature], &[]);
    let all = Offer::support(FEATURES, &[]);
    let origin = Origin::Native(&all);
    let cmd = decode(&cases()["codex"]["command"]);
    let mut live = Invocation::begin(&cmd, &def, &sources, origin).unwrap();
    let decision = |id, option| {
        control(
            id,
            json!({"kind":"decide","interactionId":"a","optionId":option}),
        )
    };
    let approve = decision("request", "allow");
    assert!(live.reserve(&approve, &def, &sources, origin).is_err());
    for (seq, sig) in [
        (1, json!({"kind":"started"})),
        (4, json!({"kind":"agentStarted","childId":"agent"})),
        (5, json!({"kind":"toolStarted","childId":"tool"})),
        (
            6,
            json!({"kind":"approval","feature":"item.fileChange.requestApproval","interactionId":"a","options":["allow","deny"]}),
        ),
    ] {
        live.apply(&event(seq, sig)).unwrap();
    }
    assert_eq!(
        live.reserve(&approve, &def, &sources, Origin::Native(&feature)),
        Err(ErrorCode::UnsupportedCapability)
    );
    assert!(
        live.reserve(&decision("other", "always"), &def, &sources, origin)
            .is_err()
    );
    assert!(
        live.reserve(&approve, &def, &sources, Origin::Acp(&all))
            .is_err()
    );
    live.reserve(&approve, &def, &sources, origin).unwrap();
    assert!(
        live.reserve(&decision("again", "allow"), &def, &sources, origin)
            .is_err()
    );
    assert!(
        live.apply(&event(
            7,
            json!({"kind":"resolved","interactionId":"a","responseId":"different"})
        ))
        .is_err()
    );
    live.apply(&event(
        7,
        json!({"kind":"resolved","interactionId":"a","responseId":"request"}),
    ))
    .unwrap();
    assert!(live.reserve(&approve, &def, &sources, origin).is_err());
    live.apply(&event(
        8,
        json!({"kind":"question","feature":"input.answer","interactionId":"q","prompt":"Choose"}),
    ))
    .unwrap();
    live.reserve(
        &control(
            "answer",
            json!({"kind":"answer","interactionId":"q","text":"Yes"}),
        ),
        &def,
        &sources,
        origin,
    )
    .unwrap();
    live.apply(&event(
        9,
        json!({"kind":"resolved","interactionId":"q","responseId":"answer"}),
    ))
    .unwrap();
    let effect = json!({"kind":"effect","receiptId":"result"});
    assert!(
        live.apply(&event(10, json!({"kind":"ended","outcome":effect})))
            .is_err()
    );
    live.apply(&event(
        10,
        json!({"kind":"childEnded","childId":"tool","outcome":{"kind":"unknown","attemptId":"a1"}}),
    ))
    .unwrap();
    live.apply(&event(
        11,
        json!({"kind":"childEnded","childId":"agent","outcome":effect}),
    ))
    .unwrap();
    assert!(
        live.apply(&event(12, json!({"kind":"ended","outcome":effect})))
            .is_err()
    );
    live.apply(&event(
        12,
        json!({"kind":"ended","outcome":{"kind":"unknown","attemptId":"a1"}}),
    ))
    .unwrap();
    assert!(live.apply(&event(13, json!({"kind":"started"}))).is_err());
}

#[test]
fn reject_malformed_inputs_and_ambiguous_events_and_preserve_failure() {
    let sources = inputs();
    let all = Offer::support(FEATURES, &[]);
    let origin = Origin::Native(&all);
    let def = definition("model.set");
    let sample = &cases()["rpi"];
    let mut body = sample["command"].clone();
    for input in [
        json!({"kind":"activate","argv":["x"]}),
        json!({"kind":"configure","optionId":false}),
        json!({"kind":0}),
        json!(["activate"]),
        json!({"kind":"shell"}),
    ] {
        body["payload"]["input"] = input;
        assert!(
            Command::decode(
                Transport::WebSocket {
                    negotiated_version: 1
                },
                (),
                &serde_json::to_vec(&body).unwrap()
            )
            .is_err()
        );
    }
    body["payload"]["input"] = json!({"kind":"configure","optionId":"unavailable"});
    assert!(Invocation::begin(&decode(&body), &def, &sources, origin).is_err());
    let cmd = decode(&sample["command"]);
    for name in [
        "option.apiKey",
        "event.error",
        "thinking.text",
        "approval",
        "tools.write",
    ] {
        assert!(Invocation::begin(&cmd, &definition(name), &sources, origin).is_err());
    }
    let mut live = Invocation::begin(&cmd, &def, &sources, origin).unwrap();
    let mut start = sample["started"].clone();
    start["attribution"] = json!({"execution":{"bindingId":"b2","provider":"p","profileId":"profile","profileRevision":1}});
    assert!(live.apply(&serde_json::to_vec(&start).unwrap()).is_err());
    live.apply(&serde_json::to_vec(&sample["started"]).unwrap())
        .unwrap();
    for outcome in [
        json!({"kind":"applied","optionId":"wrong"}),
        json!({"kind":"effect","receiptId":"wrong"}),
        json!({"kind":"failed","code":"OUTCOME_UNKNOWN"}),
    ] {
        assert!(
            live.apply(&event(2, json!({"kind":"ended","outcome":outcome})))
                .is_err()
        );
    }
    let cancel = control("stop", json!({"kind":"cancel"}));
    live.reserve(&cancel, &def, &sources, origin).unwrap();
    assert!(live.reserve(&cancel, &def, &sources, origin).is_err());
    assert!(matches!(
        live.apply(&event(
            2,
            json!({"kind":"ended","outcome":{"kind":"cancelled"}})
        )),
        Ok(Signal::Ended { .. })
    ));
}

#[test]
fn completion_only_in_the_first_token() {
    use yiwocode_protocol::native::slash::query;
    let text = "\u{feff} /计划 参数";
    assert_eq!(query(text, "\u{feff} /计".len()), Some("计"));
    assert_eq!(query(text, "\u{feff} /计".len() - 1), None);
    assert_eq!(query(text, text.len()), None);
    assert_eq!(query("/tmp/a", 1), None);
    assert_eq!(query("//cmd", 1), None);
    assert_eq!(query(" /", 2), Some(""));
    assert_eq!(query("body /", 6), None);
}

#[test]
fn lost_answer_cannot_be_replayed_as_success_or_sent_twice() {
    let sources = inputs();
    let def = definition("session.compact.start");
    let all = Offer::support(FEATURES, &[]);
    let origin = Origin::Native(&all);
    let cmd = decode(&cases()["codex"]["command"]);
    let mut live = Invocation::begin(&cmd, &def, &sources, origin).unwrap();
    live.apply(&event(1, json!({"kind":"started"}))).unwrap();
    live.apply(&event(
        2,
        json!({"kind":"question","feature":"input.answer","interactionId":"q","prompt":"Choice"}),
    ))
    .unwrap();
    let answer = control(
        "r",
        json!({"kind":"answer","interactionId":"q","text":"value"}),
    );
    live.reserve(&answer, &def, &sources, origin).unwrap();
    assert!(live.reserve(&answer, &def, &sources, origin).is_err());
    assert!(
        live.apply(&event(
            3,
            json!({"kind":"ended","outcome":{"kind":"effect","receiptId":"x"}})
        ))
        .is_err()
    );
    live.apply(&event(
        3,
        json!({"kind":"ended","outcome":{"kind":"failed","code":"PROVIDER_FAILURE"}}),
    ))
    .unwrap();
}

#[test]
fn routing_uses_the_selected_shape_and_never_interpolates_arguments() {
    use yiwocode_protocol::native::{
        Input,
        slash::{Preparation, prepare},
    };
    let suffix = "  \"file path\"\n三";
    let entries = [Entry {
        id: "op",
        generation: "g",
        name: "task",
        source: Source::Native,
    }];
    let run = |raw: &str, feature: &str| {
        prepare(resolve(raw, &entries, None), Some(&definition(feature))).map(|p| match p {
            Preparation::Ready(v) => Some(v),
            _ => None,
        })
    };
    assert!(matches!(run("/task", "model.set"), Ok(None)));
    assert!(matches!(run("/task", "nativeCommands.invoke"), Ok(None)));
    assert!(
        matches!(run(&format!("/task{suffix}"),"nativeCommands.invoke"),Ok(Some(Input::Command{arguments})) if arguments==suffix)
    );
    assert!(run("/task unexpected", "session.compact.start").is_err());
    assert!(run("/task", "skills.invoke").is_err());
    let entries = [Entry {
        id: "op",
        generation: "g",
        name: "task",
        source: Source::Skill,
    }];
    assert!(matches!(
        prepare(
            resolve("/task", &entries, None),
            Some(&definition("skills.invoke"))
        ),
        Ok(Preparation::Ready(Input::Skill { .. }))
    ));
    let entries = [Entry {
        id: "local",
        generation: "g",
        name: "help",
        source: Source::Platform,
    }];
    assert!(matches!(
        prepare(resolve("/help", &entries, None), None),
        Ok(Preparation::Platform("local"))
    ));
}

fn compact() -> Invocation {
    let all = Offer::support(FEATURES, &[]);
    Invocation::begin(
        &decode(&cases()["codex"]["command"]),
        &definition("session.compact.start"),
        &inputs(),
        Origin::Native(&all),
    )
    .unwrap()
}

#[test]
fn thinking_belongs_only_to_the_ephemeral_display() {
    let mut run = compact();
    run.apply(&event(1, json!({"kind":"started"}))).unwrap();
    for sig in [
        json!({"kind":"thinkingText","text":"private-marker"}),
        json!({"kind":"thinkingStatus","active":true}),
    ] {
        assert!(run.apply(&event(2, sig)).is_err());
    }
    run.apply(&event(2, json!({"kind":"output","text":"Public answer"})))
        .unwrap();
}

#[test]
fn cancellation_cannot_answer_a_question() {
    let mut run = compact();
    run.apply(&event(1, json!({"kind":"started"}))).unwrap();
    run.apply(&event(
        2,
        json!({"kind":"question","feature":"input.answer","interactionId":"q","prompt":"Choice"}),
    ))
    .unwrap();
    let all = Offer::support(FEATURES, &[]);
    run.reserve(
        &control("stop", json!({"kind":"cancel"})),
        &definition("session.compact.start"),
        &inputs(),
        Origin::Native(&all),
    )
    .unwrap();
    assert!(
        run.apply(&event(
            3,
            json!({"kind":"resolved","interactionId":"q","responseId":"stop"})
        ))
        .is_err()
    );
    assert!(
        run.apply(&event(
            4,
            json!({"kind":"ended","outcome":{"kind":"effect","receiptId":"r"}})
        ))
        .is_err()
    );
}

#[test]
fn a_visible_execution_must_be_immutable_across_redactions() {
    let mut run = compact();
    let mut start = cases()["codex"]["started"].take();
    let mut end = cases()["codex"]["ended"].take();
    let attribution = json!({"execution":{"bindingId":"b","provider":"codex","profileId":"p","profileRevision":1}});
    start["attribution"] = attribution.clone();
    run.apply(&serde_json::to_vec(&start).unwrap()).unwrap();
    run.apply(&event(2, json!({"kind":"output","text":"partial"})))
        .unwrap();
    end["seq"] = json!(3);
    for (key, value) in [
        ("provider", json!("pi")),
        ("profileId", json!("q")),
        ("profileRevision", json!(2)),
    ] {
        end["attribution"] = attribution.clone();
        end["attribution"]["execution"][key] = value;
        assert!(run.apply(&serde_json::to_vec(&end).unwrap()).is_err());
    }
    end["attribution"] = attribution;
    run.apply(&serde_json::to_vec(&end).unwrap()).unwrap();
}

#[test]
fn data_or_exit_never_proves_an_unrelated_effect() {
    let mut run = compact();
    run.apply(&event(1, json!({"kind":"started"}))).unwrap();
    for result in [
        json!({"kind":"data","resultId":"irrelevant"}),
        json!({"kind":"exit","code":0,"receiptId":"unused"}),
    ] {
        assert!(
            run.apply(&event(2, json!({"kind":"ended","outcome":result})))
                .is_err()
        );
    }
}
#[test]
fn a_shared_request_id_cannot_cross_generation_or_session() {
    let mut run = compact();
    let mut sample = cases()["codex"]["started"].take();
    sample["payload"]["generation"] = json!("other-member");
    assert!(run.apply(&serde_json::to_vec(&sample).unwrap()).is_err());
    sample["payload"]["generation"] = json!("g");
    sample["sessionId"] = json!("other-session");
    assert!(run.apply(&serde_json::to_vec(&sample).unwrap()).is_err());
    run.apply(&event(1, json!({"kind":"started"}))).unwrap();
}

#[test]
fn exact_interaction_evidence_is_required_even_after_generic_approval() {
    let sources = inputs();
    let all = Offer::support(FEATURES, &[]);
    let def = definition("session.compact.start");
    let generic = Offer::support(&[def.feature, "approval", "input"], &[]);
    for acp in [false, true] {
        let original = if acp {
            Origin::Acp(&all)
        } else {
            Origin::Native(&all)
        };
        let restricted = if acp {
            Origin::Acp(&generic)
        } else {
            Origin::Native(&generic)
        };
        let mut run = Invocation::begin(
            &decode(&cases()["codex"]["command"]),
            &def,
            &sources,
            original,
        )
        .unwrap();
        run.apply(&event(1, json!({"kind":"started"}))).unwrap();
        run.apply(&event(2,json!({"kind":"approval","feature":"item.fileChange.requestApproval","interactionId":"a","options":["allow"]}))).unwrap();
        let answer = control(
            "answer",
            json!({"kind":"decide","interactionId":"a","optionId":"allow"}),
        );
        assert_eq!(
            run.reserve(&answer, &def, &sources, restricted),
            Err(ErrorCode::UnsupportedCapability)
        );
        run.reserve(&answer, &def, &sources, original).unwrap();
    }
}

#[test]
fn reject_an_answer_after_losing_the_specific_prompt_capability() {
    let mut run = compact();
    let all = Offer::support(FEATURES, &[]);
    let broad = Offer::support(&["session.compact.start", "input"], &[]);
    let sources = inputs();
    let def = definition("session.compact.start");
    run.apply(&event(1, json!({"kind":"started"}))).unwrap();
    let question = |feature: &str| {
        event(
            2,
            json!({"kind":"question","feature":feature,"interactionId":"q","prompt":"Which?"}),
        )
    };
    assert!(run.apply(&question("input.multiSelect")).is_err());
    run.apply(&question("extension.ui.input")).unwrap();
    let answer = control(
        "answer",
        json!({"kind":"answer","interactionId":"q","text":"ready"}),
    );
    assert_eq!(
        run.reserve(&answer, &def, &sources, Origin::Native(&broad)),
        Err(ErrorCode::UnsupportedCapability)
    );
    run.reserve(&answer, &def, &sources, Origin::Native(&all))
        .unwrap();
}

#[test]
fn terminal_proof_is_bound_to_the_exact_handler() {
    let all = Offer::support(FEATURES, &[]);
    let sources = inputs();
    let origin = Origin::Native(&all);
    for provider in ["codex", "pi", "agy", "grok"] {
        let fixture = &cases()[provider];
        let feature = fixture["feature"].as_str().unwrap();
        let cmd = decode(&fixture["command"]);
        let mut def = definition(feature);
        let mut run = Invocation::begin(&cmd, &def, &sources, origin).unwrap();
        run.apply(&event(1, json!({"kind":"started"}))).unwrap();
        for (proof, result) in [
            (Proof::Data, json!({"kind":"data","resultId":"ref"})),
            (Proof::Effect, json!({"kind":"effect","receiptId":"ref"})),
            (
                Proof::Exit,
                json!({"kind":"exit","code":0,"receiptId":"ref"}),
            ),
        ] {
            if proof != definition(feature).proof {
                assert!(
                    run.apply(&event(2, json!({"kind":"ended","outcome":result})))
                        .is_err()
                );
                def.proof = proof;
                assert_eq!(
                    Invocation::begin(&cmd, &def, &sources, origin).is_ok(),
                    provider == "agy"
                );
            }
        }
        run.apply(&serde_json::to_vec(&fixture["ended"]).unwrap())
            .unwrap();
    }
}
