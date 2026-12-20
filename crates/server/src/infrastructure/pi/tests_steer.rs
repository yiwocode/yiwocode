//! A serialized Pi peer with a single live native run. The fixture records
//! only steer frames delivered while that run is active.
use super::*;
use serde_json::json;

fn record(pi: &mut Pi, v: Value) -> Result<Vec<PiEvent>> {
    pi.feed(7, format!("{v}\n").as_bytes())
}

fn active(enabled: bool) -> Pi {
    let generation = NonZeroU64::new(7).unwrap();
    let mut pi = if enabled {
        Pi::with_steering(generation)
    } else {
        Pi::new(generation)
    };
    assert!(pi.steer_target().is_err());
    pi.prompt("synthetic", Route::Direct).unwrap();
    for frame in [
        json!({"type":"response","command":"prompt","id":"7-1","success":true,"data":{"disposition":"started"}}),
        json!({"type":"agent_start"}),
        json!({"type":"turn_start"}),
    ] {
        record(&mut pi, frame).unwrap();
    }
    assistant(&mut pi);
    pi
}

fn assistant(pi: &mut Pi) {
    record(pi,json!({"type":"message_start","message":{"role":"assistant","model":"fixture","provider":"local"}})).unwrap();
}

fn ending(pi: &mut Pi) -> Value {
    let msg = json!({"role":"assistant","model":"fixture","provider":"local","content":[],"stopReason":"stop"});
    record(pi, json!({"type":"message_end","message":msg})).unwrap();
    record(
        pi,
        json!({"type":"turn_end","message":msg,"toolResults":[]}),
    )
    .unwrap();
    msg
}

fn finish(pi: &mut Pi) {
    let msg = ending(pi);
    record(
        pi,
        json!({"type":"agent_end","messages":[msg],"willRetry":false}),
    )
    .unwrap();
    assert!(matches!(
        record(pi, json!({"type":"agent_settled","aborted":false}))
            .unwrap()
            .as_slice(),
        [PiEvent::Stream(StreamEvent::TurnCompleted)]
    ));
}

fn response() -> Value {
    json!({"type":"response","command":"steer","id":"7-steer-1","success":true,"data":{"disposition":"queued"}})
}

#[test]
fn steer_is_bound_to_a_live_capable_run() {
    let mut pi = active(true);
    let target = pi.steer_target().unwrap();
    let rival = pi.steer_target().unwrap();
    let mut unsupported = active(false);
    let mut unrelated = active(true);
    assert!(matches!(
        unsupported.steer_target(),
        Err(PiError::Unsupported)
    ));
    let mut calls = 0;
    let mut receive = |line: &[u8]| {
        calls += 1;
        assert_eq!(
            serde_json::from_slice::<Value>(line).unwrap(),
            json!({"type":"steer","id":"7-steer-1","message":"focus"})
        );
        Ok(())
    };
    for peer in [&mut unsupported, &mut unrelated] {
        assert!(peer.steer(&target, "focus", &mut receive).is_err());
    }
    for text in ["", "  /command", " "] {
        assert!(pi.steer(&target, text, &mut receive).is_err());
    }
    pi.steer(&target, "focus", &mut receive).unwrap();
    assert!(pi.steer(&rival, "focus", &mut receive).is_err());
    assert!(matches!(
        record(&mut pi, response()).unwrap().as_slice(),
        [PiEvent::Steer(SteerResult::Queued)]
    ));
    ending(&mut pi);
    // Another inference step in this same agent run is not a new platform turn.
    assert!(
        record(&mut pi, json!({"type":"turn_start"}))
            .unwrap()
            .is_empty()
    );
    for kind in ["message_start", "message_end"] {
        record(&mut pi,json!({"type":kind,"message":{"role":"user","content":[{"type":"text","text":"focus"}]}})).unwrap();
    }
    assistant(&mut pi);
    assert!(pi.steer(&target, "focus", &mut receive).is_err());
    let stale = pi.steer_target().unwrap();
    finish(&mut pi);
    assert!(pi.steer(&stale, "focus", &mut receive).is_err());
    assert_eq!(calls, 1);
}

#[test]
fn steer_cannot_fall_back_to_a_fresh_prompt() {
    let mut idle = Pi::new(NonZeroU64::MIN);
    assert!(matches!(
        idle.prompt("focus", Route::Steer),
        Err(PiError::Unsupported)
    ));
    let mut pi = active(true);
    let target = pi.steer_target().unwrap();
    pi.abort().unwrap();
    assert!(
        pi.steer(&target, "focus", |_| panic!("late write"))
            .is_err()
    );
    let mut pi = active(true);
    let target = pi.steer_target().unwrap();
    pi.feed(7, b"{").unwrap();
    assert!(
        pi.steer(&target, "focus", |_| panic!("partial record"))
            .is_err()
    );
}

