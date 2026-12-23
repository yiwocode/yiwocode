use serde_json::{Value, json};
use yiwocode_protocol::events::{Progress, Replay, ReplayError, Stream};

const SOURCE: Stream<'static> = Stream {
    server_id: "srv_1",
    session_id: "ses_1",
    epoch: "e_1",
};

fn fixtures() -> Value {
    serde_json::from_str(include_str!("fixtures/events-v1.json")).unwrap()
}
fn bytes(value: &Value) -> Vec<u8> {
    serde_json::to_vec(value).unwrap()
}
fn start() -> Replay {
    Replay::from_snapshot(1, SOURCE, &bytes(&fixtures()["snapshot"]), 4096).unwrap()
}

#[test]
fn only_contiguous_events_change_state() {
    let mut replay = start();
    let events = &fixtures()["page"]["items"];
    let check = |r: &Replay, through, high, text: &str| {
        let state = r.snapshot();
        assert_eq!((state.through_seq, r.high_seq()), (through, high));
        assert_eq!(state.revision, if through == 47 { 6 } else { 5 });
        assert_eq!(state.active_turn.is_some(), through < 47);
        assert_eq!(state.open_items.len(), usize::from(through < 46));
        let item = if through < 46 {
            &state.open_items[0]
        } else {
            &state.recent_items[0]
        };
        assert!(item.text == text, "unexpected message projection");
        let origin = item.attribution.as_ref().unwrap();
        assert!(origin.actor.as_ref().unwrap().actor_id.as_str() == "member_a");
        assert!(origin.execution.as_ref().unwrap().binding_id.as_str() == "b_1");
    };
    check(&replay, 44, 44, "");
    assert_eq!(replay.apply(1, &bytes(&events[0])), Ok(Progress::Applied));
    check(&replay, 45, 45, "Review complete.");
    assert_eq!(replay.apply(1, &bytes(&events[0])), Ok(Progress::Duplicate));
    check(&replay, 45, 45, "Review complete.");
    assert_eq!(replay.apply(1, &bytes(&events[2])), Err(ReplayError::Gap));
    check(&replay, 45, 47, "Review complete.");
    assert_eq!(replay.apply(1, &bytes(&events[1])), Ok(Progress::Applied));
    check(&replay, 46, 47, "Review complete.");
    assert_eq!(replay.apply(1, &bytes(&events[2])), Ok(Progress::Applied));
    check(&replay, 47, 47, "Review complete.");
    let mut bad = events[0].clone();
    bad["seq"] = json!(48);
    bad["payload"] = json!({});
    assert_eq!(replay.apply(1, &bytes(&bad)), Err(ReplayError::Invalid));
    check(&replay, 47, 47, "Review complete.");
}

#[test]
fn page_watermarks_are_never_resume_cursors() {
    let mut replay = start();
    let mut page = fixtures()["page"].clone();
    page["highSeq"] = json!(50);
    replay.apply_page(1, 44, 3, &bytes(&page)).unwrap();
    replay.apply_page(1, 44, 3, &bytes(&page)).unwrap();
    assert_eq!((replay.snapshot().through_seq, replay.high_seq()), (47, 50));
    assert!(replay.snapshot().recent_items[0].text == "Review complete.");
    page["items"] = json!([]);
    assert!(replay.apply_page(1, 47, 3, &bytes(&page)).is_err());
    page["highSeq"] = json!(47);
    assert!(replay.apply_page(1, 47, 3, &bytes(&page)).is_ok());
    for key in ["serverId", "epoch", "sessionId"] {
        let mut other = page.clone();
        other[key] = json!("other");
        assert_eq!(
            replay.apply_page(1, 47, 3, &bytes(&other)),
            Err(ReplayError::StreamChanged)
        );
    }
    assert_eq!(replay.snapshot().through_seq, 47);
}

#[test]
fn malformed_pages_do_not_partially_apply() {
    let page = &fixtures()["page"];
    let mut replay = start();
    for (pointer, value) in [
        ("/items/1/seq", json!(47)),
        ("/items/1/sessionId", json!("other")),
        ("/items/2/payload/revision", json!(1.5)),
        ("/throughSeq", json!(46)),
        ("/highSeq", json!(46)),
        ("/highSeq", json!(9007199254740992_u64)),
    ] {
        let mut bad = page.clone();
        *bad.pointer_mut(pointer).unwrap() = value;
        assert!(replay.apply_page(1, 44, 3, &bytes(&bad)).is_err());
    }
    assert!(replay.apply_page(1, 44, 2, &bytes(page)).is_err());
    assert!(replay.apply_page(1, 45, 3, &bytes(page)).is_err());
    assert_eq!(replay.snapshot().through_seq, 44);
    assert!(replay.snapshot().open_items[0].text.is_empty());
}

