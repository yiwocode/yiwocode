//! Synthetic RPi 0.1.11 transcripts. No child processes or credentials.
use super::*;
use crate::{Rpi, RpiError, StreamEvent::*, display::TurnMeter};

fn respond(rpc: &mut Rpi, request: &[u8], data: Value) -> Result<Vec<StreamEvent>, RpiError> {
    let req: Value = serde_json::from_slice(request)?;
    let response =
        json!({"type":"response","command":req["type"],"id":req["id"],"success":true,"data":data});
    rpc.feed(7, format!("{response}\n").as_bytes())
}

fn state(model: &str) -> Value {
    json!({"model":{"provider":"node","id":model},"sessionId":"native-history",
           "isStreaming":false,"pendingMessageCount":0,"isCompacting":false})
}

fn start(model: &str) -> (Rpi, Vec<StreamEvent>) {
    let mut rpc = Rpi::new(7.try_into().unwrap(), "node", model)
        .unwrap()
        .resume("native-history")
        .unwrap();
    let request = rpc.probe().unwrap();
    respond(&mut rpc, &request, state(model)).unwrap();
    assert!(rpc.native_id() == Some("native-history"));
    let request = rpc.history().unwrap();
    respond(&mut rpc, &request, json!({"messages":[{"role":"user"}]})).unwrap();
    assert_eq!(rpc.history_count(), Some(1));
    let request = rpc.prompt("synthetic").unwrap();
    respond(&mut rpc, &request, json!({"disposition":"started"})).unwrap();
    let mut events = vec![];
    for frame in [
        json!({"type":"agent_start"}),
        json!({"type":"turn_start"}),
        json!({"type":"message_start","message":{"role":"assistant","model":model,"provider":"node"}}),
        json!({"type":"message_update","assistantMessageEvent":{"type":"text_delta","delta":"ok"}}),
    ] {
        events.extend(rpc.feed(7, format!("{frame}\n").as_bytes()).unwrap());
    }
    assert!(events == [TurnStarted, MessageStarted, Text("ok".into())]);
    (rpc, events)
}

fn finish(model: &str, usage: Value, aborted: bool) -> Vec<u8> {
    let mut msg = json!({"role":"assistant","model":model,"provider":"node",
        "content":[{"type":"text","text":"ok"}],"stopReason":if aborted {"aborted"}else{"stop"}});
    if !usage.is_null() {
        msg["usage"] = usage;
    }
    [
        json!({"type":"message_end","message":msg}),
        json!({"type":"turn_end","message":msg,"toolResults":[]}),
        json!({"type":"agent_end","messages":[msg],"willRetry":false}),
        json!({"type":"agent_settled","aborted":aborted}),
    ]
    .into_iter()
    .flat_map(|frame| format!("{frame}\n").into_bytes())
    .collect()
}

#[test]
fn rpi_mapping() {
    for (case, model, usage, abort) in [
        (
            "rpi-0.1.11-full",
            "model-a",
            json!({"input":0,"output":7}),
            false,
        ),
        ("rpi-0.1.11-reduced", "model-b", Value::Null, true),
    ] {
        let (mut rpc, mut events) = start(model);
        if abort {
            let request = rpc.interrupt().unwrap();
            respond(&mut rpc, &request, Value::Null).unwrap();
        }
        events.extend(rpc.feed(7, &finish(model, usage, abort)).unwrap());
        assert!(rpc.take_usage().is_none());
        let request = rpc.probe().unwrap();
        respond(&mut rpc, &request, state(model)).unwrap();
        let offer = rpc.capabilities();
        let mut meter = TurnMeter::dispatch("turn_1", 0).unwrap();
        if let Some(report) = rpc.take_usage() {
            assert!(meter.report(1, report, None).unwrap());
        }
        assert!(rpc.take_usage().is_none());
        compare(case, offer, &events, &meter.items());
    }
}

#[test]
fn rpi_mapping_rejects_stale_evidence() {
    for failure in ["generation", "drift", "trailing", "duplicate"] {
        let (mut rpc, mut events) = start("model-a");
        let mut batch = finish("model-a", json!({"output":7}), false);
        match failure {
            "drift" => {
                // Like the probe coordinator, retain the message event but
                // withhold the terminal turn until identity is verified.
                let mut pending = rpc.feed(7, &batch).unwrap();
                assert!(pending.pop() == Some(TurnCompleted));
                events.extend(pending);
                let request = rpc.probe().unwrap();
                assert!(matches!(
                    respond(&mut rpc, &request, state("model-b")),
                    Err(RpiError::Model)
                ));
            }
            "generation" => assert!(matches!(rpc.feed(6, &batch), Err(RpiError::State))),
            "duplicate" => {
                batch.extend(b"{\"type\":\"ignored\",\"type\":\"ignored\"}\n");
                assert!(matches!(rpc.feed(7, &batch), Err(RpiError::Frame(_))));
            }
            _ => {
                batch.extend(b"{}\n");
                assert!(matches!(rpc.feed(7, &batch), Err(RpiError::Protocol)));
            }
        }
        assert!(rpc.take_usage().is_none() && !rpc.ready());
        assert!(rpc.prompt("no retry").is_err());
        let case = if failure == "drift" {
            "rpi-0.1.11-drift"
        } else {
            "rpi-0.1.11-fenced"
        };
        compare(case, rpc.capabilities(), &events, &[]);
    }
}

#[test]
fn rpi_mapping_drops_conflicting_and_stale_counters() {
    let (mut rpc, _) = start("model-a");
    let stream = finish("model-a", json!({"input":0,"output":7}), false);
    let changed = String::from_utf8(stream)
        .unwrap()
        .replacen("\"output\":7", "\"output\":8", 1);
    rpc.feed(7, changed.as_bytes()).unwrap();
    let request = rpc.probe().unwrap();
    respond(&mut rpc, &request, state("model-a")).unwrap();
    let report = rpc.take_usage().unwrap();
    assert!(report.output.is_none() && report.input.unwrap().tokens == 0);
    rpc.prompt("next").unwrap();
    assert!(rpc.take_usage().is_none());
    let (mut rpc, _) = start("model-a");
    rpc.feed(7, &finish("model-a", json!({"output":7}), false))
        .unwrap();
    let request = rpc.probe().unwrap();
    respond(&mut rpc, &request, state("model-a")).unwrap();
    rpc.prompt("next").unwrap();
    assert!(rpc.take_usage().is_none());
}
