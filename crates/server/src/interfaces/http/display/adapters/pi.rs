//! Pi 1.10.0 ordered RPC, including native queue observations. No peer process.
use super::*;
use crate::{
    Pi, PiDisposition, PiError, PiEvent, PiReply, PiRoute,
    display::{
        Category, ContextAccess, ContextReading, ContextUpdate, ContextView, Count, Measurement,
    },
};

fn new() -> Pi {
    let mut pi = Pi::new(7.try_into().unwrap());
    assert!(matches!(
        pi.prompt("blocked", PiRoute::FollowUp),
        Err(PiError::Unsupported)
    ));
    pi.prompt("synthetic", PiRoute::Direct).unwrap();
    pi
}

fn feed(pi: &mut Pi, frame: Value) -> Result<Vec<PiEvent>, PiError> {
    pi.feed(7, format!("{frame}\n").as_bytes())
}

fn receipt(disposition: &str) -> Value {
    json!({"id":"7-1","type":"response","command":"prompt","success":true,"data":{"disposition":disposition}})
}

fn queue() -> Value {
    json!({"type":"queue_update","steering":[],"followUp":["private","private"]})
}

fn ask(pi: &mut Pi) {
    let mut events = feed(
        pi,
        json!({"type":"extension_ui_request","id":"choice","method":"confirm","title":"Proceed?"}),
    )
    .unwrap();
    let [PiEvent::Dialog(dialog)] = events.as_mut_slice() else {
        panic!("missing dialog")
    };
    let bytes = pi.answer(dialog, PiReply::Confirm(false)).unwrap();
    let reply: Value = serde_json::from_slice(&bytes).unwrap();
    assert!(
        reply["id"] == "choice"
            && reply["type"] == "extension_ui_response"
            && reply["confirmed"] == false
    );
    assert!(pi.answer(dialog, PiReply::Confirm(true)).is_err());
}

#[test]
fn pi_mapping_native_ownership() {
    let mut pi = new();
    ask(&mut pi);
    assert!(pi.queue_metrics().is_none());
    feed(&mut pi, queue()).unwrap();
    let ack = receipt("queued");
    let events = feed(&mut pi, ack.clone()).unwrap();
    assert!(matches!(
        events.as_slice(),
        [PiEvent::Accepted(PiDisposition::Queued)]
    ));
    for _ in 0..2 {
        compare(
            "pi-1.10.0-queued",
            pi.capabilities(),
            &[],
            &pi.queue_metrics().unwrap(),
        );
        assert!(feed(&mut pi, queue()).unwrap().is_empty());
    }
    assert!(pi.prompt("duplicate", PiRoute::Direct).is_err());
    assert!(feed(&mut pi, ack).is_err());
    assert!(pi.queue_metrics().is_none());
    compare("pi-1.10.0-closed", pi.capabilities(), &[], &[]);
}

fn widget(id: &str) -> Value {
    json!({"type":"extension_ui_request","method":"setWidget","id":id,"widgetKey":"private-key"})
}

#[test]
fn pi_mapping_compression_and_clear() {
    let mut pi = new();
    let mut view = ContextView::default();
    let access = || ContextAccess {
        used: true,
        state: true,
        parts: &[Category::Tools],
        ..Default::default()
    };
    let measured = Count {
        tokens: 8,
        source: Measurement::Estimated,
    };
    let old = || {
        ContextUpdate::Reading(ContextReading {
            used: Some(measured),
            limit: None,
            aligned: false,
            complete_partition: false,
            parts: &[],
        })
    };
    view.apply(
        1,
        ContextUpdate::Reading(ContextReading {
            used: Some(measured),
            limit: None,
            aligned: false,
            complete_partition: false,
            parts: &[(Category::Tools, measured)],
        }),
        access(),
    )
    .unwrap();
    assert!(view.items().iter().any(|i| i.key == "context.part.tools"));
    feed(&mut pi, widget("clear")).unwrap();
    let mut newer = widget("new");
    newer["widgetLines"] = json!(["Latest"]);
    feed(&mut pi, newer).unwrap();
    feed(&mut pi, widget("clear")).unwrap();
    assert_eq!(pi.extensions().unwrap().serial, 2);
    feed(&mut pi, queue()).unwrap();
    let mut fields = pi.queue_metrics().unwrap().to_vec();
    fields.extend_from_slice(pi.extensions().unwrap().items);
    assert!(
        feed(
            &mut pi,
            json!({"type":"compaction_start","reason":"threshold"})
        )
        .unwrap()
        .is_empty()
    );
    view.apply(2, pi.take_context_update().unwrap(), access())
        .unwrap();
    let mut progress = fields.clone();
    progress.extend_from_slice(view.items());
    compare("pi-1.10.0-compressing", pi.capabilities(), &[], &progress);
    let end = json!({"type":"compaction_end","reason":"threshold","aborted":false,"willRetry":false,
        "result":{"summary":"private","firstKeptEntryId":"entry","tokensBefore":8}});
    assert!(feed(&mut pi, end).unwrap().is_empty());
    view.apply(3, pi.take_context_update().unwrap(), access())
        .unwrap();
    assert!(pi.take_context_update().is_none());
    assert!(!view.apply(1, old(), access()).unwrap());
    assert!(view.items().is_empty());
    assert!(matches!(
        feed(&mut pi, receipt("started")).unwrap().as_slice(),
        [PiEvent::Accepted(PiDisposition::Started)]
    ));
    feed(&mut pi, json!({"type":"agent_start"})).unwrap();
    let mut events = feed(&mut pi, json!({"type":"turn_start"})).unwrap();
    let Some(PiEvent::Stream(start)) = events.pop() else {
        panic!("missing start")
    };
    ask(&mut pi);
    fields = pi.queue_metrics().unwrap().to_vec();
    fields.extend_from_slice(pi.extensions().unwrap().items);
    compare("pi-1.10.0-full", pi.capabilities(), &[start], &fields);
    assert!(
        pi.feed(6, format!("{}\n", widget("late")).as_bytes())
            .is_err()
    );
    assert!(pi.extensions().is_none() && pi.queue_metrics().is_none());
}

