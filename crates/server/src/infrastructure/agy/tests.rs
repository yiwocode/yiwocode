//! Synthetic AGY stream-json projections. No account, model or process.
use super::*;
use serde_json::{Value, json};
const ID: &str = "12345678-1234-4123-8123-123456789abc";

fn local() -> Agy {
    Agy::local(NonZeroU64::MIN, "binding", "/work").unwrap()
}
fn init() -> Value {
    json!({"event":"init","conversation_id":ID,"init":{"cwd":"/work","tools":[],"permission_mode":"request-review"}})
}
fn step(index: u32, kind: &str, state: &str) -> Value {
    json!({"event":"step_update","step_update":{"conversation_id":ID,"step_index":index,"state":state,"step_type":kind}})
}
fn result(text: &str) -> Value {
    json!({"event":"result","result":{"conversation_id":ID,"status":"SUCCESS","response":text}})
}
fn lines(frames: &[Value]) -> Vec<u8> {
    frames
        .iter()
        .flat_map(|v| format!("{v}\n").into_bytes())
        .collect()
}
fn round(index: u32) -> Vec<u8> {
    let mut first = step(index + 1, "agent_response", "ACTIVE");
    first["step_update"]["text_delta"] = json!("一");
    let mut last = step(index + 1, "agent_response", "DONE");
    last["step_update"]["text_delta"] = json!("two");
    lines(&[
        step(index, "user_input", "DONE"),
        first,
        last,
        step(index + 2, "checkpoint", "DONE"),
        result("一two"),
    ])
}
fn twice() -> Agy {
    let mut a = local();
    assert!(!a.proven_reuse());
    assert!(
        !a.args()
            .iter()
            .any(|s| s.starts_with("--remote") || *s == "--continue")
    );
    for i in [0, 3] {
        let prompt = format!("synthetic\n{i}");
        let bytes = a.prompt(&prompt).unwrap();
        assert_eq!(bytes.iter().filter(|b| **b == b'\n').count(), 1);
        assert_eq!(
            serde_json::from_slice::<Value>(&bytes).unwrap(),
            json!({"event":"user","message":{"content":prompt}})
        );
        assert!(a.prompt("duplicate").is_err());
        if i == 0 {
            a.feed(1, &lines(&[init()])).unwrap();
        }
        let mut events = vec![];
        for chunk in round(i).chunks(3) {
            events.extend(a.feed(1, chunk).unwrap());
        }
        assert_eq!(
            events,
            vec![
                StreamEvent::TurnStarted,
                StreamEvent::MessageStarted,
                StreamEvent::Text("一".into()),
                StreamEvent::Text("two".into()),
                StreamEvent::MessageCompleted,
                StreamEvent::TurnCompleted
            ]
        );
        assert_eq!(a.proven_reuse(), i == 3);
    }
    a
}
#[test]
fn two_inputs_then_consume_only_confirmed_local_identity() {
    let token = twice().finish(true).unwrap();
    let mut resumed = token
        .resume(NonZeroU64::new(2).unwrap(), "binding", "/work")
        .unwrap();
    assert!(resumed.args().ends_with(&["--conversation", ID]));
    assert!(!resumed.proven_reuse());
    resumed.feed(2, &lines(&[init()])).unwrap();
    resumed.prompt("next").unwrap();
    let events = resumed.feed(2, &round(6)).unwrap();
    assert_eq!(events.last(), Some(&StreamEvent::TurnCompleted));
    for (g, b, cwd) in [
        (1, "binding", "/work"),
        (2, "other", "/work"),
        (2, "binding", "/other"),
    ] {
        let token = twice().finish(true).unwrap();
        assert!(token.resume(NonZeroU64::new(g).unwrap(), b, cwd).is_err());
    }
}
#[test]
fn partial_result_malformed_tail_and_timeout_have_no_resume() {
    let mut a = twice();
    a.prompt("uncertain").unwrap();
    let bytes = round(6);
    let events = a.feed(1, &bytes[..bytes.len() - 1]).unwrap();
    assert!(!events.contains(&StreamEvent::TurnCompleted));
    assert!(!a.proven_reuse());
    assert!(a.finish(true).is_err());
    let mut a = twice();
    a.prompt("uncertain").unwrap();
    a.close();
    assert!(a.prompt("automatic retry").is_err());
    assert!(a.feed(1, &round(6)).is_err());
    assert!(a.finish(true).is_err());
    let mut a = twice();
    a.prompt("third").unwrap();
    let mut bytes = round(6);
    bytes.extend_from_slice(b"{\"event\":");
    assert!(a.feed(1, &bytes).is_err());
    assert!(!a.proven_reuse());
    assert!(a.finish(true).is_err());
    assert!(twice().finish(false).is_err());
}

