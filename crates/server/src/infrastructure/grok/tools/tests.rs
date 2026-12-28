use super::*;
use serde_json::json;

fn call(name: &str, kind: &str, args: Value) -> Tools {
    let mut tools = Tools::default();
    let start = json!({"type":"tool_call","toolCallId":"x","toolName":name,"kind":kind,"status":"pending","rawInput":args});
    tools
        .record(&start, "/work", 0, &mut VecDeque::new())
        .unwrap();
    assert!(!tools.complete());
    tools
}
fn shell() -> Tools {
    call("run_terminal_command", "execute", json!({"command":"test"}))
}

#[test]
fn grok_previews_are_neither_output_nor_completion() {
    let mut tools = shell();
    let mut q = VecDeque::new();
    let mut v = json!({"type":"tool_call_update","toolCallId":"x","status":"in_progress","rawOutput":{"type":"Bash","command":"test","exit_code":0,"output":[27,97],"output_for_prompt":"private","truncated":false,"signal":null,"timed_out":false,"current_dir":"/work"}});
    tools.record(&v, "/work", 0, &mut q).unwrap();
    assert!(q.is_empty() && !tools.complete());
    v["status"] = json!("completed");
    v["rawOutput"]["exit_code"] = json!(1);
    tools.record(&v, "/work", 0, &mut q).unwrap();
    assert!(
        matches!(q.pop_front(),Some(Event::Tool{stage:ToolStage::Completed(Some(1)),text,..}) if text.ends_with('a') && !text.contains(['\x1b','p']))
    );
    assert!(tools.complete());
    v["rawOutput"]["command"] = json!("other");
    assert!(shell().record(&v, "/work", 0, &mut q).is_err());
}

#[test]
fn grok_refusals_do_not_echo_native_diagnostics_or_approve_anything() {
    for (reason, denied, cancelled) in [
        (
            "Tool `run_terminal_command` was not executed: Denied by permission policy: private",
            true,
            false,
        ),
        (
            "Tool `run_terminal_command` was not executed: No user is available to approve this command in this mode",
            true,
            false,
        ),
        (
            "User cancelled the execution for tool `run_terminal_command`",
            true,
            true,
        ),
        ("private permission error", false, false),
    ] {
        let mut tools = shell();
        let mut q = VecDeque::new();
        let v = json!({"type":"tool_call_update","toolCallId":"x","status":"failed","rawOutput":null,"content":[{"type":"content","content":{"type":"text","text":reason}}]});
        tools.record(&v, "/work", 0, &mut q).unwrap();
        assert_eq!((tools.denied, tools.refused), (denied, cancelled));
        assert!(
            matches!(q.pop_front(),Some(Event::Tool{stage:ToolStage::Failed,text,..}) if !text.contains("private"))
        );
    }
}

#[test]
fn grok_follow_up_without_a_read_has_only_a_bounded_excerpt() {
    let path = "/work/src.py";
    let mut tools = call(
        "search_replace",
        "edit",
        json!({"file_path":path,"old_string":"bad","new_string":"good"}),
    );
    let mut q = VecDeque::new();
    let v = json!({"type":"tool_call_update","toolCallId":"x","status":"completed","rawOutput":{"type":"SearchReplace","EditsApplied":{"absolute_path":path,"old_string":"bad","new_string":"good","tool_output_for_prompt":"private"}},"content":[{"type":"diff","path":path,"oldText":"bad","newText":"good","_meta":{"details":[{"old_string":"bad","old_line":2,"new_string":"good","new_line":2}]}}]});
    tools.record(&v, "/work", 0, &mut q).unwrap();
    assert!(
        matches!(q.pop_front(),Some(Event::Tool{stage:ToolStage::Reported(path),..}) if path=="src.py")
    );
    let Some(Event::Diff { text, .. }) = tools.patch() else {
        panic!("missing edit report")
    };
    assert!(text.contains("Grok edit excerpt.") && text.contains("@@ -2,1 +2,1 @@\n-bad\n+good"));
    assert!(!text.contains("private") && !text.contains("/work") && !text.contains("index "));
}

