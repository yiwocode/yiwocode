//! Execute the two-viewer DR-09 sequence with real authenticated SQLite reads.
use super::*;
use crate::{
    application::login::sessions::{Operation, Share},
    authorization::SessionId,
    display::{
        Change, Channel, Content, Item, Kind, Measurement, Reading, Scope, Step, Subscription,
        Ticket,
    },
};
use serde_json::Value;
use std::collections::HashMap;

fn fixture() -> Value {
    serde_json::from_str(include_str!(
        "../../../../../protocol/tests/fixtures/display-stream.json"
    ))
    .unwrap()
}
fn item(v: &Value) -> Item {
    let content = match v["kind"].as_str().unwrap() {
        "metric" => Content::Metric {
            value: v["value"].as_f64().unwrap(),
            unit: v["unit"].as_str().unwrap().into(),
            scope: match v["scope"].as_str().unwrap() {
                "binding" => Scope::Binding,
                "session" => Scope::Session,
                "turn" => Scope::Turn(v["turnId"].as_str().unwrap().into()),
                _ => unreachable!(),
            },
            source: match v["source"].as_str().unwrap() {
                "native" => Measurement::Native,
                "estimated" => Measurement::Estimated,
                "calculated" => Measurement::Calculated,
                _ => unreachable!(),
            },
            window_ms: None,
            label: None,
        },
        kind => Content::Text {
            kind: match kind {
                "status" => Kind::Status,
                "widget" => Kind::Widget,
                _ => unreachable!(),
            },
            text: v["text"].as_str().unwrap().into(),
        },
    };
    Item {
        key: v["key"].as_str().unwrap().into(),
        content,
    }
}
async fn share(service: &mut PasswordService, a: &PasswordSession, revision: i64, grant: bool) {
    service
        .flow
        .sessions(
            a,
            Operation::Share(Share {
                session: SessionId::from(3),
                target: "other".into(),
                grant,
                control: None,
                revision,
                key: format!("share-{revision}"),
            }),
        )
        .await
        .unwrap();
}
async fn setup(
    root: &Root,
) -> sqlx::Result<(PasswordService, PasswordSession, PasswordSession, Channel)> {
    let mut service = root.open().await;
    dispatch::seed(&mut service).await?;
    service
        .db()
        .execute(
            "INSERT INTO password_policy(user_id) VALUES('other'); UPDATE sessions SET last_seq=48",
        )
        .await?;
    let a = dispatch::actor(&mut service, 1).await;
    let device = Binding {
        device: [2; 16],
        ..CLI
    };
    let login = service
        .flow
        .login("other", PEER, device, |_| async { Ok(true) })
        .await
        .unwrap();
    let pair = service.issue_credentials(&login, device).await.unwrap();
    let b = service.check_access(&pair.access, device).await.unwrap();
    share(&mut service, &a, 1, true).await;
    let channel = service
        .display_channel(&a, SessionId::from(3))
        .await
        .unwrap();
    Ok((service, a, b, channel))
}
fn readings(names: &Value, f: &Value, a: &Ticket, b: &Ticket) -> Vec<Reading> {
    names
        .as_array()
        .unwrap()
        .iter()
        .map(|name| {
            let spec = &f["sources"][name.as_str().unwrap()];
            let v = item(&spec["item"]);
            match (spec["shared"].as_bool(), spec["initiator"].as_str()) {
                (Some(true), _) => a.shared(v),
                (_, Some("A")) => a.private(v),
                (_, Some("B")) => b.private(v),
                _ => a.unattributed(v),
            }
        })
        .collect()
}