#[test]
fn reject_cross_binding_invalid_mode_and_duplicate_round() {
    let mut a = twice();
    a.prompt("third").unwrap();
    assert!(a.feed(1, &round(3)).is_err());
    for field in ["cwd", "permission_mode"] {
        let mut a = local();
        let mut msg = init();
        msg["init"][field] = json!("mismatch");
        assert!(a.feed(1, &lines(&[msg])).is_err());
        assert!(a.prompt("test").is_err());
    }
    let mut a = twice()
        .finish(true)
        .unwrap()
        .resume(NonZeroU64::new(2).unwrap(), "binding", "/work")
        .unwrap();
    let mut v = init();
    v["conversation_id"] = json!("92345678-1234-4123-8123-123456789abc");
    assert!(a.feed(2, &lines(&[v])).is_err());
}

#[test]
fn conflicting_or_unbound_terminal_never_allows_continuation() {
    for field in ["response", "conversation_id", "finished_reason", "error"] {
        let mut a = local();
        a.prompt("first").unwrap();
        let mut reply = step(2, "agent_response", "DONE");
        reply["step_update"]["text_delta"] = json!("ok");
        let mut end = result("ok");
        end["result"][field] = json!("cancelled");
        let records = lines(&[init(), step(1, "user_input", "DONE"), reply, end]);
        assert!(a.feed(1, &records).is_err(), "{field}");
        assert!(a.prompt("second").is_err());
        assert!(a.finish(true).is_err());
    }
}

#[test]
fn fail_on_malformed_json_unknown_tools_and_limits() {
    let mut a = local();
    assert!(a.prompt(&"x".repeat(MAX_TEXT + 1)).is_err());
    a.prompt("first").unwrap();
    let mut tool = step(2, "tool", "DONE");
    tool["step_update"]["tool_info"] = json!({"content":"private"});
    let err = a
        .feed(1, &lines(&[init(), step(1, "user_input", "DONE"), tool]))
        .unwrap_err();
    assert!(!format!("{err:?}").contains("private"));
    for bad in [
        vec![0; MAX_FRAME + 1],
        b"{\"event\":\"result\",\"\\u0065vent\":\"result\"}\n".to_vec(),
        vec![255, b'\n'],
    ] {
        let mut a = twice();
        a.prompt("new").unwrap();
        assert!(a.feed(1, &bad).is_err());
        assert!(a.finish(true).is_err());
    }
}

#[test]
fn resume_waits_for_matching_init_and_honors_generation() {
    let mut a = twice()
        .finish(true)
        .unwrap()
        .resume(NonZeroU64::new(2).unwrap(), "binding", "/work")
        .unwrap();
    assert!(a.prompt("early").is_err());
    assert!(a.feed(1, &lines(&[init()])).is_err());
    assert!(a.prompt("late").is_err());
    let mut a = twice();
    a.prompt("third").unwrap();
    let failure = json!({"event":"result","result":{"status":"ERROR","conversation_id":ID,"error":"private","response":""}});
    assert_eq!(
        a.feed(1, &lines(&[failure])).unwrap(),
        [StreamEvent::TurnFailed]
    );
    assert!(a.prompt("again").is_err());
    assert!(a.finish(true).is_err());
}

#[test]
fn contradictory_envelope_and_payload_ids_seal_the_peer() {
    for kind in ["init", "step_update", "result"] {
        let mut a = local();
        let mut records = vec![init()];
        if kind != "init" {
            a.prompt("first").unwrap();
            records.push(step(0, "user_input", "DONE"));
            let mut reply = step(1, "agent_response", "DONE");
            reply["step_update"]["text_delta"] = json!("ok");
            records.push(reply);
            if kind == "result" {
                records.push(result("ok"))
            }
        }
        let frame = records.last_mut().unwrap();
        let other = json!("92345678-1234-4123-8123-123456789abc");
        if kind == "init" {
            frame["init"]["conversation_id"] = other
        } else {
            frame["conversation_id"] = other
        }
        assert!(a.feed(1, &lines(&records)).is_err(), "{kind}");
        assert!(!a.proven_reuse());
        assert!(a.prompt("second").is_err());
        assert!(a.finish(true).is_err());
    }
}

