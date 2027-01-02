use super::*;

#[test]
fn consumption_requires_a_distinct_entry_on_the_exact_live_attempt() {
    let frame = || {
        json!({"type":"consumed","attempt":"x","turn":"t","generation":2,
        "mode":"follow_up","entry":"adcb1234"})
    };
    let parent = Some("ffffeeee");
    let mut receipt = Receipt::default();
    let read = |value| serde_json::from_value(value).unwrap();
    assert!(receipt.consume(parent, read(frame())).is_err());
    let key = Key {
        attempt: "x".into(),
        turn: "t".into(),
        generation: 2,
    };
    receipt.pending.push((key.clone(), LiveAction::FollowUp));
    for (field, value) in [
        ("entry", json!("ffffeeee")),
        ("entry", json!("invalid!")),
        ("turn", json!("old")),
        ("attempt", json!("y")),
        ("mode", json!("steer")),
        ("generation", json!(1)),
    ] {
        let mut stale = frame();
        stale[field] = value;
        assert!(receipt.consume(parent, read(stale)).is_err());
    }
    assert!(receipt.consume(None, read(frame())).is_err());
    assert!(
        matches!(receipt.consume(parent, read(frame())),Ok(Event::Consumed(k, LiveAction::FollowUp)) if k == key)
    );
    assert!(receipt.consume(parent, read(frame())).is_err());
}

