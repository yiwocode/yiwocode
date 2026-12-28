//! The production reader consumes real pipes. Incomplete output cannot
//! mint a continuation or publish usage, even after visible text.
use super::*;
use tokio::sync::Semaphore;

const ID: &str = "01234567-0123-4567-8901-0123456789ab";

async fn fixture(ending: &str) -> Live {
    static SLOTS: Semaphore = Semaphore::const_new(3);
    let mut command = Command::new("/bin/sh");
    command.env_clear().arg("-c").arg(r#"printf '%s\n' '{"type":"thought","data":"internal"}' '{"type":"text","data":"answer"}';printf '%s' "$1""#).arg("receiver").arg(ending).stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::null());
    let child = Owned::launch(command, SLOTS.acquire().await.unwrap())
        .await
        .unwrap();
    let mut reader = Grok::new(NonZeroU64::MIN, "owner", "/work", ID).unwrap();
    reader.live_model = Some("fixture".into());
    reader.prompt("request").unwrap();
    Live {
        generation: 1,
        command: None,
        child: Some(child),
        reader: Some(reader),
        history: None,
        fields: None,
        effort: "default".into(),
        prompt: Zeroizing::default(),
        turn: "one".into(),
        started: false,
        checking: None,
        denied: false,
        compactable: false,
        terminal: None,
        request: None,
        usage: None,
        completed: None,
    }
}

#[tokio::test]
async fn truncated_stdout_separates_thought_from_answer_and_refuses_resume() {
    let mut live = fixture(r#"{"type":"end","requestId":"cut"#).await;
    assert!(matches!(live.next().await,Ok(Event::Started(id)) if id=="one"));
    assert!(
        matches!(live.next().await,Ok(Event::Thinking(crate::domain::display::thinking::Signal::Delta(text))) if text=="internal")
    );
    assert!(matches!(live.next().await,Ok(Event::Text(text)) if text=="answer"));
    assert!(matches!(
        live.next().await,
        Err(Error::Protocol(GrokError::Uncertain))
    ));
    assert!(live.completed.is_none() && live.usage.is_none());
    assert!(live.child.as_ref().unwrap().guard.exited());
}

#[tokio::test]
async fn unexpected_model_rejects_completion_and_stale_interrupt() {
    let mut live = fixture("").await;
    assert!(live.interrupt("earlier").is_err());
    let unexpected = "other";
    let frame = serde_json::json!({"type":"end","sessionId":ID,"requestId":"01234567-0123-4567-8901-0123456789ac","cwd":"/work","stopReason":"end_turn","modelUsage":{(unexpected):{}}});
    let reader = live.reader.as_mut().unwrap();
    reader
        .feed(1, b"{\"type\":\"text\",\"data\":\"a\"}\n")
        .unwrap();
    assert!(reader.feed(1, format!("{frame}\n").as_bytes()).is_err());
    assert!(live.completed.is_none());
}

#[tokio::test]
async fn pending_tool_interrupts_inferred_thinking_without_an_answer() {
    let mut live = fixture("").await;
    let reader = live.reader.as_mut().unwrap();
    reader
        .feed(1, b"{\"type\":\"thought\",\"data\":\"visible\"}\n")
        .unwrap();
    reader.feed(1, br#"{"type":"tool_call","kind":"write","toolName":"write","status":"pending","toolCallId":"one"}
"#).unwrap();
    use crate::domain::display::thinking::Signal;
    assert!(matches!(
        reader.pending.pop_front(),
        Some(Event::Thinking(Signal::Delta(_)))
    ));
    assert!(matches!(
        reader.pending.pop_front(),
        Some(Event::Thinking(Signal::Transition))
    ));
}

#[tokio::test]
async fn grok_native_tools_allow_interleaving_and_reject_duplicate_results() {
    let mut live = fixture("").await;
    let reader = live.reader.as_mut().unwrap();
    reader.tools = Some(Default::default());
    for id in ["first", "second"] {
        let frame = serde_json::json!({"type":"tool_call","kind":"read","toolName":"read_file","status":"pending","toolCallId":id,"rawInput":{"target_file":"/work/src.py"}});
        reader.feed(1, format!("{frame}\n").as_bytes()).unwrap();
    }
    let result=br#"{"type":"tool_call_update","status":"completed","toolCallId":"second","rawOutput":{"type":"ReadFile","FileContent":{"content":"private","raw_output":"private","absolute_path":"/work/src.py"}}}
"#;
    reader.feed(1, result).unwrap();
    assert!(reader.pending.iter().any(|event| matches!(event,Event::Tool{ordinal:2, text,..} if text.contains("src.py") && !text.contains("private"))));
    assert!(reader.feed(1, result).is_err());
    assert!(reader.pending.is_empty());
}

#[tokio::test]
async fn grok_rate_limit_is_advisory_only_for_a_matching_live_error() {
    for (path, reason, expected) in [
        ("/work", "Rate limit reached", true),
        ("/work", "Grok Build usage limit reached", true),
        ("/other", "Usage limit reached", false),
        ("/work", "other error", false),
        ("/other", "Rate limit", false),
    ] {
        let mut live = fixture("").await;
        let frame = serde_json::json!({"type":"error","cwd":path,"message":reason});
        assert!(
            live.reader
                .as_mut()
                .unwrap()
                .feed(1, format!("{frame}\n").as_bytes())
                .is_err()
        );
        assert_eq!(live.rate_limited(), expected);
        assert!(live.completed.is_none());
    }
}

#[tokio::test]
async fn grok_interrupt_end_without_the_supervised_interrupt_is_unknown() {
    let end = serde_json::json!({"type":"end","stopReason":"cancelled","requestId":"","sessionId":ID,"cwd":"/work","usage_is_incomplete":true});
    let mut live = fixture(&format!("{end}\n")).await;
    live.reader.as_mut().unwrap().tools = Some(Default::default());
    assert!(matches!(live.next().await, Ok(Event::Started(_))));
    assert!(matches!(live.next().await, Ok(Event::Thinking(_))));
    assert!(matches!(live.next().await, Ok(Event::Text(_))));
    assert!(matches!(
        live.next().await,
        Err(Error::Protocol(GrokError::Uncertain))
    ));
    assert!(live.completed.is_none());
}