#[test]
fn mixed_size_records_keep_the_result_and_reject_a_bad_tail() {
    let mut a = local();
    let header = lines(&[init()]);
    let padding = vec![b' '; MAX_FRAME - header.len()];
    assert!(a.feed(1, &padding).unwrap().is_empty());
    assert!(a.feed(1, &header).unwrap().is_empty());
    let _ = a.prompt("synthetic").unwrap();
    let events = a.feed(1, &round(0)).unwrap();
    assert!(matches!(events.last(), Some(StreamEvent::TurnCompleted)));
    let _ = a.prompt("next").unwrap();
    let mut invalid = round(3);
    invalid.extend_from_slice(b"{\n");
    assert!(a.feed(1, &invalid).is_err());
    assert!(a.line.is_empty());
    assert!(a.finish(true).is_err());
}

fn interrupted() -> Value {
    json!({"event":"result","result":{"conversation_id":ID,"status":"ERROR",
        "finished_reason":"interrupted","error":"interrupted","response":"partial"}})
}

fn active() -> Agy {
    let mut a = local();
    a.prompt("first").unwrap();
    let mut partial = step(1, "agent_response", "ACTIVE");
    partial["step_update"]["text_delta"] = json!("partial");
    a.feed(1, &lines(&[init(), step(0, "user_input", "DONE"), partial]))
        .unwrap();
    a
}

#[test]
fn interrupt_needs_bound_receipt_then_explicit_recovery() {
    for code in [0, 1, 130] {
        let mut a = active();
        assert!(a.request_interrupt(2).is_err());
        a.request_interrupt(1).unwrap();
        assert!(a.request_interrupt(1).is_err());
        assert!(a.prompt("duplicate").is_err());
        let frame = lines(&[interrupted()]);
        let (head, tail) = frame.split_at(frame.len() - 1);
        assert!(a.feed(1, head).unwrap().is_empty());
        assert_eq!(a.feed(1, tail).unwrap(), [StreamEvent::TurnInterrupted]);
        assert_eq!(a.confirmed_step(), Some(0));
        assert!(a.step_reading().is_none());
        assert!(!a.proven_reuse());
        assert!(a.prompt("duplicate").is_err());
        let token = a.finish_interrupted(code);
        if code != 1 {
            assert!(token.is_err());
            continue;
        }
        let mut b = token
            .unwrap()
            .resume(2.try_into().unwrap(), "binding", "/work")
            .unwrap();
        assert!(b.args().ends_with(&["--conversation", ID]));
        assert!(b.prompt("early").is_err());
        b.feed(2, &lines(&[init()])).unwrap();
        assert_eq!(b.confirmed_step(), Some(0));
        b.prompt("new").unwrap();
        assert!(b.feed(2, &round(1)).is_err());
    }
}

#[test]
fn interrupt_does_not_turn_unrelated_failures_or_exit_into_confirmation() {
    let mut a = active();
    assert_eq!(
        a.feed(1, &lines(&[interrupted()])).unwrap(),
        [StreamEvent::TurnFailed]
    );
    assert!(a.finish_interrupted(1).is_err());
    for field in [
        "error",
        "finished_reason",
        "response",
        "conversation_id",
        "status",
    ] {
        let mut row = interrupted();
        row["result"][field] = json!("other");
        let mut a = active();
        a.request_interrupt(1).unwrap();
        assert!(
            !a.feed(1, &lines(&[row]))
                .unwrap_or_default()
                .contains(&StreamEvent::TurnInterrupted)
        );
        assert!(a.finish_interrupted(1).is_err());
    }
    for bytes in [
        vec![],
        b"{".to_vec(),
        lines(&[interrupted(), interrupted()]),
    ] {
        let mut a = active();
        a.request_interrupt(1).unwrap();
        assert!(a.feed(1, &bytes).unwrap_or_default().is_empty());
        assert!(a.finish_interrupted(1).is_err());
    }
}

