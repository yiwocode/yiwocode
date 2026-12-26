//! A supervised child lets the live reader observe competing exits and EOF.
use super::*;
use std::process::Command;
use tokio::sync::Semaphore;

const ID: &str = "12345678-1234-4123-8123-123456789abc";

async fn receiver(ending: &str) -> Live {
    static SLOT: Semaphore = Semaphore::const_new(4);
    let mut command = Command::new("/bin/sh");
    let result = serde_json::json!({"event":"result","result":{"conversation_id":ID,"status":"SUCCESS","response":"ok"}});
    let script = format!(
        r#"trap '' INT
printf '%s\n' '{{"event":"step_update","step_update":{{"conversation_id":"{ID}","state":"DONE","step_type":"agent_response","step_index":1,"text_delta":"ok"}}}}'
{ending}"#
    );
    command
        .env_clear()
        .arg("-c")
        .arg(script)
        .arg("receiver")
        .arg(result.to_string())
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null());
    let child = Owned::launch(command, SLOT.acquire().await.unwrap())
        .await
        .unwrap();
    let mut rpc = Agy::local(NonZeroU64::MIN, "owner", "/work").unwrap();
    let init = serde_json::json!({"event":"init","conversation_id":ID,"init":{"cwd":"/work","tools":[],"permission_mode":"request-review"}});
    let step = serde_json::json!({"event":"step_update","step_update":{"conversation_id":ID,"step_index":0,"step_type":"user_input","state":"DONE"}});
    rpc.feed(1, format!("{init}\n").as_bytes()).unwrap();
    let _wire = rpc.prompt("go").unwrap();
    rpc.feed(1, format!("{step}\n").as_bytes()).unwrap();
    assert!(matches!(
        rpc.step_reading().unwrap().content,
        crate::domain::display::Content::Metric { value: 0., .. }
    ));
    let mut live = Live {
        review: Default::default(),
        rpc,
        guard: child.guard,
        input: child.input,
        output: BufReader::new(child.output),
        partial: Zeroizing::default(),
        revision: 1,
        remaining: 4096,
        turn: "current".into(),
        terminal: None,
    };
    assert!(matches!(live.next().await,Ok(Event::Text(text)) if text=="ok"));
    live
}

#[tokio::test]
async fn agy_success_before_late_interrupt_drains_the_owned_process() {
    let mut peer = receiver(r#"printf '%s\n' "$1""#).await;
    timeout(Duration::from_secs(3), async {
        while !peer.guard.exited() {
            tokio::task::yield_now().await;
        }
    })
    .await
    .unwrap();
    assert!(peer.interrupt("other").is_err());
    peer.interrupt("current").unwrap();
    assert!(matches!(peer.next().await, Ok(Event::Completed(None))));
}

#[tokio::test]
async fn agy_interrupt_can_race_success_but_never_proves_a_partial_exit() {
    for (ending, success) in [
        (r#"read line || printf '%s\n' "$1""#, true),
        (r#"read line || printf '%s' "$1""#, false),
        (r#"read line || printf '%s\n' "$1"; exit 1"#, false),
    ] {
        let mut peer = receiver(ending).await;
        peer.interrupt("current").unwrap();
        let outcome = timeout(Duration::from_secs(3), peer.next()).await.unwrap();
        if success {
            assert!(matches!(outcome, Ok(Event::Completed(None))))
        } else {
            assert!(outcome.is_err())
        }
    }
}

#[tokio::test]
async fn agy_step_is_a_live_binding_reading_and_clears_at_exit() {
    use crate::domain::display::{Content, Measurement, Scope};
    let mut peer = receiver(r#"read line || printf '%s\n' "$1""#).await;
    assert_eq!(peer.reading().0, 2);
    let item = peer.reading().1.unwrap();
    assert_eq!(item.key, "ext.agy.step_index");
    assert!(matches!(
        item.content,
        Content::Metric {
            value: 1.,
            scope: Scope::Binding,
            source: Measurement::Native,
            ..
        }
    ));
    peer.input.take();
    assert!(matches!(peer.next().await, Ok(Event::Completed(None))));
    assert!(peer.reading().1.is_none());
}
