//! Compare independent, trusted post-restore grant snapshots against the
//! actual restore ledger. No transport or restored login is enabled here.
use super::{
    dispatch::{actor, seed},
    queue::add,
    *,
};
use crate::Role;
use crate::{MockReceiver, authorization::*, recovery::*};
use sqlx::Row;

fn identity<'a>(item: &Item<'a>, user: &'a str, device: u8, scope: SessionScope) -> Current<'a> {
    let capabilities = Capabilities {
        view: true,
        execute: true,
        approve: true,
        ..Default::default()
    };
    Current {
        role: Role::Member,
        authenticated_epoch: item.target.epoch,
        item_read: true,
        grants: Grants {
            server: item.server,
            user,
            login: DeviceLoginId([device; 16]),
            binding: Binding {
                device: [device; 16],
                ..CLI
            },
            device: capabilities,
            service: capabilities,
            project: Some(ProjectGrant {
                id: item.project,
                execute: true,
                git_write: false,
                session: Some(SessionGrant {
                    id: item.target.session,
                    profile: ProfileId::from(1),
                    scope,
                }),
                profiles: &[],
            }),
        },
    }
}

fn access_table(item: Item<'_>, author: Current<'_>, owner: Current<'_>) {
    use Review::*;
    let t = item.target;
    let mut other = author;
    other.grants.user = "other";
    other.grants.login = DeviceLoginId([7; 16]);
    other.grants.binding.device = [7; 16];
    let mut admin = other;
    admin.role = Role::Admin;
    admin.grants.project = None;
    let mut revoked = author;
    revoked.grants.project = None;
    let mut old = author;
    old.grants.login = item.original_login;
    let mut stale = author;
    stale.authenticated_epoch ^= 1;
    for denied in [
        admin,
        revoked,
        old,
        stale,
        Current {
            item_read: false,
            ..author
        },
    ] {
        for action in [Inspect, Cancel] {
            assert_eq!(
                Recovery::new(item).decide(denied, t, action, None),
                Err(Denied::Unavailable)
            );
        }
    }
    for reader in [
        other,
        Current {
            role: Role::Viewer,
            ..author
        },
    ] {
        let mut entry = Recovery::new(item);
        assert_eq!(entry.decide(reader, t, Inspect, None), Ok(Outcome::Visible));
        assert!(entry.decide(reader, t, Cancel, None).is_err());
    }
    let mut entry = Recovery::new(item);
    let next = Target {
        revision: t.revision + 1,
        ..t
    };
    let new = ConfirmNew {
        request: 42,
        reviewed: [1; 32],
    };
    assert!(entry.decide(author, t, new, Some([1; 32])).is_err());
    match item.evidence {
        Evidence::Blocked => {
            assert_eq!(entry.decide(owner, t, Cancel, None), Ok(Outcome::Cancelled));
            for who in [author, owner] {
                assert!(entry.decide(who, next, new, Some([1; 32])).is_err());
            }
            // Two principals submit against one serialized session revision.
            let shared = std::sync::Mutex::new(Recovery::new(item));
            let compete = |who| shared.lock().unwrap().decide(who, t, Cancel, None);
            let results = std::thread::scope(|s| {
                let a = s.spawn(|| compete(owner));
                let b = s.spawn(|| compete(author));
                [a.join().unwrap(), b.join().unwrap()]
            });
            assert!(results.contains(&Ok(Outcome::Cancelled)));
            assert!(results.contains(&Err(Denied::Conflict)));
        }
        Evidence::Unknown { attempt, .. } => {
            let close = Close {
                attempt,
                acknowledge_risk: true,
            };
            let mut restricted = owner;
            restricted.grants.device.approve = false;
            assert!(entry.decide(restricted, t, close, None).is_err());
            assert!(entry.decide(author, t, close, None).is_err());
            assert!(
                entry
                    .decide(
                        owner,
                        t,
                        Close {
                            attempt: attempt ^ 1,
                            acknowledge_risk: true
                        },
                        None
                    )
                    .is_err()
            );
            assert!(
                entry
                    .decide(
                        owner,
                        t,
                        Close {
                            attempt,
                            acknowledge_risk: false
                        },
                        None
                    )
                    .is_err()
            );
            assert_eq!(entry.decide(owner, t, close, None), Ok(Outcome::Closed));
            assert!(entry.decide(owner, next, close, None).is_err());
        }
        Evidence::ReadOnly => {
            assert!(
                entry
                    .decide(
                        owner,
                        t,
                        Close {
                            attempt: 1,
                            acknowledge_risk: true
                        },
                        None
                    )
                    .is_err()
            );
            assert!(entry.decide(author, t, Cancel, None).is_err());
        }
    }
}