#[test]
fn pi_mapping_absent_and_invalid() {
    let mut pi = new();
    feed(&mut pi, receipt("started")).unwrap();
    compare("pi-1.10.0-reduced", pi.capabilities(), &[], &[]);
    assert!(pi.queue_metrics().is_none() && pi.extensions().is_none());
    assert!(
        feed(
            &mut pi,
            json!({"type":"compaction_start","reason":"threshold"})
        )
        .is_err()
    );
    for invalid in [
        receipt("started"),
        json!({"type":"queue_update","steering":[1],"followUp":[]}),
        json!({"type":"compaction_end","reason":"threshold","aborted":false,"willRetry":false}),
        json!({"type":"compaction_end","reason":"manual","aborted":true,"willRetry":false}),
        json!({"type":"compaction_end","reason":"threshold","result":{},"aborted":true,"willRetry":false}),
        json!({"type":"compaction_start","reason":"other"}),
        json!({"type":"compaction_start","reason":"threshold"}),
        json!({"type":"compaction_end","reason":"threshold","aborted":false,"willRetry":true}),
        json!({"type":"agent_start"}),
    ] {
        let mut pi = new();
        feed(&mut pi, queue()).unwrap();
        feed(
            &mut pi,
            json!({"type":"compaction_start","reason":"threshold"}),
        )
        .unwrap();
        assert!(feed(&mut pi, invalid).is_err());
        assert!(pi.queue_metrics().is_none() && pi.take_context_update().is_none());
    }
}

#[test]
fn pi_mapping_coalesces_invalidation_without_settlement() {
    for end in [
        json!({"type":"compaction_end","reason":"manual","aborted":true,"willRetry":false}),
        json!({"type":"compaction_end","reason":"manual","aborted":false,"willRetry":false,"errorMessage":"private"}),
    ] {
        let mut pi = new();
        let start = json!({"type":"compaction_start","reason":"manual"});
        assert!(
            pi.feed(7, format!("{start}\n{end}\n").as_bytes())
                .unwrap()
                .is_empty()
        );
        assert!(matches!(
            pi.take_context_update(),
            Some(ContextUpdate::Unavailable)
        ));
        assert!(pi.take_context_update().is_none());
        feed(&mut pi, start).unwrap();
        assert!(pi.abort().is_err());
        pi.close();
        assert!(pi.take_context_update().is_none());
    }
}

#[test]
fn pi_mapping_after_agent_end() {
    let mut pi = new();
    let message = json!({"role":"assistant","provider":"peer","model":"sample","stopReason":"stop","content":[]});
    let mut events = vec![];
    for frame in [
        receipt("started"),
        json!({"type":"agent_start"}),
        json!({"type":"turn_start"}),
        json!({"type":"message_start","message":{"role":"assistant","provider":"peer","model":"sample"}}),
        json!({"type":"message_end","message":message}),
        json!({"type":"turn_end","message":message,"toolResults":[]}),
        json!({"type":"agent_end","messages":[message],"willRetry":false}),
    ] {
        for e in feed(&mut pi, frame).unwrap() {
            if let PiEvent::Stream(s) = e {
                events.push(s)
            }
        }
    }
    compare("pi-1.10.0-settling", pi.capabilities(), &events, &[]);
    let start = json!({"type":"compaction_start","reason":"threshold"});
    let end = json!({"type":"compaction_end","reason":"threshold","aborted":false,"willRetry":false,
        "result":{"summary":"private","firstKeptEntryId":"entry","tokensBefore":8}});
    assert!(feed(&mut pi, start).unwrap().is_empty());
    assert!(matches!(
        pi.take_context_update(),
        Some(ContextUpdate::Compressing)
    ));
    assert!(feed(&mut pi, end).unwrap().is_empty());
    assert!(matches!(
        pi.take_context_update(),
        Some(ContextUpdate::Unavailable)
    ));
    compare("pi-1.10.0-settling", pi.capabilities(), &events, &[]);
    let settled = json!({"type":"agent_settled","aborted":false});
    assert!(matches!(
        feed(&mut pi, settled.clone()).unwrap().as_slice(),
        [PiEvent::Stream(StreamEvent::TurnCompleted)]
    ));
    assert!(feed(&mut pi, settled).is_err());
}