#[test]
fn interrupt_can_lose_the_race_to_success() {
    let mut a = active();
    a.request_interrupt(1).unwrap();
    let events = a
        .feed(
            1,
            &lines(&[step(1, "agent_response", "DONE"), result("partial")]),
        )
        .unwrap();
    assert_eq!(
        events,
        [StreamEvent::MessageCompleted, StreamEvent::TurnCompleted]
    );
    assert!(a.request_interrupt(1).is_err());
    assert!(a.prompt("again").is_err());
    assert!(a.finish_interrupted(1).is_err());
}

#[test]
fn resumed_system_notice_is_not_exposed_as_a_reply() {
    let mut instance = local();
    instance.feed(1, &lines(&[init()])).unwrap();
    let _wire = instance.prompt("next").unwrap();
    instance
        .feed(1, &lines(&[step(0, "user_input", "DONE")]))
        .unwrap();
    assert!(
        instance
            .feed(1, &lines(&[step(1, "system_message", "DONE")]))
            .unwrap()
            .is_empty()
    );
    let mut wrong = step(2, "system_message", "DONE");
    wrong["step_update"]["text_delta"] = json!("private");
    assert!(instance.feed(1, &lines(&[wrong])).is_err());
}

fn coding_turn() -> Agy {
    let mut a = local();
    a.coding = Some(Box::default());
    let mut start = init();
    start["init"]["tools"] = json!([
        "view_file",
        "replace_file_content",
        "write_to_file",
        "call_mcp_tool",
        "search_web",
        "run_workflow",
        "manage_task",
        "manage_subagents",
        "invoke_subagent",
        "run_command"
    ]);
    a.feed(1, &lines(&[start])).unwrap();
    a.prompt("work").unwrap();
    a.feed(1, &lines(&[step(1, "user_input", "DONE")])).unwrap();
    a
}

fn tool(index: u32, state: &str, name: &str, args: Value) -> Value {
    let mut row = step(index, "tool", state);
    row["step_update"]["tool_name"] = json!(name);
    row["step_update"]["tool_info"] = json!({"name":name,"parameters":args});
    row
}

#[test]
fn agy_native_coding_recognizes_an_empty_prelude_and_matched_step_pair() {
    let mut a = coding_turn();
    let mut end = tool(3, "DONE", "run_command", json!({"CommandLine":"check"}));
    end["step_update"]["tool_info"]["output"] =
        json!("Command exited with code 1.\n\nCommand output:\nassertion");
    let mut reply = step(4, "agent_response", "DONE");
    reply["step_update"]["text_delta"] = json!("ok");
    let batch = lines(&[
        step(2, "agent_response", "DONE"),
        tool(3, "ACTIVE", "run_command", json!({"CommandLine":"check"})),
        end,
        reply,
        step(5, "checkpoint", "DONE"),
        result("ok"),
    ]);
    assert!(a.feed(1, &batch).is_ok());
    assert_eq!(a.confirmed_step(), Some(5));
}

fn command_step(state: &str) -> Value {
    tool(2, state, "run_command", json!({"CommandLine":"check"}))
}

fn denied(action: &str) -> Value {
    let mut frame = result("");
    frame["result"]["denied_actions"] = json!([{"action":action,"display_name":"private"}]);
    frame
}

#[test]
fn coding_requires_a_live_advertisement_and_exact_step_pair() {
    for frame in [
        command_step("ACTIVE"),
        tool(3, "DONE", "run_command", json!({"CommandLine":"check"})),
        tool(2, "DONE", "run_command", json!({"CommandLine":"changed"})),
        tool(2, "DONE", "read_file", json!({"Path":"/work/file"})),
        step(3, "agent_response", "DONE"),
        denied("command"),
        json!({"event":"approval","approval":{"allow":true}}),
    ] {
        let mut a = coding_turn();
        a.feed(1, &lines(&[command_step("ACTIVE")])).unwrap();
        assert!(a.feed(1, &lines(&[frame])).is_err());
        assert!(a.coding.is_none());
    }
    let mut a = coding_turn();
    a.coding = Some(Box::default());
    assert!(a.feed(1, &lines(&[command_step("ACTIVE")])).is_err());
    let mut a = coding_turn();
    let mut wrong = command_step("ACTIVE");
    wrong["step_update"]["tool_info"]["name"] = json!("read_file");
    assert!(a.feed(1, &lines(&[wrong])).is_err());
}