#[tokio::test(flavor = "current_thread")]
async fn display_two_viewers_and_late_frames() -> sqlx::Result<()> {
    let root = Root::new("display-stream");
    let (mut service, a, b, channel) = setup(&root).await?;
    let f = fixture();
    let mut sessions: HashMap<&str, Subscription> = HashMap::new();
    let mut tickets: HashMap<&str, Ticket> = HashMap::new();
    for step in f["steps"].as_array().unwrap() {
        let name = ["open", "receive", "advance", "revoke"]
            .iter()
            .find_map(|k| step[*k].as_str())
            .unwrap();
        let member = f["subscriptions"][name]["member"].as_str().unwrap();
        let actor = if member == "A" { &a } else { &b };
        if step.get("open").is_some() {
            let s = service
                .subscribe_display(
                    actor,
                    &channel,
                    Kind::ALL,
                    step["applied"].as_u64().unwrap(),
                )
                .await
                .unwrap();
            tickets.insert(name, s.ticket().unwrap());
            sessions.insert(member, s);
            continue;
        }
        let s = sessions.get_mut(member).unwrap();
        if step.get("revoke").is_some() {
            share(&mut service, &a, 2, false).await;
            assert!(
                service
                    .display(actor, &channel, s, Step::Read)
                    .await
                    .is_err()
            );
            assert!(s.ticket().is_none());
            continue;
        }
        let batch;
        let op = if let Some(applied) = step["applied"].as_u64() {
            Step::Advance {
                ticket: &tickets[name],
                applied,
            }
        } else {
            let names = if let Some(i) = step["projection"].as_u64() {
                &f["projections"][i as usize]["sources"]
            } else {
                &step["duplicate"]
            };
            batch = readings(names, &f, &tickets["a1"], &tickets["b1"]);
            Step::Receive {
                ticket: &tickets[name],
                serial: step["serial"].as_u64().unwrap(),
                through_seq: step["throughSeq"].as_u64().unwrap(),
                readings: &batch,
            }
        };
        let closed = s.ticket().is_none();
        let result = service.display(actor, &channel, s, op).await;
        if step["result"] == "reject" || closed {
            assert!(result.is_err());
            assert!(s.ticket().is_none());
            continue;
        }
        let update = result.unwrap();
        if let Some(expected) = step["result"].as_str() {
            assert_eq!(
                update.change,
                match expected {
                    "apply" => Change::Apply,
                    "wait" => Change::Wait,
                    "drop" => Change::Drop,
                    _ => unreachable!(),
                }
            );
        }
        let visible = step["visible"].as_array().unwrap();
        assert_eq!(update.items.len(), visible.len());
        for (v, key) in update.items.iter().zip(visible) {
            assert!(v == &item(&f["sources"][key.as_str().unwrap()]["item"]));
        }
    }
    service.close().await.unwrap();
    Ok(())
}

#[tokio::test(flavor = "current_thread")]
async fn display_identity_and_negotiation() -> sqlx::Result<()> {
    let root = Root::new("display-identity");
    let (mut service, a, b, channel) = setup(&root).await?;
    for case in fixture()["identityCases"].as_array().unwrap() {
        let mut s = service
            .subscribe_display(&a, &channel, Kind::ALL, 48)
            .await
            .unwrap();
        let ticket = s.ticket().unwrap();
        let readings: Vec<_> = case["items"]
            .as_array()
            .unwrap()
            .iter()
            .map(|v| ticket.shared(item(v)))
            .collect();
        let op = Step::Receive {
            ticket: &ticket,
            serial: 1,
            through_seq: 48,
            readings: &readings,
        };
        assert_eq!(
            service.display(&a, &channel, &mut s, op).await.is_ok(),
            case["accept"].as_bool().unwrap()
        );
    }
    let mut s = service
        .subscribe_display(&b, &channel, &[Kind::Widget], 48)
        .await
        .unwrap();
    let ticket = s.ticket().unwrap();
    let f = fixture();
    let note = || item(&f["sources"]["bNote"]["item"]);
    let hidden = || item(&f["sources"]["status"]["item"]);
    let readings = [
        ticket.private(note()),
        ticket.shared(hidden()),
        ticket.shared(hidden()),
    ];
    let input = Step::Receive {
        ticket: &ticket,
        serial: 1,
        through_seq: 48,
        readings: &readings,
    };
    let result = service.display(&b, &channel, &mut s, input).await.unwrap();
    assert!(result.items == [note()]);
    share(&mut service, &a, 2, false).await;
    share(&mut service, &a, 3, true).await;
    assert!(
        service
            .display(&b, &channel, &mut s, Step::Read)
            .await
            .is_err()
    );
    let mut new = service
        .subscribe_display(&b, &channel, Kind::ALL, 48)
        .await
        .unwrap();
    let current = new.ticket().unwrap();
    let input = Step::Receive {
        ticket: &current,
        serial: 1,
        through_seq: 48,
        readings: &[ticket.private(note())],
    };
    assert!(
        service
            .display(&b, &channel, &mut new, input)
            .await
            .unwrap()
            .items
            .is_empty()
    );
    assert!(
        service
            .display(&a, &channel, &mut new, Step::Read)
            .await
            .is_err()
    );
    assert!(new.ticket().is_none());
    service.close().await.unwrap();
    Ok(())
}

