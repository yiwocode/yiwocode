//! The scripted native receiver has no reference to platform queue storage.
use super::{
    dispatch::{actor, input, seed},
    *,
};
use crate::{
    StreamEvent,
    application::login::{
        commands::Submission,
        follow_up::{self, Key, NativeQueue, Observation},
        playback::{Output, PlaybackStore},
        projects::Error,
    },
};
use serde_json::{Value, json};
use yiwocode_protocol::command::Route;

#[derive(Default)]
struct Peer {
    step: usize,
    calls: usize,
    key: Option<Key>,
    observation: Option<Observation>,
    cancelled: bool,
    mismatch: bool,
}

impl Iterator for Peer {
    type Item = StreamEvent;
    fn next(&mut self) -> Option<StreamEvent> {
        self.step += 1;
        if self.step == 1 {
            return Some(StreamEvent::TurnStarted);
        }
        if let Some(mut key) = self.key.take() {
            if self.mismatch {
                key.attempt = "wrong".into();
            }
            self.observation = Some(Observation::Finished(key, true));
        }
        Some(if self.cancelled {
            StreamEvent::TurnInterrupted
        } else {
            StreamEvent::TurnCompleted
        })
    }
}

impl Output for Peer {
    fn cancel(&mut self) {
        self.cancelled = true;
    }
    fn native_queue(&mut self) -> Option<&mut dyn NativeQueue> {
        Some(self)
    }
}

impl NativeQueue for Peer {
    fn submit(&mut self, job: follow_up::Submission) -> bool {
        assert_eq!(job.text.as_str(), "next");
        self.calls += 1;
        self.key = Some(job.key.clone());
        self.observation = Some(Observation::Accepted(job.key));
        true
    }
    fn observe(&mut self) -> Option<Observation> {
        self.observation.take()
    }
}

fn command(id: &str, kind: &str, revision: i64, payload: Value) -> Submission {
    let value = json!({"kind":"command","version":1,"id":id,"sessionId":input("x").session.encode(),"expectedRevision":revision,
        "type":kind,"payload":payload});
    crate::interfaces::commands::decode(
        Route::WebSocket {
            negotiated_version: 1,
        },
        value.to_string().as_bytes(),
    )
    .unwrap()
}