#[test]
fn agy_mcp_denial_is_observed_without_disclosing_arguments_or_granting_execution() {
    use crate::infrastructure::coding::{Event, ToolStage};
    let mcp = |state| {
        tool(
            2,
            state,
            "call_mcp_tool",
            json!({"ServerName":"private","ToolName":"private","Arguments":{"key":"private"}}),
        )
    };
    let mut a = coding_turn();
    a.feed(1, &lines(&[mcp("ACTIVE"), mcp("DONE"), denied("mcp")]))
        .unwrap();
    let tools = a.coding.unwrap();
    assert!(tools.denied);
    assert!(!tools.inventory().contains(&"mcp.call"));
    assert!(matches!(tools.events.front(), Some(Event::Tool {
        stage: ToolStage::Started("MCP tool"), text, ..
    }) if text.is_empty()));
    assert!(matches!(tools.events.back(), Some(Event::Tool {
        stage: ToolStage::Failed, text, ..
    }) if text.contains("denied") && !text.contains("private")));
    for unsupported in [result(""), denied("command")] {
        assert!(
            coding_turn()
                .feed(1, &lines(&[mcp("ACTIVE"), mcp("DONE"), unsupported]))
                .is_err()
        );
    }
}

#[test]
fn denial_is_a_turn_receipt_and_cannot_manufacture_a_tool_success() {
    use crate::infrastructure::coding::{Event, ToolStage};
    let mut a = coding_turn();
    let mut failed = command_step("ERROR");
    failed["step_update"]["tool_info"]["error"] = json!({"message":"private"});
    a.feed(1, &lines(&[command_step("ACTIVE"), failed]))
        .unwrap();
    assert_eq!(a.confirmed_step(), Some(1));
    assert_eq!(a.identity.occupied_step, Some(2));
    assert_eq!(
        a.feed(1, &lines(&[denied("command")])).unwrap(),
        [StreamEvent::TurnCompleted]
    );
    let tools = a.coding.unwrap();
    assert!(tools.denied);
    assert!(
        matches!(tools.events.back(),Some(Event::Tool {ordinal:1,stage:ToolStage::Failed,text}) if text.contains("denied") && !text.contains("private"))
    );
    let mut duplicate = denied("command");
    duplicate["result"]["denied_actions"] =
        json!([{"action":"command","display_name":"x"},{"action":"command","display_name":"x"}]);
    for bad in [duplicate, denied("write_file"), result("")] {
        let mut a = coding_turn();
        assert!(
            a.feed(
                1,
                &lines(&[command_step("ACTIVE"), command_step("DONE"), bad])
            )
            .is_err()
        );
    }
}

#[test]
fn ambiguous_writes_cannot_emit_a_report_or_share_a_denial_with_a_successful_command() {
    use crate::infrastructure::coding::{Event, ToolStage};
    let mut a = coding_turn();
    let mut done = command_step("DONE");
    done["step_update"]["tool_info"]["output"] =
        json!("Command exited with code 0.\n\nCommand output:\nOK");
    a.feed(1, &lines(&[command_step("ACTIVE"), done])).unwrap();
    let stream = &a.coding.as_ref().unwrap().events;
    assert!(matches!(
        stream.back(),
        Some(Event::Tool {
            stage: ToolStage::Completed(Some(0)),
            ..
        })
    ));
    for i in [3, 4] {
        let file = |state| tool(i, state, "edit_file", json!({"Path":format!("/work/{i}")}));
        a.feed(1, &lines(&[file("ACTIVE"), file("DONE")])).unwrap();
    }
    a.feed(1, &lines(&[denied("write_file")])).unwrap();
    let stream = a.coding.unwrap().events;
    assert_eq!(
        stream
            .iter()
            .filter(|e| matches!(
                e,
                Event::Tool {
                    stage: ToolStage::Output,
                    ..
                }
            ))
            .count(),
        2
    );
    assert!(!stream.iter().any(|e| matches!(
        e,
        Event::Tool {
            stage: ToolStage::Reported(_) | ToolStage::Failed,
            ..
        }
    )));
}