#[tokio::test(flavor = "current_thread")]
async fn display_process_login_and_callback_fences() -> sqlx::Result<()> {
    let root = Root::new("display-fences");
    let (mut service, a, b, mut channel) = setup(&root).await?;
    let mut s = service
        .subscribe_display(&a, &channel, Kind::ALL, 44)
        .await
        .unwrap();
    let old = s.ticket().unwrap();
    let f = fixture();
    let note = || item(&f["sources"]["aNote"]["item"]);
    channel.reset();
    assert!(
        service
            .display(&a, &channel, &mut s, Step::Read)
            .await
            .is_err()
    );
    assert!(s.ticket().is_none());
    let mut s = service
        .subscribe_display(&a, &channel, Kind::ALL, 44)
        .await
        .unwrap();
    let current = s.ticket().unwrap();
    let op = Step::Receive {
        ticket: &current,
        serial: 99,
        through_seq: 45,
        readings: &[old.shared(note())],
    };
    assert_eq!(
        service
            .display(&a, &channel, &mut s, op)
            .await
            .unwrap()
            .change,
        Change::Drop
    );
    for serial in 1..=8 {
        let op = Step::Receive {
            ticket: &current,
            serial,
            through_seq: 45,
            readings: &[current.private(note())],
        };
        let view = service.display(&a, &channel, &mut s, op).await.unwrap();
        assert_eq!(view.change, Change::Wait);
        assert!(view.items.is_empty() && view.serial.is_none());
    }
    let advance = Step::Advance {
        ticket: &old,
        applied: 45,
    };
    let view = service
        .display(&a, &channel, &mut s, advance)
        .await
        .unwrap();
    assert_eq!(view.change, Change::Drop);
    assert!(view.items.is_empty());
    let advance = Step::Advance {
        ticket: &current,
        applied: 45,
    };
    let view = service
        .display(&a, &channel, &mut s, advance)
        .await
        .unwrap();
    assert_eq!(view.serial, Some(8));
    assert_eq!(view.through_seq, 45);
    assert!(view.items == [note()]);
    let other = dispatch::actor(&mut service, 3).await;
    assert!(
        service
            .display(&other, &channel, &mut s, Step::Read)
            .await
            .is_err()
    );
    assert!(s.ticket().is_none());
    let mut s = service
        .subscribe_display(&b, &channel, Kind::ALL, 44)
        .await
        .unwrap();
    let ticket = s.ticket().unwrap();
    let pending = Step::Receive {
        ticket: &ticket,
        serial: 1,
        through_seq: 48,
        readings: &[ticket.private(note())],
    };
    assert_eq!(
        service
            .display(&b, &channel, &mut s, pending)
            .await
            .unwrap()
            .change,
        Change::Wait
    );
    let _invalidation = service.flow.logout(&b).await.unwrap();
    assert!(
        service
            .display(
                &b,
                &channel,
                &mut s,
                Step::Advance {
                    ticket: &ticket,
                    applied: 48
                }
            )
            .await
            .is_err()
    );
    assert!(s.ticket().is_none());
    assert!(
        service
            .subscribe_display(&b, &channel, Kind::ALL, 44)
            .await
            .is_err()
    );
    service.close().await.unwrap();
    Ok(())
}

