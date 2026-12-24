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
    receipt.pending = Some((key.clone(), LiveAction::FollowUp));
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
    let mut receipt = Receipt {
        pending: Some((
            Key {
                attempt: "child".into(),
                generation: 7,
                turn: "parent".into(),
            },
            LiveAction::FollowUp,
        )),
        consumed: false,
    };
    let removed = || Removed {
        attempt: "child".into(),
        generation: 7,
        turn: "parent".into(),
        mode: "follow_up".into(),
    };
    assert!(receipt.verify_end(None).is_err());
    assert!(
        receipt
            .verify_end(Some(Removed {
                generation: 8,
                ..removed()
            }))
            .is_err()
    );
    assert!(
        receipt
            .verify_end(Some(Removed {
                mode: "steer".into(),
                ..removed()
            }))
            .is_err()
    );
    assert!(
        receipt
            .verify_end(Some(Removed {
                attempt: "other".into(),
                ..removed()
            }))
            .is_err()
    );
    receipt.verify_end(Some(removed())).unwrap();
    receipt.consumed = true;
    assert!(receipt.verify_end(Some(removed())).is_err());
    receipt.verify_end(None).unwrap();
}