#[test]
fn no_late_tool_after_checkpoint_or_reuse_after_interrupt() {
    let mut a = coding_turn();
    let mut response = step(2, "agent_response", "DONE");
    response["step_update"]["text_delta"] = json!("final");
    a.feed(1, &lines(&[response, step(3, "checkpoint", "DONE")]))
        .unwrap();
    assert!(
        a.feed(
            1,
            &lines(&[tool(4, "ACTIVE", "read_file", json!({"Path":"/work/file"}))])
        )
        .is_err()
    );
    let mut a = coding_turn();
    a.feed(1, &lines(&[command_step("ACTIVE")])).unwrap();
    a.request_interrupt(1).unwrap();
    let mut stop = interrupted();
    stop["result"]["response"] = json!("");
    assert_eq!(
        a.feed(1, &lines(&[stop])).unwrap(),
        [StreamEvent::TurnInterrupted]
    );
    assert_eq!(a.finish_interrupted(1).unwrap().occupied_step, Some(2));
}

#[test]
fn unconfirmed_receipts_and_unknown_exit_formats_never_complete() {
    for value in [
        "",
        "Command exited with code +1.",
        "output only",
        "Command exited with code 0. extra",
    ] {
        let mut a = coding_turn();
        let mut done = command_step("DONE");
        done["step_update"]["tool_info"]["output"] = json!(value);
        let mut reply = step(3, "agent_response", "DONE");
        reply["step_update"]["text_delta"] = json!("ok");
        assert!(
            a.feed(
                1,
                &lines(&[command_step("ACTIVE"), done, reply, result("ok")])
            )
            .is_err()
        );
    }
}

#[test]
fn agy_structured_results_require_the_correlated_schema_and_exact_final_object() {
    use yiwocode_protocol::native::output::Fields;
    let fields: Fields = serde_json::from_value(json!({"ok":"boolean"})).unwrap();
    let mut draft = step(2, "agent_response", "DONE");
    draft["step_update"]["text_delta"] = json!("draft\n");
    let mut formatted = step(4, "agent_response", "DONE");
    formatted["step_update"]["text_delta"] = json!("{\"ok\":true}\n");
    let mut terminal = result("draft\n{\"ok\":true}\n");
    terminal["result"]["structured_output"] = json!({"ok":true});
    terminal["result"]["json_schema"] = fields.schema();
    for change in ["schema", "object", "type", "extra", "missing", "valid"] {
        let mut agent = coding_turn();
        agent.coding.as_mut().unwrap().fields = Some(fields.clone());
        let mut last = terminal.clone();
        match change {
            "schema" => last["result"]["json_schema"] = json!({}),
            "object" => last["result"]["structured_output"]["ok"] = json!(false),
            "type" => last["result"]["structured_output"]["ok"] = json!("true"),
            "extra" => last["result"]["structured_output"]["extra"] = json!(0),
            "missing" => last["result"]["structured_output"] = Value::Null,
            _ => (),
        }
        let before = agent
            .feed(
                1,
                &lines(&[
                    draft.clone(),
                    step(3, "user_input", "DONE"),
                    formatted.clone(),
                    step(5, "finish", "DONE"),
                ]),
            )
            .unwrap();
        assert!(
            !before
                .iter()
                .any(|e| matches!(e, StreamEvent::Text(_) | StreamEvent::TurnStarted))
        );
        let events = agent.feed(1, &lines(&[last]));
        if change == "valid" {
            assert!(
                matches!(events.unwrap().as_slice(),[StreamEvent::Text(text),StreamEvent::TurnCompleted] if text=="{\"ok\":true}\n")
            );
        } else {
            assert!(events.is_err());
        }
    }
}

