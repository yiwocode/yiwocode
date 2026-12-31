//! Synthetic RPC and private temporary session directories only.
use super::*;
use crate::infrastructure::data;
use futures_util::FutureExt;
use serde_json::json;
use std::{fs, path::PathBuf};
use tokio::io::{duplex, split};

const ID: &str = "12345678-1234-7654-8765-123456789012";

fn state() -> Value {
    json!({"type":"response","command":"get_state","id":"1-1","success":true,
        "data":{"isStreaming":false,"isCompacting":false,"pendingMessageCount":0,
        "model":{"provider":"test-local","id":"model-v1.0","input":["text","image"],"baseUrl":"secret"},
        "thinkingLevel":"max","messageCount":0,"sessionId":ID}})
}

#[test]
fn discovery_requires_exact_idle_text_model_and_drops_private_fields() {
    let model = process::inspect(&state()).unwrap();
    assert_eq!(model.id, "test-local/model-v1.0");
    let mut custom = state();
    custom["data"]["model"]["id"] = json!("custom/model:1");
    assert_eq!(
        process::inspect(&custom).unwrap().id,
        "test-local/custom/model:1"
    );
    assert_eq!(model.default_effort, "max");
    assert_eq!(model.efforts, ["max"]);
    assert_eq!(model.inputs, ["text", "image"]);
    for (field, value) in [
        ("/id", json!("old")),
        ("/data/model/provider", json!("other/provider")),
        ("/data/model/id", json!("--help")),
        ("/data/model/input", json!(["image"])),
        ("/data/thinkingLevel", json!("invalid effort")),
        ("/data/pendingMessageCount", json!(1)),
        ("/data/messageCount", json!(1)),
        ("/data/sessionId", json!("../../invalid")),
    ] {
        let mut frame = state();
        *frame.pointer_mut(field).unwrap() = value;
        assert!(process::inspect(&frame).is_err(), "{field}");
    }
}

struct Fixture(PathBuf);

impl Drop for Fixture {
    fn drop(&mut self) {
        fs::remove_dir_all(&self.0).unwrap();
    }
}

#[test]
fn a_dispatched_binding_requires_exactly_one_owned_native_history() {
    let tmp = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../build/tmp");
    fs::create_dir_all(&tmp).unwrap();
    let root = tmp
        .canonicalize()
        .unwrap()
        .join(format!("rpi-session-{}", std::process::id()));
    data::create_directory(&root).unwrap();
    let _fixture = Fixture(root.clone());
    let sessions = root.join("rpi-session");
    let open = |prior| session::prepare(&root, &sessions, prior);
    assert!(open(None).is_ok());
    assert!(open(None).is_err());
    assert!(open(Some((ID, false))).unwrap().is_none());
    assert!(open(Some((ID, true))).is_err());
    assert!(open(Some(("../unexpected", false))).is_err());
    let path = sessions.join(format!("test_{ID}.jsonl"));
    let header = json!({"type":"session","version":3,"id":ID,"cwd":root});
    fs::write(&path, format!("{header}\n")).unwrap();
    assert!(open(Some((ID, false))).is_err());
    assert_eq!(open(Some((ID, true))).unwrap(), Some(path.clone()));
    fs::write(sessions.join("extra.jsonl"), b"").unwrap();
    assert!(open(Some((ID, true))).is_err());
    fs::remove_file(sessions.join("extra.jsonl")).unwrap();
    fs::write(&path, b"{}\n").unwrap();
    assert!(open(Some((ID, true))).is_err());
    #[cfg(unix)]
    {
        let outside = root.join("outside");
        fs::rename(&path, &outside).unwrap();
        fs::write(&outside, format!("{header}\n")).unwrap();
        std::os::unix::fs::symlink(&outside, &path).unwrap();
        assert!(open(Some((ID, true))).is_err());
        fs::remove_file(&path).unwrap();
        fs::hard_link(outside, &path).unwrap();
        assert!(open(Some((ID, true))).is_err());
    }
}