#[test]
fn grok_discovery_receipts_are_private_and_require_the_reported_count() {
    let mut seen = VecDeque::new();
    let mut tools = Tools::default();
    let start = json!({"type":"tool_call","toolCallId":"x","toolName":"search_tool","kind":"search_tool","status":"pending","rawInput":{"query":"secret"}});
    tools.record(&start, "/work", 0, &mut seen).unwrap();
    let mut end = json!({"type":"tool_call_update","toolCallId":"x","status":"completed","rawOutput":{"type":"SearchTool","result_count":0,"content":"{\"results\":[\"private\"]}"}});
    assert!(tools.record(&end, "/work", 0, &mut seen).is_err());
    end["rawOutput"]["result_count"] = json!(1);
    tools.record(&end, "/work", 0, &mut seen).unwrap();
    assert!(tools.complete());
    assert_eq!(seen.len(), 2);
    assert!(
        seen.iter()
            .all(|event| matches!(event,Event::Tool {text,..} if text.is_empty()))
    );
}

#[test]
fn grok_requires_exact_selected_inventory_and_matching_receipts() {
    let mut tools = Tools {
        selected: Some("list_dir"),
        ..Default::default()
    };
    let mut events = VecDeque::new();
    let mut request = json!({"type":"tool_call","toolName":"list_dir","kind":"list","status":"pending","rawInput":{"target_directory":"private"},"toolCallId":"one"});
    assert!(!tools.complete());
    assert!(tools.record(&request, "/work", 0, &mut events).is_err());
    for drift in [
        json!(["write"]),
        json!(["list_dir", "write"]),
        json!(["list_dir", "list_dir"]),
    ] {
        assert!(tools.inventory(&drift).is_err());
    }
    tools
        .inventory(&json!(["list_dir", "search_tool", "use_tool"]))
        .unwrap();
    request["toolName"] = json!("write");
    request["kind"] = json!("write");
    request["rawInput"]["file_path"] = json!("hidden");
    assert!(tools.record(&request, "/work", 0, &mut events).is_err());
    request["toolName"] = json!("list_dir");
    request["kind"] = json!("list");
    tools.record(&request, "/work", 0, &mut events).unwrap();
    let mut receipt = json!({"type":"tool_call_update","toolCallId":"one","status":"completed","rawOutput":{"type":"ListDir","Content":{"content":"private","absolute_root_path":"/other/private"}}});
    assert!(tools.record(&receipt, "/work", 0, &mut events).is_err());
    receipt["rawOutput"]["Content"]["absolute_root_path"] = json!("/work/private");
    tools.record(&receipt, "/work", 0, &mut events).unwrap();
    assert!(tools.complete());
    assert!(
        events
            .iter()
            .all(|e| matches!(e,Event::Tool{text,..} if text.is_empty()))
    );
    assert!(tools.record(&receipt, "/work", 0, &mut events).is_err());
}

#[test]
fn grok_question_refusal_does_not_supply_an_answer() {
    let mut tools = Tools {
        selected: Some("ask_user_question"),
        ..Default::default()
    };
    tools.inventory(&json!(["ask_user_question"])).unwrap();
    let mut events = VecDeque::new();
    let request = json!({"type":"tool_call","toolName":"ask_user_question","kind":"ask_user","status":"pending","rawInput":{"questions":[{"question":"private"}]},"toolCallId":"one"});
    tools.record(&request, "/work", 0, &mut events).unwrap();
    let receipt = |message: &str| json!({"type":"tool_call_update","toolCallId":"one","status":"completed","content":[{"type":"content","content":{"type":"text","text":message}}],"rawOutput":{"type":"AskUserQuestion","UserAnswered":{"message":message}}});
    assert!(
        tools
            .record(&receipt("approved"), "/work", 0, &mut events)
            .is_err()
    );
    tools
        .record(
            &receipt("No user is available to answer questions in this non-interactive session."),
            "/work",
            0,
            &mut events,
        )
        .unwrap();
    assert!(
        matches!(events.back(),Some(Event::Tool{stage:ToolStage::Failed,text,..}) if !text.contains("private"))
    );
    assert!(tools.complete() && !tools.denied);
}