#[test]
fn agy_observes_host_tools_without_copying_private_parameters_or_output() {
    use crate::infrastructure::coding::{Event, ToolStage};
    for (name, params) in [
        ("search_web", json!({"query":"private"})),
        ("manage_task", json!({"Action":"list"})),
        ("manage_subagents", json!({"Action":"list"})),
        ("run_workflow", json!({"ScriptPath":"private"})),
    ] {
        let mut a = coding_turn();
        let mut done = tool(2, "DONE", name, params.clone());
        done["step_update"]["tool_info"]["output"] = json!("private");
        let mut reply = step(3, "agent_response", "DONE");
        reply["step_update"]["text_delta"] = json!("ok");
        a.feed(
            1,
            &lines(&[
                tool(2, "ACTIVE", name, params.clone()),
                done,
                reply,
                result("ok"),
            ]),
        )
        .unwrap();
        let tools = a.coding.unwrap();
        assert_eq!(tools.events.len(), 2);
        assert!(
            tools
                .events
                .iter()
                .all(|e| matches!(e,Event::Tool{text,..} if text.is_empty()))
        );
        let mut other = coding_turn();
        assert!(
            other
                .feed(
                    1,
                    &lines(&[
                        tool(2, "ACTIVE", name, params),
                        tool(2, "DONE", name, json!({}))
                    ])
                )
                .is_err()
        );
    }
    let mut a = coding_turn();
    let workflow = |s| tool(2, s, "run_workflow", json!({"Script":"private"}));
    a.feed(
        1,
        &lines(&[workflow("ACTIVE"), workflow("DONE"), denied("command")]),
    )
    .unwrap();
    assert!(matches!(
        a.coding.unwrap().events.back(),
        Some(Event::Tool {
            stage: ToolStage::Failed,
            ..
        })
    ));
}

#[test]
fn agy_child_step_is_only_a_parent_observation() {
    use crate::infrastructure::coding::{Event, ToolStage};
    let child = |n, state| {
        let mut v = step(n, "subagent", state);
        v["step_update"]["tool_name"] = json!("invoke_subagent");
        v["step_update"]["subagent_info"] = json!({"detail":"private"});
        v
    };
    let mut a = coding_turn();
    let mut reply = step(5, "agent_response", "DONE");
    reply["step_update"]["text_delta"] = json!("ok");
    a.feed(
        1,
        &lines(&[
            child(2, "ACTIVE"),
            child(2, "DONE"),
            step(3, "agent_response", "DONE"),
            step(4, "system_message", "DONE"),
            reply,
            result("ok"),
        ]),
    )
    .unwrap();
    assert!(
        matches!(a.coding.unwrap().events.back(),Some(Event::Tool{stage:ToolStage::Snapshot(_),text,..}) if !text.contains("private"))
    );
    for wrong in [
        child(3, "DONE"),
        child(2, "ACTIVE"),
        command_step("ACTIVE"),
        result("ok"),
    ] {
        assert!(
            coding_turn()
                .feed(1, &lines(&[child(2, "ACTIVE"), wrong]))
                .is_err()
        );
    }
}

#[test]
fn current_native_file_tool_names_discover_the_same_file_operations() {
    use crate::infrastructure::coding::{Event, ToolStage};
    let mut a = local();
    a.coding = Some(Box::default());
    let mut start = init();
    start["init"]["tools"] = json!([
        "read_file",
        "edit_file",
        "write_file",
        "multi_replace_file_content",
        "run_command"
    ]);
    a.feed(1, &lines(&[start])).unwrap();
    a.prompt("work").unwrap();
    a.feed(1, &lines(&[step(1, "user_input", "DONE")])).unwrap();
    let inventory = a.coding.as_ref().unwrap().inventory();
    for action in ["tools.read", "tools.edit", "tools.write", "tools.shell"] {
        assert!(inventory.contains(&action), "{action}");
    }
    let read = |state| tool(2, state, "read_file", json!({"Path":"/work/file"}));
    a.feed(1, &lines(&[read("ACTIVE"), read("DONE")])).unwrap();
    let edit = |state| tool(3, state, "edit_file", json!({"Path":"/work/file"}));
    a.feed(1, &lines(&[edit("ACTIVE"), edit("DONE")])).unwrap();
    let write = |state| tool(4, state, "write_file", json!({"Path":"/work/new"}));
    a.feed(1, &lines(&[write("ACTIVE"), write("DONE")]))
        .unwrap();
    assert_eq!(a.confirmed_step(), Some(4));
    let tools = a.coding.as_ref().unwrap();
    assert!(tools.active().is_none());
    let started: Vec<_> = tools
        .events
        .iter()
        .filter_map(|e| match e {
            Event::Tool {
                stage: ToolStage::Started(label),
                ..
            } => Some(*label),
            _ => None,
        })
        .collect();
    assert_eq!(started, ["Read file", "Edit file", "Write file"]);
}
