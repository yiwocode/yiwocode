//! Drive the real reservation, projection and delivery ports with two
//! offline RPC peers. No executable, persisted credentials or model.
use super::{
    dispatch::{actor, seed},
    *,
};
use crate::{
    Pi, PiRoute, Rpi,
    application::login::{
        delivery::{Capture, Confirmation, Outcome, Receive},
        handoff::Query,
        holds::{HoldStore, Reservation},
        playback::{Open, Pool},
        preflight,
    },
    authorization::SessionId,
    domain::handoff::Mode,
};
use serde_json::{Value, json};
use sha2::Digest;
use std::time::{Duration, Instant};
use yiwocode_protocol::command::Route;

fn prompt(line: &[u8], expected: &str) -> Value {
    let cmd: Value = serde_json::from_slice(line).unwrap();
    assert!(cmd["id"].is_string());
    assert_eq!(
        cmd,
        json!({"id":cmd["id"],"type":"prompt","message":expected})
    );
    cmd
}

fn reply(command: &Value, data: Value) -> String {
    let response = json!({"type":"response","command":command["type"],"success":true,"id":command["id"],"data":data});
    format!("{response}\n")
}

fn rpi(generation: u64, native: &str, history: Value) -> Rpi {
    let mut peer = Rpi::new(generation.try_into().unwrap(), "fixture", "model").unwrap();
    assert!(peer.native_id().is_none());
    let probe: Value = serde_json::from_slice(&peer.probe().unwrap()).unwrap();
    let state = json!({"model":{"provider":"fixture","id":"model"},"sessionId":native,
        "isStreaming":false,"pendingMessageCount":0,"isCompacting":false});
    peer.feed(generation, reply(&probe, state).as_bytes())
        .unwrap();
    let read: Value = serde_json::from_slice(&peer.history().unwrap()).unwrap();
    peer.feed(
        generation,
        reply(&read, json!({"messages":history})).as_bytes(),
    )
    .unwrap();
    assert_eq!(peer.native_id(), Some(native));
    peer
}

fn to_pi(bytes: &[u8]) -> Outcome {
    let transfer: Value = serde_json::from_slice(bytes).unwrap();
    assert_eq!(transfer, json!({"mode":"Empty","firstMessage":"begin"}));
    let mut peer = Pi::new(2.try_into().unwrap());
    let request = peer
        .prompt(transfer["firstMessage"].as_str().unwrap(), PiRoute::Direct)
        .unwrap();
    let cmd = prompt(&request, "begin");
    peer.feed(2, reply(&cmd, json!({"disposition":"started"})).as_bytes())
        .unwrap();
    Outcome::Accepted(Capture::of(bytes))
}

fn to_rpi(bytes: &[u8]) -> Outcome {
    let transfer: Value = serde_json::from_slice(bytes).unwrap();
    assert_eq!(transfer, json!({"mode":"Empty","firstMessage":"return"}));
    let mut peer = rpi(3, "fresh", json!([]));
    assert_eq!(peer.history_count(), Some(0));
    let request = peer
        .prompt(transfer["firstMessage"].as_str().unwrap())
        .unwrap();
    let cmd = prompt(&request, "return");
    peer.feed(3, reply(&cmd, json!({"disposition":"started"})).as_bytes())
        .unwrap();
    Outcome::Accepted(Capture::of(bytes))
}