#[tokio::test(flavor = "current_thread")]
async fn follow_up_requires_two_correlated_observations() -> sqlx::Result<()> {
    for mode in ["corrupt", "receipt", "result", "revoked", "lost", "normal"] {
        let root = Root::new(&format!("follow-{mode}"));
        let mut service = root.open().await;
        seed(&mut service).await?;
        let owner = actor(&mut service, 1).await;
        let other = actor(&mut service, 2).await;
        let start = input("begin");
        let id = start.session;
        let ack = service.flow.submit(&owner, &start).await.unwrap();
        let claim = service.claim_mock(id).await.unwrap();
        service
            .deliver_mock(&claim, &mut crate::MockReceiver::default())
            .await
            .unwrap();
        let mut peer = Peer::default();
        service
            .flow
            .store
            .advance(&claim, &mut peer, &|| Ok(1000))
            .await
            .unwrap();
        let payload = json!({"turnId":ack.turn_id,"content":[{"type":"text","text":"next"}]});
        let mut follow = command("next", "turn.follow_up", ack.revision, payload.clone());
        if mode == "corrupt" {
            follow.canonical = Zeroizing::new(br#"{"private":"#.to_vec());
        }
        let accepted = service.flow.submit(&other, &follow).await.unwrap();
        assert_eq!(accepted.state, "claimed");
        let duplicate = command("again", "turn.follow_up", accepted.revision, payload);
        assert!(matches!(
            service.flow.submit(&owner, &duplicate).await,
            Err(Error::Conflict)
        ));
        if mode == "corrupt" {
            let result = service
                .flow
                .store
                .advance(&claim, &mut peer, &|| Ok(1000))
                .await;
            let err = result.unwrap_err();
            assert!(!format!("{err} {err:?}").contains("private"));
            assert!(
                matches!(err,Error::Login(crate::application::login::Failure::Storage(cause)) if cause.is::<serde_json::Error>())
            );
            assert_eq!(peer.calls, 0);
            let saved = service.flow.lookup(&owner, id, "next").await.unwrap();
            assert!(saved.attempt.is_none() && saved.state == "claimed");
            service.flow.recover_mock().await.unwrap();
            assert_eq!(
                service.flow.lookup(&owner, id, "next").await.unwrap().state,
                "cancelled"
            );
            service.close().await.unwrap();
            continue;
        }
        if mode == "revoked" {
            let _ = service.flow.logout(&other).await.unwrap();
        }
        let done = service
            .flow
            .store
            .advance(&claim, &mut peer, &|| Ok(1000))
            .await
            .unwrap();
        assert_eq!(done, mode == "revoked");
        if mode != "revoked" {
            assert_eq!(
                service.flow.lookup(&owner, id, "next").await.unwrap().state,
                "attempting"
            );
            if mode == "receipt" {
                let Some(Observation::Accepted(key)) = peer.observation.as_mut() else {
                    panic!("missing fixture receipt")
                };
                key.generation += 1;
            }
            let receipt = service
                .flow
                .store
                .advance(&claim, &mut peer, &|| Ok(1000))
                .await;
            assert_eq!(receipt.is_err(), mode == "receipt");
            if mode != "receipt" {
                assert_eq!(
                    service.flow.lookup(&owner, id, "next").await.unwrap().state,
                    "dispatched"
                );
                if mode != "lost" {
                    peer.mismatch = mode == "result";
                    let finish = service
                        .flow
                        .store
                        .advance(&claim, &mut peer, &|| Ok(1000))
                        .await;
                    assert_eq!(finish.is_err(), mode == "result");
                }
            }
        }
        service.flow.recover_mock().await.unwrap();
        service.flow.recover_mock().await.unwrap();
        let receipt = service.flow.lookup(&owner, id, "next").await.unwrap();
        assert_eq!(
            receipt.state,
            match mode {
                "normal" => "completed",
                "revoked" => "cancelled",
                _ => "unknown",
            }
        );
        assert_eq!(peer.calls, usize::from(mode != "revoked"));
        assert_eq!(
            sqlx::query_scalar::<_, i64>("SELECT count(*) FROM queue_entries")
                .fetch_one(service.db())
                .await?,
            0
        );
        if receipt.state == "unknown" {
            assert!(
                service
                    .flow
                    .store
                    .advance(&claim, &mut peer, &|| Ok(1000))
                    .await
                    .is_err()
            );
            let parent = service
                .flow
                .lookup(&owner, id, "begin")
                .await
                .unwrap()
                .attempt
                .unwrap()
                .id;
            let child = receipt.attempt.unwrap().id;
            let revision: i64 = sqlx::query_scalar("SELECT revision FROM sessions")
                .fetch_one(service.db())
                .await?;
            let close = |key: &str, attempt: &str, rev| {
                command(
                    key,
                    "dispatch.resolve",
                    rev,
                    json!({"attemptId":attempt,"decision":"closeWithoutRetry","acknowledgeRisk":true}),
                )
            };
            assert!(matches!(
                service
                    .flow
                    .submit(&owner, &close("root", &parent, revision))
                    .await,
                Err(Error::Conflict)
            ));
            service
                .flow
                .submit(&owner, &close("child", &child, revision))
                .await
                .unwrap();
            assert_eq!(
                service
                    .flow
                    .lookup(&owner, id, "begin")
                    .await
                    .unwrap()
                    .state,
                "unknown"
            );
            service
                .flow
                .submit(&owner, &close("root", &parent, revision + 1))
                .await
                .unwrap();
            assert_eq!(
                service.flow.submit(&owner, &follow).await.unwrap().state,
                "closed"
            );
            assert_eq!(peer.calls, 1);
        }
        service.close().await.unwrap();
    }
    Ok(())
}