pub(super) fn peer() -> (Live, tokio::io::DuplexStream) {
    let (client, server) = duplex(65536);
    let (read, write) = split(client);
    let rpc = process::target("test-local/model-v1.0", "max")
        .unwrap()
        .resume(ID)
        .unwrap();
    (
        Live {
            #[cfg(target_os = "linux")]
            tools: None,
            history: None,
            denied: false,
            selected: None,
            automatic: Default::default(),
            queue: Default::default(),
            sealing: None,
            stats: None,
            window_limit: None,
            maintenance: None,
            seal: false,
            verifying: false,
            prior: None,
            entries: 0,
            previous: vec![],
            staged: None,
            prompt: Zeroizing::default(),
            rpc,
            read: BufReader::new(Box::new(read)),
            write: Box::new(write),
            owner: None,
            partial: Zeroizing::default(),
            remaining: MAX_FRAME,
            native: String::new(),
            file: PathBuf::new(),
            effort: "max".into(),
            accepts_images: false,
            service: process::revision(&state()["data"]["model"]).unwrap(),
            turn: String::new(),
            thinking: Blocks::default(),
            terminal: None,
            outgoing: Zeroizing::default(),
        },
        server,
    )
}

async fn send(peer: &mut tokio::io::DuplexStream, frame: Value) {
    peer.write_all(format!("{frame}\n").as_bytes())
        .await
        .unwrap();
}

#[tokio::test]
async fn split_frames_and_late_abort_ack_require_final_binding_check() {
    for drift in [false, true] {
        timeout(Duration::from_secs(2), verify_interruption(drift))
            .await
            .unwrap();
    }
}

