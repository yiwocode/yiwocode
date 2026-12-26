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