#[test]
fn grok_plan_notification_requires_the_current_task_list() {
    let mut tools = Tools {
        selected: Some("todo_write"),
        ..Default::default()
    };
    let mut events = VecDeque::new();
    let entries = json!([{"content":"one","status":"pending"}]);
    assert!(tools.plan(&entries).is_err());
    tools.inventory(&json!(["todo_write"])).unwrap();
    for id in ["one", "two"] {
        let request = json!({"type":"tool_call","toolName":"todo_write","kind":"plan","status":"pending","rawInput":{"todos":entries},"toolCallId":id});
        let receipt = json!({"type":"tool_call_update","toolCallId":id,"status":"completed","rawOutput":{"type":"Todo","TodosUpdated":{"todos":entries,"summary_for_prompt":"private"}}});
        tools.record(&request, "/work", 0, &mut events).unwrap();
        tools.record(&receipt, "/work", 0, &mut events).unwrap();
        if id == "one" {
            assert!(tools.plan(&json!([])).is_err())
        } else {
            tools.plan(&entries).unwrap();
        }
        assert!(tools.plan(&entries).is_err());
    }
}

#[test]
fn grok_compound_call_ids_are_private_and_exact() {
    for (id, valid) in [
        ("call-1\nfc_2", true),
        ("call-1\n", false),
        ("one\ntwo\nthree", false),
        ("one\rtwo", false),
        ("\t", false),
    ] {
        let mut tools = Tools::default();
        let mut events = VecDeque::new();
        let start = json!({"type":"tool_call","toolCallId":id,"toolName":"read_file","kind":"read","status":"pending","rawInput":{"target_file":"/work/a"}});
        assert_eq!(tools.record(&start, "/work", 0, &mut events).is_ok(), valid);
        if valid {
            assert!(
                matches!(events.pop_front(), Some(Event::Tool{text,..}) if !text.contains("fc_2"))
            );
            let update = json!({"type":"tool_call_update","toolCallId":"call-1","status":null});
            assert!(tools.record(&update, "/work", 0, &mut events).is_err());
        }
    }
}

#[test]
fn grok_discovery_requires_exact_query_and_private_matches() {
    for (pattern, count, valid) in [
        ("private", 1, true),
        ("other", 1, false),
        ("private", 0, false),
    ] {
        let mut tools = call("search_tool", "search_tool", json!({"query":"private"}));
        let mut events = VecDeque::new();
        let raw = json!({"mode":"search","pattern":pattern,"matches":["hidden"]}).to_string();
        let end = json!({"type":"tool_call_update","toolCallId":"x","status":"completed","rawOutput":{"type":"SearchTool","result_count":count,"content":raw}});
        assert_eq!(tools.record(&end, "/work", 0, &mut events).is_ok(), valid);
        assert!(
            events
                .iter()
                .all(|e| matches!(e, Event::Tool{text,..} if text.is_empty()))
        );
    }
}

#[test]
fn grok_headless_rejection_is_a_refusal_and_never_an_approval() {
    let reason = "No one can approve this action in a non-interactive session, so it was not run. Do not retry it.";
    let mut end = json!({"type":"tool_call_update","toolCallId":"x","status":"failed","rawOutput":{"rejected":true},"content":[{"type":"content","content":{"type":"text","text":reason}}]});
    let mut tools = shell();
    let mut events = VecDeque::new();
    tools.record(&end, "/work", 0, &mut events).unwrap();
    assert!(tools.denied && tools.refused && tools.complete());
    assert!(
        matches!(events.front(),Some(Event::Tool{stage:ToolStage::Failed,text,..}) if !text.contains(reason))
    );
    end["rawOutput"]["rejected"] = json!(false);
    assert!(shell().record(&end, "/work", 0, &mut events).is_err());
}

#[test]
fn grok_grep_lines_bind_the_workspace_path_count_and_line_numbers() {
    let input = json!({"pattern":"test","glob":"*.rs","output_mode":"content"});
    let mut raw = json!({"exit_code":0,"match_count":1,"file_matches":[{"path":"/work/a.rs","matches":[{"line_number":4,"content":"test"}]}]});
    assert_eq!(
        &**grep_lines(&raw, &input, "/work").unwrap(),
        "./a.rs\n  4:test"
    );
    assert!(grep_lines(&raw, &input, "/another").is_err());
    raw["match_count"] = json!(0);
    assert!(grep_lines(&raw, &input, "/work").is_err());
    raw["match_count"] = json!(1);
    raw["file_matches"][0]["matches"][0]["line_number"] = json!(0);
    assert!(grep_lines(&raw, &input, "/work").is_err());
    raw["file_matches"][0]["matches"][0]["line_number"] = json!(1);
    raw["file_matches"][0]["path"] = json!("/work/../other.rs");
    assert!(grep_lines(&raw, &input, "/work").is_err());
}