async fn switch(
    service: &mut PasswordService,
    user: &PasswordSession,
    target: &str,
    first: &str,
    receive: Receive,
) -> Value {
    let session = SessionId::from(3);
    let q = Query {
        native: None,
        inputs: preflight::Query {
            session,
            sources: vec![],
            settings: Default::default(),
            expected: None,
        },
        target: target.into(),
        mode: Mode::Empty,
        first: Some(first.into()),
    };
    let flow = &mut service.flow;
    let before = flow.handoff_plan(user, &q).await.unwrap();
    let current = flow.handoff_plan(user, &q).await.unwrap();
    let preview = before.release(&current, q.clone(), vec![], true).unwrap();
    let (view, hash) = crate::interfaces::project_handoff(preview).unwrap();
    let digest = current.history.hold_digest(hash);
    let handle = if target == "mock" {
        "1".repeat(64)
    } else {
        "2".repeat(64)
    };
    let token = sha2::Sha256::digest(handle.as_bytes()).into();
    let reservation = Reservation {
        query: &q,
        current: &current,
        token,
        digest,
    };
    let expires = flow
        .store
        .reserve_preview(user, reservation, &*flow.clock)
        .await
        .unwrap();
    let after = flow.handoff_plan(user, &q).await.unwrap();
    let plan = flow.handoff_plan(user, &q).await.unwrap();
    let (verified, hash) =
        crate::interfaces::project_handoff(after.release(&plan, q.clone(), vec![], false).unwrap())
            .unwrap();
    assert_eq!(verified, view);
    assert_eq!(plan.history.hold_digest(hash), digest);
    let body = json!({"kind":"command","version":1,"id":first,"sessionId":session.encode(),
        "expectedRevision":verified["revision"],"type":"handoff.confirm","payload":{"previewId":handle}});
    let command = crate::interfaces::commands::decode(
        Route::WebSocket {
            negotiated_version: 1,
        },
        body.to_string().as_bytes(),
    )
    .unwrap();
    let confirmation = Confirmation {
        command: &command,
        request: Reservation {
            query: &q,
            current: &plan,
            token,
            digest,
        },
        deadline: Instant::now() + Duration::from_secs(90),
        expires,
    };
    flow.deliver(
        user,
        confirmation,
        verified["transfer"].to_string().as_bytes(),
        receive,
    )
    .await
    .unwrap();
    view
}

#[tokio::test(flavor = "current_thread")]
async fn return_to_rpi_with_empty_and_only_the_explicit_first_message() -> sqlx::Result<()> {
    const OPEN: Open = |r| {
        // Each turn here is the first turn on a fresh binding.
        assert_eq!(r.calls(), 1);
        Some(Box::new(r.take_stream()?))
    };
    let root = Root::new("return-rpc");
    let mut service = root.open().await;
    seed(&mut service).await?;
    service.db().execute("INSERT INTO profile_versions VALUES(printf('%032x',1),'mock-pi',1,'mock','compact','alternate');
        INSERT INTO profile_edits VALUES(printf('%032x',1),'mock-pi',1,1,'Pi test peer',randomblob(16),randomblob(16),
        'profile.save','success','create',randomblob(32),'fixture','fixture-id',randomblob(16),1000)").await?;
    let user = actor(&mut service, 1).await;
    let original = rpi(1, "original", json!([{"role":"user","content":"private"}]));
    assert_eq!(original.history_count(), Some(1));
    let away = switch(&mut service, &user, "mock-pi", "begin", to_pi).await;
    assert!(away["previousCoverage"].is_null());
    let command = budgets::input(
        SessionId::from(3),
        "work",
        4,
        "turn.start",
        json!({"content":[{"type":"text","text":"synthetic"}]}),
    );
    let ack = service.flow.submit(&user, &command).await.unwrap();
    let mut pool = Pool::default();
    for _ in 0..100 {
        if !service.flow.tick(&mut pool, OPEN).await.unwrap() {
            break;
        }
    }
    assert_eq!(pool.running(), 0);
    let back = switch(&mut service, &user, "mock", "return", to_rpi).await;
    assert_eq!(back["previousCoverage"], away["sourceThroughSeq"]);
    assert_eq!(back["missingTurnIds"], json!([ack.turn_id]));
    assert_eq!(original.native_id(), Some("original"));
    let revision: i64 = sqlx::query_scalar("SELECT revision FROM sessions")
        .fetch_one(service.db())
        .await?;
    let next = budgets::input(
        SessionId::from(3),
        "new",
        revision,
        "turn.start",
        json!({"content":[{"type":"text","text":"new"}]}),
    );
    service.flow.submit(&user, &next).await.unwrap();
    assert!(service.flow.tick(&mut pool, OPEN).await.unwrap());
    for _ in 0..100 {
        if !service.flow.tick(&mut pool, OPEN).await.unwrap() {
            break;
        }
    }
    assert_eq!(pool.running(), 0);
    assert_eq!(
        sqlx::query_scalar::<_, i64>("SELECT count(DISTINCT native_id) FROM bindings")
            .fetch_one(service.db())
            .await?,
        3
    );
    service.close().await.unwrap();
    Ok(())
}