#[test]
fn historical_groups_are_independent_of_the_current_binding() {
    let corpus = fixtures();
    let mut snapshot = corpus["history"].clone();
    let replay = Replay::from_snapshot(1, SOURCE, &bytes(&snapshot), 4096).unwrap();
    let state = replay.snapshot();
    assert!(state.binding.binding_id.as_str() == "b_2");
    for (item, member, binding, profile, revision) in [
        (&state.recent_items[0], "member_a", "b_1", "p_1", 2),
        (&state.recent_items[1], "member_b", "b_2", "p_2", 3),
    ] {
        let origin = item.attribution.as_ref().unwrap();
        let execution = origin.execution.as_ref().unwrap();
        assert!(origin.actor.as_ref().unwrap().actor_id.as_str() == member);
        assert!(
            execution.binding_id.as_str() == binding && execution.profile_id.as_str() == profile
        );
        assert_eq!(execution.profile_revision, revision);
    }
    snapshot["recentItems"][0] = corpus["limitedItem"].clone();
    snapshot["recentItems"][1]
        .as_object_mut()
        .unwrap()
        .remove("attribution");
    let limited = Replay::from_snapshot(1, SOURCE, &bytes(&snapshot), 4096).unwrap();
    let items = &limited.snapshot().recent_items;
    assert!(items[0].attribution.as_ref().unwrap().execution.is_none());
    assert!(items[1].attribution.is_none());
    let mut earlier = corpus["snapshot"].clone();
    earlier["throughSeq"] = json!(43);
    earlier["openItems"] = json!([]);
    let mut limited = Replay::from_snapshot(1, SOURCE, &bytes(&earlier), 4096).unwrap();
    limited.apply(1, &bytes(&corpus["limitedEvent"])).unwrap();
    assert!(
        limited.snapshot().open_items[0]
            .attribution
            .as_ref()
            .unwrap()
            .execution
            .is_none()
    );
}

#[test]
fn snapshot_requires_identity_and_complete_authorized_groups() {
    let snapshot = &fixtures()["snapshot"];
    let decode = |v: &Value| Replay::from_snapshot(1, SOURCE, &bytes(v), 4096);
    for field in snapshot.as_object().unwrap().keys() {
        let mut bad = snapshot.clone();
        bad.as_object_mut().unwrap().remove(field);
        assert!(decode(&bad).is_err(), "missing required field {field}");
    }
    for (pointer, value) in [
        ("/throughSeq", json!(-1)),
        ("/revision", json!(1.0)),
        ("/epoch", json!("other")),
        ("/openItems/0/attribution", json!({})),
        ("/activeTurn/attribution", json!(null)),
        (
            "/activeTurn/attribution/actor",
            json!({"actorId":"a","clientKind":0}),
        ),
        (
            "/activeTurn/attribution/execution/profileRevision",
            json!(9007199254740992_u64),
        ),
        ("/recentItems", json!([snapshot["openItems"][0]])),
        (
            "/approvals",
            json!([{"approvalId":"a","turnId":"t","canRespond":false,"options":["x"]}]),
        ),
        (
            "/approvals",
            json!([{"approvalId":"a","turnId":"t","canRespond":true}]),
        ),
    ] {
        let mut bad = snapshot.clone();
        *bad.pointer_mut(pointer).unwrap() = value;
        assert!(decode(&bad).is_err(), "invalid snapshot field {pointer}");
    }
    assert!(Replay::from_snapshot(2, SOURCE, &bytes(snapshot), 4096).is_err());
}