#[test]
fn steer_ambiguity_invalidates_the_adapter() {
    let mut pi = active(true);
    let target = pi.steer_target().unwrap();
    let error = pi
        .steer(&target, "private", |_| {
            Err(std::io::Error::other("private"))
        })
        .unwrap_err();
    assert!(!format!("{error:?} {error}").contains("private"));
    assert!(
        pi.steer(&target, "private", |_| panic!("duplicate"))
            .is_err()
    );
    for invalid in [
        json!({"id":"7-1"}),
        json!({"command":"prompt"}),
        json!({"data":{"disposition":"started"}}),
        json!({"error":"private"}),
    ] {
        let mut pi = active(true);
        let target = pi.steer_target().unwrap();
        pi.steer(&target, "focus", |_| Ok(())).unwrap();
        let mut ack = response();
        ack.as_object_mut()
            .unwrap()
            .extend(invalid.as_object().unwrap().clone());
        assert!(record(&mut pi, ack).is_err());
        assert!(pi.steer_target().is_err());
    }
}

#[test]
fn steer_receipt_never_settles_or_repeats_the_main_turn() {
    for (ack, expected) in [
        (
            json!({"type":"response","id":"7-steer-1","command":"steer","success":false,"error":"private"}),
            SteerResult::Rejected,
        ),
        (
            json!({"type":"response","id":"7-steer-1","command":"steer","success":true,"data":{"disposition":"handled"}}),
            SteerResult::Handled,
        ),
    ] {
        let mut pi = active(true);
        let target = pi.steer_target().unwrap();
        pi.steer(&target, "focus", |_| Ok(())).unwrap();
        assert!(
            matches!(record(&mut pi,ack).unwrap().as_slice(),[PiEvent::Steer(result)] if *result==expected)
        );
        assert!(pi.steer(&target, "focus", |_| panic!("duplicate")).is_err());
        finish(&mut pi);
    }
    let mut pi = active(true);
    let target = pi.steer_target().unwrap();
    pi.steer(&target, "focus", |_| Ok(())).unwrap();
    record(&mut pi, response()).unwrap();
    assert!(record(&mut pi, response()).is_err());
    let mut pi = active(true);
    let target = pi.steer_target().unwrap();
    pi.steer(&target, "focus", |_| Ok(())).unwrap();
    let msg = ending(&mut pi);
    assert!(
        record(
            &mut pi,
            json!({"type":"agent_end","messages":[msg],"willRetry":false})
        )
        .is_err()
    );
    assert!(record(&mut pi, response()).is_err());
}

#[test]
fn steer_continuation_preserves_provider_identity() {
    let mut pi = active(true);
    let target = pi.steer_target().unwrap();
    pi.steer(&target, "focus", |_| Ok(())).unwrap();
    record(&mut pi, response()).unwrap();
    ending(&mut pi);
    record(&mut pi, json!({"type":"turn_start"})).unwrap();
    assert!(record(&mut pi,json!({"type":"message_start","message":{"role":"assistant","provider":"other","model":"fixture"}})).is_err());
}

#[test]
fn steering_cannot_reset_the_visible_output_limit() {
    let mut pi = active(true);
    let target = pi.steer_target().unwrap();
    pi.steer(&target, "focus", |_| Ok(())).unwrap();
    record(&mut pi, response()).unwrap();
    let delta = |text: &str| json!({"type":"message_update","assistantMessageEvent":{"type":"text_delta","delta":text}});
    let text = "x".repeat(MAX_TEXT - 2);
    record(&mut pi, delta(&text)).unwrap();
    let msg = json!({"role":"assistant","provider":"local","model":"fixture","content":[{"type":"text","text":text}],"stopReason":"stop"});
    record(&mut pi, json!({"type":"message_end","message":msg})).unwrap();
    record(
        &mut pi,
        json!({"type":"turn_end","message":msg,"toolResults":[]}),
    )
    .unwrap();
    record(&mut pi, json!({"type":"turn_start"})).unwrap();
    assistant(&mut pi);
    record(&mut pi, delta("é")).unwrap();
    assert!(matches!(record(&mut pi, delta("!")), Err(PiError::Limit)));
    assert!(pi.steer_target().is_err());
}