#[tokio::test(flavor = "current_thread")]
async fn display_visibility_precedes_limits_and_redaction() -> sqlx::Result<()> {
    let root = Root::new("display-filter");
    let (mut service, a, b, channel) = setup(&root).await?;
    let mut owner = service
        .subscribe_display(&a, &channel, Kind::ALL, 48)
        .await
        .unwrap();
    let mut other = service
        .subscribe_display(&b, &channel, Kind::ALL, 48)
        .await
        .unwrap();
    let first = owner.ticket().unwrap();
    let second = other.ticket().unwrap();
    let hostile = || Item {
        key: "ext.pi.warning".into(),
        content: Content::Text {
            kind: Kind::Widget,
            text: "Bearer test-only-marker\u{1b}".into(),
        },
    };
    let mut input: Vec<_> = (0..129).map(|_| first.private(hostile())).collect();
    let cost = item(&fixture()["sources"]["zero"]["item"]);
    input.push(first.shared(cost.clone()));
    let op = Step::Receive {
        ticket: &second,
        serial: 1,
        through_seq: 48,
        readings: &input,
    };
    assert!(
        service
            .display(&b, &channel, &mut other, op)
            .await
            .unwrap()
            .items
            == [cost]
    );
    let op = Step::Receive {
        ticket: &first,
        serial: 1,
        through_seq: 48,
        readings: &input,
    };
    let Err(error) = service.display(&a, &channel, &mut owner, op).await else {
        panic!("unsafe display accepted")
    };
    assert!(!format!("{error:?} {error}").contains("test-only-marker"));
    assert!(owner.ticket().is_none());
    service.close().await.unwrap();
    Ok(())
}

#[test]
fn display_rejects_credential_shaped_turn_id() {
    let mut metric = item(&fixture()["sources"]["zero"]["item"]);
    let Content::Metric { scope, .. } = &mut metric.content else {
        unreachable!()
    };
    *scope = Scope::Turn(format!("{}.{}", "a".repeat(32), "b".repeat(64)));
    assert!(crate::domain::display::project([metric].iter()).is_none());
}

#[tokio::test(flavor = "current_thread")]
async fn display_cannot_revive_after_reopen() -> sqlx::Result<()> {
    interrupted("display-reopen", true).await
}

#[tokio::test(flavor = "current_thread")]
async fn display_cannot_revive_after_downgrade() -> sqlx::Result<()> {
    interrupted("display-downgrade", false).await
}

async fn interrupted(name: &str, archive: bool) -> sqlx::Result<()> {
    use crate::application::login::{
        projects as p,
        sessions::{Action, Transition},
    };
    let root = Root::new(name);
    let (mut service, a, b, channel) = setup(&root).await?;
    let mut sub = service
        .subscribe_display(&a, &channel, Kind::ALL, 44)
        .await
        .unwrap();
    let ticket = sub.ticket().unwrap();
    let op = Step::Receive {
        ticket: &ticket,
        serial: 1,
        through_seq: 45,
        readings: &[ticket.private(item(&fixture()["sources"]["aNote"]["item"]))],
    };
    assert_eq!(
        service
            .display(&a, &channel, &mut sub, op)
            .await
            .unwrap()
            .change,
        Change::Wait
    );
    let session = SessionId::from(3);
    if archive {
        for (expected, action) in [(1, Action::Archive), (2, Action::Reopen)] {
            service
                .flow
                .sessions(
                    &a,
                    Operation::Transition(Transition {
                        session,
                        action,
                        expected,
                        key: format!("transition-{expected}"),
                    }),
                )
                .await
                .unwrap();
        }
    } else {
        for (revision, scope) in [(1, p::Scope::View), (2, p::Scope::Execute)] {
            service
                .flow
                .project(
                    &b,
                    p::Operation::Membership(p::Change {
                        id: crate::authorization::ProjectId::from(1),
                        target: "fixture-id".into(),
                        scope: Some(scope),
                        revision,
                        key: format!("grant-{revision}"),
                    }),
                )
                .await
                .unwrap();
        }
    }
    let advance = Step::Advance {
        ticket: &ticket,
        applied: 45,
    };
    assert!(
        service
            .display(&a, &channel, &mut sub, advance)
            .await
            .is_err()
    );
    assert!(sub.ticket().is_none());
    assert!(
        service
            .subscribe_display(&a, &channel, Kind::ALL, 45)
            .await
            .is_err()
    );
    let new = service.display_channel(&a, session).await.unwrap();
    let mut sub = service
        .subscribe_display(&a, &new, Kind::ALL, 45)
        .await
        .unwrap();
    assert!(
        service
            .display(&a, &new, &mut sub, Step::Read)
            .await
            .unwrap()
            .items
            .is_empty()
    );
    service.close().await.unwrap();
    Ok(())
}
