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
    reader.live = true;
    reader.prompt("request").unwrap();
    Live {
        generation: 1,
        command: None,
        child: Some(child),
        reader: Some(reader),
        history: None,
        prompt: Zeroizing::default(),
        turn: "one".into(),
        started: false,
        checking: None,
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
    let frame = serde_json::json!({"type":"end","sessionId":ID,"requestId":"01234567-0123-4567-8901-0123456789ac","cwd":"/work","stopReason":"end_turn","modelUsage":{"other":{}}});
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