#[test]
fn malformed_driver_frames_are_private() {
    let err =
        serde_json::from_str::<Frame>(r#"{"type":"started","entry":"abcdefgh","extra":"private"}"#)
            .err()
            .unwrap();
    let error = Error::Json(err);
    assert!(!format!("{error} {error:?}").contains("extra"));
    assert!(std::error::Error::source(&error).is_some());
    assert!(!valid_id("../file"));
}

#[test]
fn interruption_requires_a_verified_removal_or_freezes_the_whole_run() {
    let item = |attempt: &str| Key {
        attempt: attempt.into(),
        generation: 7,
        turn: "parent".into(),
    };
    let mut receipt = Receipt {
        pending: vec![
            (item("first"), LiveAction::FollowUp),
            (item("next"), LiveAction::FollowUp),
            (item("urgent"), LiveAction::Steer),
        ],
        entries: vec![],
    };
    let removed = |attempt: &str| Removed {
        attempt: attempt.into(),
        generation: 7,
        turn: "parent".into(),
        mode: "follow_up".into(),
    };
    let accept = |attempt: &str, mode: &str, entry: &str| Frame::Consumed {
        attempt: attempt.into(),
        generation: 7,
        turn: "parent".into(),
        mode: mode.into(),
        entry: entry.into(),
    };
    let parent = Some("abcd0011");
    assert!(
        receipt
            .consume(parent, accept("next", "follow_up", "abcd0012"))
            .is_err()
    );
    receipt
        .consume(parent, accept("urgent", "steer", "abcd0012"))
        .unwrap();
    assert!(
        receipt
            .consume(parent, accept("first", "follow_up", "abcd0012"))
            .is_err()
    );
    assert!(receipt.verify_end(&[]).is_err());
    for invalid in [
        Removed {
            generation: 8,
            ..removed("first")
        },
        Removed {
            mode: "steer".into(),
            ..removed("first")
        },
        Removed {
            turn: "other".into(),
            ..removed("first")
        },
        removed("next"),
    ] {
        assert!(receipt.verify_end(&[invalid, removed("next")]).is_err());
    }
    receipt
        .verify_end(&[removed("first"), removed("next")])
        .unwrap();
    receipt
        .consume(parent, accept("first", "follow_up", "abcd0013"))
        .unwrap();
    assert!(
        receipt
            .verify_end(&[removed("first"), removed("next")])
            .is_err()
    );
    receipt.verify_end(&[removed("next")]).unwrap();
}

#[test]
fn one_subagent_requires_opt_in_and_matching_native_identifiers() {
    let id = "01234567-0123-4567-8901-0123456789ab";
    let parent = "01234567-0123-4567-8901-0123456789ac";
    let start = || Frame::ChildStarted {
        id: id.into(),
        call: "k".into(),
    };
    let end = |call: &str| Frame::ChildEnded {
        id: id.into(),
        call: call.into(),
        state: "completed".into(),
    };
    assert!(Child::Disabled.accept(parent, start()).is_err());
    assert!(Child::Ready.accept(parent, start()).is_err());
    assert!(Child::Requested.accept(parent, start()).is_err());
    let mut child = Child::Allowed;
    assert!(child.accept(id, start()).is_err());
    assert!(child.accept(parent, end("k")).is_err());
    assert!(matches!(
        child.accept(parent, start()),
        Ok(ChildStage::Spawned)
    ));
    assert!(child.accept(parent, start()).is_err());
    assert!(child.accept(parent, end("wrong")).is_err());
    assert!(matches!(
        child.accept(parent, end("k")),
        Ok(ChildStage::Completed)
    ));
    assert!(child.accept(parent, end("k")).is_err());
    assert!(child.accept(parent, start()).is_err());
}

#[test]
fn catalog_preserves_custom_ids_and_rejects_ambiguous_targets() {
    let choice = |id: &str, level: &str| Choice {
        service: 9,
        image: true,
        id: id.into(),
        efforts: vec!["off".into(), "high".into()],
        default_effort: level.into(),
    };
    let a = || choice("host/org/name:1", "high");
    let models = catalog(vec![a(), choice("other/live", "off")]).unwrap();
    assert_eq!(models[0].inputs, ["text", "image"]);
    assert_eq!(models[0].id, "host/org/name:1");
    assert_eq!(models[1].efforts, ["off", "high"]);
    assert!(catalog(vec![a(), a()]).is_err());
    assert!(catalog(vec![choice("host/unknown", "max")]).is_err());
    assert!(matches!(
        catalog(vec![choice("-option", "off")]),
        Err(Error::Model)
    ));
    let mut duplicate = a();
    duplicate.efforts.push("high".into());
    assert!(catalog(vec![duplicate]).is_err());
}

#[test]
fn passive_extension_frames_replace_clear_and_never_answer_questions() {
    use crate::domain::display::{Content, Kind};
    use crate::infrastructure::pi::extensions::Entries;
    let mut display = Entries::default();
    let widget = |id: &str, lines: &[&str]| {
        json!({
            "type":"extension_ui_request","method":"setWidget","id":id,
            "widgetKey":"internal-key","widgetLines":lines
        })
    };
    display.display(&widget("a", &["first", "second"])).unwrap();
    let item = &display.items()[0];
    assert_eq!(item.key, "ext.pi.widget.0");
    assert!(
        matches!(&item.content, Content::Text {kind: Kind::Widget, text} if text == "first\nsecond")
    );
    display.display(&widget("b", &["changed"])).unwrap();
    assert_eq!(display.items().len(), 1);
    display
        .display(&widget("c", &["password: synthetic"]))
        .unwrap();
    assert!(display.items().is_empty());
    for (method, kind) in [
        ("notify", Kind::Notification),
        ("setTitle", Kind::Badge),
        ("setStatus", Kind::Status),
    ] {
        display
            .display(&json!({
                "type":"extension_ui_request","method":method,"id":method,
                "title":"Heading","message":"Notice","statusKey":"internal","statusText":"Ready"
            }))
            .unwrap();
        assert!(
            display
                .items()
                .last()
                .is_some_and(|i| i.kind() == kind && !i.key.contains("internal"))
        );
    }
    display.display(&json!({"type":"extension_ui_request","method":"setStatus","statusKey":"internal","id":"clear"})).unwrap();
    assert_eq!(display.items().len(), 2);
    assert!(
        display
            .display(&json!({"type":"extension_ui_request","method":"confirm","id":"fake"}))
            .is_err()
    );
    assert!(display.display(&widget("a", &["different"])).is_err());
}

#[test]
fn live_usage_replaces_pi_samples_and_clears_on_missing_totals() {
    use crate::domain::display::{Content, Scope};
    let mut usage = LiveUsage::default();
    let start = std::time::Instant::now();
    usage.rate.observe(Some(0), start);
    let mut read = |seconds, totals| {
        usage.observe(totals, start + Duration::from_secs(seconds));
        let mut items = Vec::new();
        usage.append(&mut items, "turn");
        items
            .into_iter()
            .map(|item| {
                let Content::Metric { value, scope, .. } = item.content else {
                    panic!()
                };
                assert!(scope == Scope::Turn("turn".into()));
                (item.key, value)
            })
            .collect::<std::collections::HashMap<_, _>>()
    };
    let first = read(2, Some([30, 10]));
    assert_eq!(first["usage.input"], 30.);
    assert_eq!(first["rate.elapsed"], 5.);
    assert_eq!(read(3, Some([30, 10])), first);
    let next = read(4, Some([70, 36]));
    assert_eq!(next["usage.output"], 36.);
    assert_eq!(next["rate.elapsed"], 13.);
    assert!(read(5, None).is_empty());
    assert!(!read(6, Some([90, 40])).contains_key("rate.elapsed"));
    assert_eq!(read(7, Some([95, 42]))["rate.elapsed"], 2.);
    assert!(read(8, Some([MAX + 1, 50])).is_empty());
}