pub(super) async fn exercise(db: &mut SqliteConnection) -> sqlx::Result<()> {
    let row = sqlx::query(
        "SELECT m.server_id,r.epoch,c.session_id,w.project_id,c.command_id,c.turn_id,
          c.login_id,c.user_id,c.request_id,d.decision,d.verified_attempt,s.revision
        FROM restore_decisions d JOIN commands c USING(command_id,session_id)
        JOIN sessions s USING(session_id) JOIN workspaces w USING(workspace_id)
        CROSS JOIN restore_state r CROSS JOIN server_meta m",
    )
    .fetch_one(db)
    .await?;
    let number = |name: &str| u128::from_str_radix(row.get(name), 16).unwrap();
    let t = Target {
        epoch: number("epoch"),
        session: SessionId::from(number("session_id")),
        entry: number("turn_id"),
        command: number("command_id"),
        revision: row.get("revision"),
    };
    let item = Item {
        server: row.get("server_id"),
        project: ProjectId::from(number("project_id")),
        target: t,
        author: row.get("user_id"),
        original_login: DeviceLoginId(row.get::<&[u8], _>("login_id").try_into().unwrap()),
        original_request: row.get("request_id"),
        evidence: match row.get("decision") {
            "blocked" => Evidence::Blocked,
            "unknown" => Evidence::Unknown {
                attempt: number("verified_attempt"),
                requires_approval: true,
            },
            _ => Evidence::ReadOnly,
        },
    };
    let profiles = [ProfileGrant {
        id: ProfileId::from(1),
        visible: true,
        execute: true,
    }];
    let mut owner = identity(&item, "owner", 4, SessionScope::Owner { approve: true });
    let mut author = identity(
        &item,
        item.author,
        3,
        SessionScope::Control { approve: true },
    );
    for who in [&mut owner, &mut author] {
        who.grants.project.as_mut().unwrap().profiles = &profiles;
    }
    access_table(item, author, owner);
    if matches!(item.evidence, Evidence::Blocked) {
        for revoke in [true, false] {
            separate_submission(item, author, revoke).await?;
        }
    }
    Ok(())
}

// Independent current service fixture for the permitted new command only.
// The fresh Mock session is owner-authored, as required by the live adapter.
async fn separate_submission(
    item: Item<'_>,
    mut current: Current<'_>,
    revoke: bool,
) -> sqlx::Result<()> {
    use sha2::{Digest, Sha256};
    let root = Root::new("reconfirmed");
    let mut service = root.open().await;
    seed(&mut service).await?;
    sqlx::query("UPDATE server_meta SET server_id=?")
        .bind(item.server)
        .execute(service.db())
        .await?;
    let fresh = actor(&mut service, 3).await;
    current.grants.login = DeviceLoginId(fresh.login_id.as_slice().try_into().unwrap());
    let t = item.target;
    let mut entry = Recovery::new(item);
    let check = |action| Request::Session(item.project, t.session, action);
    service
        .authorize(
            &fresh,
            fresh.binding,
            check(SessionAction::Control),
            &current.grants,
        )
        .await
        .unwrap();
    assert_eq!(
        entry.decide(current, t, Review::Cancel, None),
        Ok(Outcome::Cancelled)
    );
    let next = Target {
        revision: t.revision + 1,
        ..t
    };
    let (binding, model, profile): (String, String, i64) =
        sqlx::query_as("SELECT binding_id,model,profile_revision FROM bindings")
            .fetch_one(service.db())
            .await?;
    let key = format!("{:032x}", 42);
    let input = add(&key, 1, &binding);
    let fingerprint: [u8; 32] = Sha256::new()
        .chain_update(input.canonical.as_slice())
        .chain_update(model)
        .chain_update(profile.to_be_bytes())
        .finalize()
        .into();
    let submit = Review::ConfirmNew {
        request: 42,
        reviewed: fingerprint,
    };
    service
        .authorize(
            &fresh,
            fresh.binding,
            check(SessionAction::Enqueue),
            &current.grants,
        )
        .await
        .unwrap();
    assert!(entry.decide(current, next, submit, None).is_err());
    let mut different = fingerprint;
    different[0] ^= 1;
    assert!(
        entry
            .decide(current, next, submit, Some(different))
            .is_err()
    );
    assert_eq!(
        entry.decide(current, next, submit, Some(fingerprint)),
        Ok(Outcome::SubmitSeparately)
    );
    assert!(
        entry
            .decide(current, next, submit, Some(fingerprint))
            .is_err()
    );
    let ack = service.flow.submit(&fresh, &input).await.unwrap();
    assert_ne!(ack.turn_id, format!("{:032x}", t.entry));
    let recorded: bool = sqlx::query_scalar(
        "SELECT EXISTS(SELECT 1 FROM commands c
        JOIN queue_events e USING(command_id) WHERE e.kind='queue.added' AND c.request_id=?
        AND c.login_id=? AND c.device_id=? AND c.binding_id=? AND c.turn_id=?)",
    )
    .bind(&key)
    .bind(&fresh.login_id)
    .bind(fresh.binding.device.as_slice())
    .bind(binding)
    .bind(&ack.turn_id)
    .fetch_one(service.db())
    .await?;
    assert!(recorded);
    let claim = service.claim_mock(t.session).await.unwrap();
    if revoke {
        let _ = service.flow.logout(&fresh).await.unwrap();
    }
    let mut receiver = MockReceiver::default();
    assert_eq!(
        service.deliver_mock(&claim, &mut receiver).await.is_ok(),
        !revoke
    );
    assert_eq!(receiver.calls(), u64::from(!revoke));
    service.close().await.unwrap();
    Ok(())
}