async fn verify_interruption(drift: bool) {
    let (mut live, mut peer) = peer();
    let dir = Path::new("session");
    let mut initial = state();
    initial["data"]["sessionFile"] = json!(dir.join(format!("test_{ID}.jsonl")));
    send(&mut peer, initial.clone()).await;
    send(&mut peer,json!({"type":"response","id":"1-2","command":"get_messages","success":true,"data":{"messages":[]}})).await;
    live.initialize(dir, None, &[]).await.unwrap();
    live.start("synthetic", "turn").await.unwrap();
    assert!(live.start("duplicate", "turn").await.is_err());
    for frame in [
        json!({"type":"response","id":"1-3","command":"prompt","success":true,"data":{"disposition":"started"}}),
        json!({"type":"agent_start"}),
        json!({"type":"turn_start"}),
        json!({"type":"message_start","message":{"role":"assistant","model":"model-v1.0","provider":"test-local"}}),
        json!({"type":"message_update","assistantMessageEvent":{"type":"thinking_delta","delta":"secret"}}),
        json!({"type":"message_update","assistantMessageEvent":{"type":"thinking_start","contentIndex":0,"partial":{"content":[{"type":"thinking","redacted":true}]}}}),
        json!({"type":"message_update","assistantMessageEvent":{"type":"thinking_delta","contentIndex":0,"partial":{"content":[{"type":"thinking","redacted":true}]},"delta":"hidden"}}),
        json!({"type":"message_update","assistantMessageEvent":{"type":"thinking_delta","contentIndex":0,"delta":"hidden"}}),
        json!({"type":"message_update","assistantMessageEvent":{"type":"thinking_end","contentIndex":0}}),
        json!({"type":"message_update","assistantMessageEvent":{"type":"thinking_delta","contentIndex":1,"partial":{"content":[{},{"type":"thinking"}]},"delta":"visible"}}),
    ] {
        send(&mut peer, frame).await;
    }
    assert!(matches!(live.next().await,Ok(Event::Started(id)) if id=="rpi-turn"));
    use crate::domain::display::thinking::Signal;
    assert!(matches!(
        live.next().await,
        Ok(Event::Thinking(Signal::Start))
    ));
    assert!(matches!(
        live.next().await,
        Ok(Event::Thinking(Signal::End))
    ));
    assert!(matches!(live.next().await, Ok(Event::Thinking(Signal::Delta(s))) if s=="visible"));
    peer.write_all(br#"{"type":"message_update","assistantMessageEvent":{"type":"text_delta","#)
        .await
        .unwrap();
    assert!(live.next().now_or_never().is_none());
    peer.write_all(b"\"delta\":\"hello\"}}\n").await.unwrap();
    assert!(matches!(live.next().await,Ok(Event::Text(text)) if text=="hello"));
    assert!(live.interrupt("stale-turn").await.is_err());
    live.interrupt("rpi-turn").await.unwrap();
    assert!(live.interrupt("rpi-turn").await.is_err());
    let msg = json!({"role":"assistant","provider":"test-local","model":"model-v1.0",
        "stopReason":"aborted","content":[{"type":"text","text":"hello"}]});
    for frame in [
        json!({"type":"message_end","message":msg}),
        json!({"type":"turn_end","message":msg,"toolResults":[]}),
        json!({"type":"agent_end","willRetry":false,"messages":[msg]}),
        json!({"type":"agent_settled","aborted":true}),
    ] {
        send(&mut peer, frame).await;
    }
    assert!(live.next().now_or_never().is_none());
    send(
        &mut peer,
        json!({"type":"response","command":"abort","success":true,"id":"1-4"}),
    )
    .await;
    assert!(live.next().now_or_never().is_none());
    initial["id"] = json!("1-5");
    initial["data"]["messageCount"] = json!(3);
    if drift {
        initial["data"]["sessionId"] = json!("wrong");
    }
    send(&mut peer, initial).await;
    if drift {
        assert!(live.next().await.is_err());
    } else {
        assert!(matches!(live.next().await, Ok(Event::Interrupted)));
    }
    assert!(live.start("duplicate", "turn").await.is_err());
    drop(live);
    let mut requests = String::new();
    peer.read_to_string(&mut requests).await.unwrap();
    let commands: Vec<_> = requests
        .lines()
        .map(|line| serde_json::from_str::<Value>(line).unwrap()["type"].clone())
        .collect();
    assert_eq!(
        commands,
        ["get_state", "get_messages", "prompt", "abort", "get_state"]
    );
}

#[test]
fn thinking_visibility_is_bound_to_the_verified_index() {
    use crate::domain::display::thinking::Signal;
    let mut blocks = Blocks::default();
    let start = json!({"assistantMessageEvent":{"type":"thinking_start","contentIndex":0}});
    let delta = json!({"assistantMessageEvent":{"type":"thinking_delta","contentIndex":0,"delta":"example"}});
    let hidden = json!({"assistantMessageEvent":{"type":"thinking_delta","contentIndex":0,"delta":"hidden","partial":{"content":[{"type":"thinking","redacted":true}]}}});
    assert!(blocks.observe(&delta).is_none());
    assert!(matches!(blocks.observe(&start), Some(Signal::Start)));
    assert!(matches!(blocks.observe(&delta), Some(Signal::Delta(_))));
    assert!(blocks.observe(&hidden).is_none());
    assert!(
        blocks
            .observe(&json!({"assistantMessageEvent":{"type":"text_start","contentIndex":1}}))
            .is_none()
    );
    assert!(blocks.observe(&start).is_none());
    assert!(blocks.observe(&delta).is_none());
    assert!(matches!(
        blocks.observe(&json!({"assistantMessageEvent":{"type":"thinking_end","contentIndex":0}})),
        Some(Signal::End)
    ));
    assert!(blocks.observe(&delta).is_none());
}

#[test]
fn discovery_correlates_each_response_and_rechecks_recipient() {
    let mut active = state();
    let selected = &mut active["data"]["model"];
    selected["api"] = json!("local");
    selected["reasoning"] = json!(true);
    selected["thinkingLevelMap"] = json!({"max":"max","minimal":null});
    let mut other = selected.clone();
    other["id"] = json!("other");
    other["input"] = json!(["text"]);
    other["reasoning"] = json!(false);
    let list = json!({"type":"response","id":"1-2","command":"get_available_models","success":true,
        "data":{"models":[other,selected]}});
    let levels = json!({"type":"response","id":"1-3","command":"get_available_thinking_levels","success":true,
        "data":{"levels":["off","low","medium","high","max"]}});
    let responses = |a: &Value, b: &Value, c: &Value| format!("{a}\n{b}\n{c}\n");
    let data = responses(&levels, &list, &active);
    let rows = process::catalog(data.as_bytes()).unwrap();
    assert_eq!(rows.len(), 2);
    assert_eq!(rows[0].id, "test-local/model-v1.0");
    assert_eq!(rows[0].inputs, ["text", "image"]);
    assert_eq!(rows[0].efforts, ["off", "low", "medium", "high", "max"]);
    assert_eq!(rows[1].inputs, ["text"]);
    assert_eq!(rows[1].efforts, ["off"]);
    assert!(rows[0].service_revision.is_some());
    assert_eq!(rows[0].service_revision, rows[1].service_revision);
    active["data"]["model"]["baseUrl"] = json!("changed");
    assert_ne!(
        process::inspect(&active).unwrap().service_revision,
        rows[0].service_revision
    );
    assert!(process::catalog(responses(&active, &list, &list).as_bytes()).is_err());
    let mut wrong = levels.clone();
    wrong["id"] = json!("1-4");
    assert!(process::catalog(responses(&state(), &wrong, &list).as_bytes()).is_err());
}

#[test]
fn rpi_input_checks_the_combined_text_and_encoded_request_before_dispatch() {
    let text = |v: String| Input::Text(Zeroizing::new(v));
    let mut exact = vec![text("a".into()), text("b".repeat(65535))];
    assert!(fits(&Delivery::Message(vec![text("a".repeat(65536))])));
    exact.push(text("c".into()));
    assert!(!fits(&Delivery::Message(exact)));
    assert!(!fits(&Delivery::Message(vec![text("\u{1}".repeat(65536))])));
    let png = Delivery::Message(vec![
        text("display".into()),
        Input::Png(Zeroizing::new(vec![0; 68])),
    ]);
    let (mut live, _) = peer();
    live.rpc.phase = Phase::Ready;
    live.accepts_images = true;
    assert!(live.stage_prompt(&png).is_err());
    assert!(!live.rpc.outstanding());
    live.rpc.coding = true;
    live.accepts_images = false;
    assert!(live.stage_prompt(&png).is_err());
    live.accepts_images = true;
    live.stage_prompt(&png).unwrap();
    assert!(live.staged.is_some());
}

#[test]
fn window_requires_the_verified_session_and_model_capacity() {
    let mut sample = serde_json::json!({"type":"response","id":"window","command":"get_session_stats","success":true,
        "data":{"sessionId":"a","sessionFile":"test","contextUsage":{"tokens":0,"contextWindow":500}}});
    let check =
        |v: &serde_json::Value| super::verified_window(v, "a", std::path::Path::new("test"), 500);
    assert_eq!(check(&sample), Some([0, 500]));
    sample["data"]["sessionId"] = "other".into();
    assert_eq!(check(&sample), None);
    sample["data"]["sessionId"] = "a".into();
    sample["data"]["contextUsage"]["contextWindow"] = 501.into();
    assert_eq!(check(&sample), None);
    sample["data"]["contextUsage"]["contextWindow"] = 500.into();
    sample["data"]["contextUsage"]["tokens"] = 501.into();
    assert_eq!(check(&sample), None);
}

#[tokio::test]
async fn long_coding_summary_uses_history_budget_only_at_agent_end() {
    for (phase, kind, allowed) in [
        (Phase::Streaming, "agent_end", false),
        (Phase::AgentEnd, "message_update", false),
        (Phase::AgentEnd, "agent_end", true),
    ] {
        let (mut live, _) = peer();
        live.seal = true;
        live.rpc.coding = true;
        live.rpc.phase = phase;
        live.remaining = MAX_FRAME * 2;
        let frame = json!({"type":kind,"messages":[{"text":"a".repeat(MAX_FRAME)}]});
        live.read = BufReader::new(Box::new(std::io::Cursor::new(
            format!("{frame}\n").into_bytes(),
        )));
        let result = live.read_wire().await;
        if allowed {
            assert_eq!(result.unwrap(), frame);
            assert!(live.remaining < MAX_FRAME);
        } else {
            assert!(result.is_err());
        }
    }
}