#[test]
fn reject_private_fields_bad_frames_and_missing_targets() {
    let delta = &fixtures()["page"]["items"][0];
    let mut replay = start();
    for path in [
        "",
        "/payload",
        "/attribution",
        "/attribution/actor",
        "/attribution/execution",
    ] {
        let mut bad = delta.clone();
        bad.pointer_mut(path).unwrap()["accessToken"] = json!("private-marker");
        let err = replay.apply(1, &bytes(&bad)).unwrap_err();
        assert!(
            !format!("{err} {err:?}").contains("private-marker"),
            "unsafe diagnostic"
        );
    }
    for (pointer, value) in [
        ("/version", json!(2)),
        ("/seq", json!(0)),
        ("/seq", json!(45.0)),
        ("/seq", json!(9007199254740992_u64)),
        ("/timestamp", json!("bad")),
        ("/sessionId", json!("other")),
        ("/itemId", json!("other")),
        ("/turnId", json!("other")),
        ("/type", json!("future.control")),
        ("/payload/text", json!("")),
        ("/payload", json!(["x"])),
        ("/attribution/actor/actorId", json!("member_b")),
    ] {
        let mut bad = delta.clone();
        *bad.pointer_mut(pointer).unwrap() = value;
        assert!(
            replay.apply(1, &bytes(&bad)).is_err(),
            "invalid event field {pointer}"
        );
    }
    let repeated = serde_json::to_string(delta)
        .unwrap()
        .replacen('{', r#"{"seq":45,"#, 1);
    assert!(replay.apply(1, repeated.as_bytes()).is_err());
    assert_eq!(replay.apply(2, &bytes(delta)), Err(ReplayError::Version));
    assert_eq!(replay.snapshot().through_seq, 44);
    assert!(replay.snapshot().open_items[0].text.is_empty());
    let mut limited = Replay::from_snapshot(1, SOURCE, &bytes(&fixtures()["snapshot"]), 1).unwrap();
    assert_eq!(
        limited.apply(1, &bytes(delta)),
        Err(ReplayError::SnapshotRequired)
    );
    assert_eq!(limited.snapshot().through_seq, 44);
}

#[test]
fn redacted_events_only_advance_the_sequence() {
    let mut replay = start();
    let redacted = json!({"version":1,"kind":"event","type":"event.redacted","sessionId":"ses_1",
        "timestamp":"2026-12-18T09:00:03Z","seq":45,"payload":{}});
    let mut bad = redacted.clone();
    bad["requestId"] = json!("private-marker");
    assert!(replay.apply(1, &bytes(&bad)).is_err());
    assert_eq!(replay.apply(1, &bytes(&redacted)), Ok(Progress::Applied));
    assert!(replay.snapshot().open_items[0].text.is_empty());
    assert_eq!(
        (replay.snapshot().through_seq, replay.snapshot().revision),
        (45, 5)
    );
}

#[test]
fn a_validated_page_ahead_of_the_cursor_reports_the_gap_and_watermark() {
    let mut replay = start();
    let mut page = fixtures()["page"].clone();
    replay.apply(1, &bytes(&page["items"][0])).unwrap();
    assert_eq!((replay.snapshot().through_seq, replay.high_seq()), (45, 45));
    let mut ahead = page.clone();
    ahead["items"] = json!([page["items"][2]]);
    assert_eq!(
        replay.apply_page(1, 46, 1, &bytes(&ahead)),
        Err(ReplayError::Gap)
    );
    assert_eq!((replay.snapshot().through_seq, replay.high_seq()), (45, 47));
    assert_eq!(replay.snapshot().revision, 5);
    assert!(replay.snapshot().open_items[0].text == "Review complete.");
    page["items"].as_array_mut().unwrap().remove(0);
    replay.apply_page(1, 45, 2, &bytes(&page)).unwrap();
    assert_eq!((replay.snapshot().through_seq, replay.high_seq()), (47, 47));
    assert_eq!(replay.snapshot().revision, 6);
    assert!(replay.snapshot().recent_items[0].text == "Review complete.");
}

#[test]
fn live_controls_are_scoped_to_the_running_owner_turn() {
    let mut snap = fixtures()["snapshot"].clone();
    let parse = |v: &Value| Replay::from_snapshot(1, SOURCE, &bytes(v), 4096);
    for actions in [
        json!(["unsupported"]),
        json!(["turn.steer", "turn.steer"]),
        json!(null),
    ] {
        snap["activeTurn"]["liveActions"] = actions;
        assert!(parse(&snap).is_err());
    }
    snap["activeTurn"]["liveActions"] = json!(["turn.steer", "turn.follow_up"]);
    assert!(parse(&snap).is_ok());
    snap["shared"] = json!(true);
    assert!(parse(&snap).is_err());
    snap["shared"] = json!(false);
    snap["activeTurn"]["state"] = json!("waiting_input");
    assert!(parse(&snap).is_err());
}

#[test]
fn display_activity_never_infers_an_actor_or_binding() {
    use yiwocode_protocol::events::activity_attribution;
    let mut event = json!({"type":"approval.resolved","payload":{}});
    assert!(activity_attribution(&event).unwrap().is_none());
    event["attribution"] = json!({"actor":{"actorId":"member","clientKind":"cli"}});
    let shown = activity_attribution(&event).unwrap().unwrap();
    assert!(shown.actor.unwrap().actor_id.as_str() == "member" && shown.execution.is_none());
    event["payload"]["attribution"] = event["attribution"].clone();
    assert!(activity_attribution(&event).is_err());
    event["payload"] = json!({});
    event["attribution"]["actor"]["clientKind"] = json!("other");
    assert!(activity_attribution(&event).is_err());
}

#[test]
fn handoff_attempts_only_identify_uncertain_owner_snapshots() {
    let parse = |v: &Value| Replay::from_snapshot(1, SOURCE, &bytes(v), 4096);
    let mut snapshot = fixtures()["snapshot"].take();
    snapshot["handoff"] = json!({"targetProfileId":"p","mode":"Empty","state":"unknown"});
    assert!(parse(&snapshot).is_ok());
    snapshot["handoff"]["attemptId"] = json!("a");
    let state = parse(&snapshot).unwrap();
    assert_eq!(
        state
            .snapshot()
            .handoff
            .as_ref()
            .unwrap()
            .attempt_id
            .as_ref()
            .unwrap()
            .as_str(),
        "a"
    );
    snapshot["shared"] = json!(true);
    assert!(parse(&snapshot).is_err());
    snapshot["shared"] = json!(false);
    snapshot["handoff"]["state"] = json!("previewed");
    assert!(parse(&snapshot).is_err());
}

#[test]
fn native_session_recovery_rejects_malformed_scope_and_decision_details() {
    let mut snapshot = fixtures()["snapshot"].clone();
    snapshot["binding"] = json!({
        "bindingId":"b_1","profileId":"codex-1","profileRevision":2,
        "provider":"codex","host":"host","root":"app","model":"test","effort":"high"
    });
    snapshot["approvals"] = json!([{
        "approvalId":"a","turnId":"t","canRespond":true,"options":["deny"],
        "detail":"test operation"
    }]);
    let decode = |v: &Value| Replay::from_snapshot(1, SOURCE, &bytes(v), 4096);
    assert!(decode(&snapshot).is_ok());
    for (pointer, invalid) in [
        ("/binding/host", json!(false)),
        ("/binding/root", json!(null)),
        ("/binding/model", json!("")),
        ("/binding/effort", json!(1)),
        ("/binding/provider", json!([])),
        ("/approvals/0/detail", json!({})),
        ("/approvals/0/detail", json!("")),
    ] {
        let mut bad = snapshot.clone();
        *bad.pointer_mut(pointer).unwrap() = invalid;
        assert!(decode(&bad).is_err(), "invalid snapshot field {pointer}");
    }
}

#[test]
fn running_controls_reject_stale_and_shared_projections() {
    let mut snap = fixtures()["snapshot"].clone();
    let parse = |v: &Value| Replay::from_snapshot(1, SOURCE, &bytes(v), 8192);
    snap["activeTurn"]["platformQueue"] = json!(true);
    assert!(parse(&snap).is_ok());
    snap["shared"] = json!(true);
    assert!(parse(&snap).is_err());
    snap["shared"] = json!(false);
    snap["activeTurn"]["state"] = json!("cancelling");
    assert!(parse(&snap).is_err());
    snap["activeTurn"]["state"] = json!("waiting_input");
    snap["inputs"] = json!([{"inputId":"question","turnId":snap["activeTurn"]["turnId"],"prompt":"Choose","questionCount":1}]);
    snap["queue"] = json!([{"entryId":"entry","bindingId":snap["binding"]["bindingId"],"revision":4,"state":"queued","text":"draft"}]);
    assert!(parse(&snap).is_ok());
    snap["inputs"][0]["questionCount"] = json!(9);
    assert!(parse(&snap).is_err());
    snap["inputs"] = json!([]);
    for text in [" ", "/compact", &"a".repeat(4097)] {
        snap["queue"][0]["text"] = json!(text);
        assert!(parse(&snap).is_err());
    }
}
