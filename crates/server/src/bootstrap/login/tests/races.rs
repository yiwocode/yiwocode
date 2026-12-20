//! Stop the single coordinator at explicit transaction and receiver boundaries.
//! Every case reopens a real database with the old worker still in hand.
use super::{
    dispatch::{actor, input, seed},
    queue::{add, request},
    resolution::resolve,
    *,
};
use crate::{
    MockReceiver, StreamEvent,
    application::login::{
        commands::Submission,
        dispatch::{DispatchStore, MockClaim},
        follow_up::{self, NativeQueue, Observation},
        playback::{Output, PlaybackStore, Reply},
        projects::Error,
    },
};
use serde_json::json;
use std::time::Duration;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Work {
    Queue,
    Approval,
    Input,
    FollowUp,
    Steer,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Stop {
    BeforeClaim,
    RevokeClaim,
    AbortAttempt,
    BeforeWrite,
    AbortReceipt,
    AfterReceipt,
}

struct Worker {
    work: Work,
    stop: Stop,
    started: bool,
    receiver: MockReceiver,
    writes: u64,
    receipt: Option<Observation>,
}

impl Iterator for Worker {
    type Item = StreamEvent;
    fn next(&mut self) -> Option<StreamEvent> {
        Some(if std::mem::replace(&mut self.started, true) {
            StreamEvent::TurnInterrupted
        } else {
            StreamEvent::TurnStarted
        })
    }
}

impl Output for Worker {
    fn cancel(&mut self) {}
    fn interactive(&self) -> bool {
        matches!(self.work, Work::Approval | Work::Input)
    }
    fn reply(&mut self, reply: Reply) -> bool {
        match (self.work, reply) {
            (Work::Approval, Reply::Approval(true)) => {}
            (Work::Input, Reply::Input(value)) => assert_eq!(value.as_str(), "answer"),
            _ => panic!("unexpected fixture reply"),
        }
        self.write()
    }
    fn native_queue(&mut self) -> Option<&mut dyn NativeQueue> {
        matches!(self.work, Work::FollowUp | Work::Steer).then_some(self)
    }
}

impl NativeQueue for Worker {
    fn supports_steer(&self) -> bool {
        self.work == Work::Steer
    }
    fn steer(&mut self, job: follow_up::Submission) -> bool {
        assert_eq!(self.work, Work::Steer);
        if !self.write() {
            return false;
        }
        self.receipt = Some(Observation::Applied(job.key));
        true
    }
    fn submit(&mut self, job: follow_up::Submission) -> bool {
        assert_eq!(self.work, Work::FollowUp);
        if !self.write() {
            return false;
        }
        self.receipt = Some(Observation::Accepted(job.key));
        true
    }
    fn observe(&mut self) -> Option<Observation> {
        self.receipt.take()
    }
}

impl Worker {
    fn write(&mut self) -> bool {
        if self.stop == Stop::BeforeWrite {
            return false;
        }
        self.writes += 1;
        true
    }

    async fn prepare(
        &mut self,
        service: &mut PasswordService,
        owner: &PasswordSession,
    ) -> sqlx::Result<(Submission, Option<MockClaim>)> {
        if self.work == Work::Queue {
            let binding: String = sqlx::query_scalar("SELECT binding_id FROM bindings")
                .fetch_one(service.db())
                .await?;
            return Ok((add("subject", 1, &binding), None));
        }
        let start = input("parent");
        let ack = service.flow.submit(owner, &start).await.unwrap();
        let claim = service.claim_mock(start.session).await.unwrap();
        service
            .flow
            .deliver_mock(&claim, &mut self.receiver)
            .await
            .unwrap();
        service
            .flow
            .store
            .advance(&claim, self, &|| Ok(1000))
            .await
            .unwrap();
        let (operation, payload) = if matches!(self.work, Work::FollowUp | Work::Steer) {
            (
                if self.work == Work::Steer {
                    "turn.steer"
                } else {
                    "turn.follow_up"
                },
                json!({"turnId":ack.turn_id,"content":[{"type":"text","text":"next"}]}),
            )
        } else {
            let id: String =
                sqlx::query_scalar("SELECT request_id FROM live_requests WHERE kind=?")
                    .bind(if self.work == Work::Approval {
                        "approval"
                    } else {
                        "input"
                    })
                    .fetch_one(service.db())
                    .await?;
            if self.work == Work::Approval {
                (
                    "approval.respond",
                    json!({"approvalId":id,"decision":"allow"}),
                )
            } else {
                ("input.respond", json!({"inputId":id,"value":"answer"}))
            }
        };
        Ok((
            request("subject", ack.revision, operation, payload),
            Some(claim),
        ))
    }

    async fn deliver(
        &mut self,
        service: &mut PasswordService,
        claim: &MockClaim,
    ) -> sqlx::Result<()> {
        use Stop::*;
        if self.stop == AbortAttempt {
            let trigger = if self.interactive() {
                "CREATE TEMP TRIGGER fault AFTER UPDATE ON interaction_requests WHEN NEW.state='attempting'
                 BEGIN SELECT RAISE(ABORT,'attempt'); END"
            } else {
                "CREATE TEMP TRIGGER fault AFTER INSERT ON dispatch_attempts
                 BEGIN SELECT RAISE(ABORT,'attempt'); END"
            };
            service.db().execute(trigger).await?;
        }
        if self.work == Work::Queue {
            if self.stop == BeforeWrite {
                // Cut the synchronous coordinator just after the durable attempt.
                service
                    .flow
                    .store
                    .attempt(claim, &|| Ok(1000))
                    .await
                    .unwrap();
            } else {
                let sent = service.flow.deliver_mock(claim, &mut self.receiver).await;
                match self.stop {
                    RevokeClaim => assert!(matches!(sent, Err(Error::Forbidden))),
                    AbortAttempt => assert!(matches!(sent, Err(Error::Login(Failure::Storage(_))))),
                    _ => sent.unwrap(),
                }
            }
        } else {
            let sent = service.flow.store.advance(claim, self, &|| Ok(1000)).await;
            match self.stop {
                AbortAttempt => assert!(matches!(sent, Err(Error::Login(Failure::Storage(_))))),
                BeforeWrite => assert!(matches!(sent, Err(Error::Login(Failure::InvalidState)))),
                _ => assert_eq!(sent.unwrap(), self.stop == RevokeClaim),
            }
        }
        if self.stop == AbortReceipt {
            let trigger = match self.work {
                Work::Queue => "CREATE TEMP TRIGGER fault AFTER INSERT ON events WHEN NEW.kind='turn.started'
                    BEGIN SELECT RAISE(ABORT,'receipt'); END",
                Work::FollowUp | Work::Steer => "CREATE TEMP TRIGGER fault AFTER INSERT ON dispatch_audit WHEN NEW.state IN ('dispatched','completed')
                    BEGIN SELECT RAISE(ABORT,'receipt'); END",
                _ => "CREATE TEMP TRIGGER fault AFTER UPDATE ON interaction_requests WHEN NEW.state='completed'
                    BEGIN SELECT RAISE(ABORT,'receipt'); END",
            };
            service.db().execute(trigger).await?;
        }
        if matches!(self.stop, AbortReceipt | AfterReceipt) {
            // Keep a duplicate acknowledgement for the stale worker.
            let delayed = match &self.receipt {
                Some(Observation::Applied(key)) => Some(Observation::Applied(key.clone())),
                Some(Observation::Accepted(key)) => Some(Observation::Accepted(key.clone())),
                _ => None,
            };
            let result = service.flow.store.advance(claim, self, &|| Ok(1000)).await;
            self.receipt = delayed;
            if self.stop == AbortReceipt {
                assert!(matches!(result, Err(Error::Login(Failure::Storage(_)))));
            } else {
                assert!(!result.unwrap());
            }
        }
        Ok(())
    }

    async fn stale(&mut self, service: &mut PasswordService, old: &MockClaim) {
        let mut late = MockReceiver::default();
        assert!(matches!(
            service.flow.deliver_mock(old, &mut late).await,
            Err(Error::Conflict)
        ));
        assert_eq!(late.calls(), 0);
        let pending = self.receipt.is_some();
        let result = service.flow.store.advance(old, self, &|| Ok(1000)).await;
        assert!(matches!(result, Err(Error::Login(Failure::Storage(source)))
            if matches!(source.downcast_ref::<sqlx::Error>(), Some(sqlx::Error::RowNotFound))));
        assert_eq!(self.receipt.is_some(), pending);
    }
}

async fn reconcile(
    service: &mut PasswordService,
    owner: &PasswordSession,
    revoked: &PasswordSession,
    expected: usize,
) -> sqlx::Result<()> {
    let attempts: Vec<String> = sqlx::query_scalar(
        "SELECT a.attempt_id FROM dispatch_attempts a JOIN outbox o USING(command_id)
         JOIN commands c USING(command_id) WHERE o.state='unknown' ORDER BY c.revision DESC",
    )
    .fetch_all(service.db())
    .await?;
    assert_eq!(attempts.len(), expected);
    for (index, attempt) in attempts.iter().enumerate() {
        let revision = sqlx::query_scalar("SELECT revision FROM sessions")
            .fetch_one(service.db())
            .await?;
        let close = resolve(&format!("close-{index}"), attempt, revision);
        assert!(matches!(
            service.flow.submit(revoked, &close).await,
            Err(Error::Login(Failure::Denied(Denial::Changed)))
        ));
        let winner = service.flow.submit(owner, &close).await.unwrap();
        assert_eq!(winner.revision, revision + 1);
        assert_eq!(
            service.flow.submit(owner, &close).await.unwrap().revision,
            winner.revision
        );
        let late = resolve("late", attempt, revision + 1);
        assert!(matches!(
            service.flow.submit(owner, &late).await,
            Err(Error::Conflict)
        ));
    }
    Ok(())
}

async fn scenario(work: Work, stop: Stop) -> sqlx::Result<()> {
    use Stop::*;
    let root = Root::new(&format!("race-{work:?}-{stop:?}"));
    let mut service = root.open().await;
    seed(&mut service).await?;
    let owner = actor(&mut service, 1).await;
    let device = actor(&mut service, 2).await;
    let mut worker = Worker {
        work,
        stop,
        started: false,
        receiver: MockReceiver::default(),
        writes: 0,
        receipt: None,
    };
    let (subject, mut claim) = worker.prepare(&mut service, &owner).await?;
    let session = subject.session;
    // For replies and follow-ups, accepting the command also claims the slot.
    if stop == BeforeClaim && work != Work::Queue {
        let _ = service.flow.logout(&device).await.unwrap();
        assert!(matches!(
            service.flow.submit(&device, &subject).await,
            Err(Error::Login(Failure::Denied(Denial::Changed)))
        ));
    } else {
        service.flow.submit(&device, &subject).await.unwrap();
        if stop == BeforeClaim {
            let _ = service.flow.logout(&device).await.unwrap();
            assert!(matches!(
                service.flow.claim_mock(session).await,
                Err(Error::Forbidden)
            ));
        } else {
            if work == Work::Queue {
                claim = Some(service.claim_mock(session).await.unwrap());
            }
            if stop == RevokeClaim {
                let _ = service.flow.logout(&device).await.unwrap();
            }
            worker
                .deliver(&mut service, claim.as_ref().unwrap())
                .await?;
            if stop != RevokeClaim {
                let _ = service.flow.logout(&device).await.unwrap();
            }
        }
    }
    service.close().await.unwrap();
    let mut service = root.open().await;
    service.flow.recover_mock().await.unwrap();
    // An aborted queue attempt may become eligible again. Its original
    // device was revoked and the new scheduler must discard it.
    if work == Work::Queue && stop == AbortAttempt {
        assert!(matches!(
            service.flow.claim_mock(session).await,
            Err(Error::Forbidden)
        ));
    }
    let attempted = matches!(stop, BeforeWrite | AbortReceipt | AfterReceipt);
    let delivered = matches!(stop, AbortReceipt | AfterReceipt);
    let parent = work != Work::Queue;
    let unknown = usize::from(parent && stop != RevokeClaim)
        + usize::from(
            !worker.interactive() && attempted && !(work == Work::Steer && stop == AfterReceipt),
        );
    assert!(service.flow.store.pending(None).await.unwrap().is_none());
    if let Some(old) = &claim {
        worker.stale(&mut service, old).await;
    }
    // A session handle belongs to its original service. Reauthenticate on
    // both devices so denial proves revocation and not an issuer mismatch.
    if unknown != 0 {
        let owner = actor(&mut service, 1).await;
        let revoked = actor(&mut service, 2).await;
        let _ = service.flow.logout(&revoked).await.unwrap();
        reconcile(&mut service, &owner, &revoked, unknown).await?;
        worker.stale(&mut service, claim.as_ref().unwrap()).await;
    }
    service.flow.recover_mock().await.unwrap();
    assert!(service.flow.store.pending(None).await.unwrap().is_none());
    let (attempts, replies, receipts, closes, audits, leases): (u64, u64, u64, u64, u64, u64) =
        sqlx::query_as(
            "SELECT
            (SELECT count(*) FROM dispatch_attempts),
            (SELECT count(*) FROM interaction_requests WHERE attempted_at IS NOT NULL),
            (SELECT count(*) FROM interaction_requests WHERE state='completed')+
            (SELECT count(*) FROM dispatch_audit WHERE state IN ('dispatched','completed'))+
            (SELECT count(*) FROM events WHERE kind='turn.started'),
            (SELECT count(*) FROM dispatch_resolutions),
            (SELECT count(*) FROM dispatch_audit WHERE state='closed'),
            (SELECT count(*) FROM native_leases WHERE holder IS NOT NULL)",
        )
        .fetch_one(service.db())
        .await?;
    assert_eq!(
        (attempts, replies),
        (
            u64::from(parent) + u64::from(!worker.interactive() && attempted),
            u64::from(worker.interactive() && attempted)
        )
    );
    assert_eq!(
        receipts,
        u64::from(parent) + u64::from(stop == AfterReceipt)
    );
    assert_eq!(
        (closes, audits, leases),
        (unknown as u64, unknown as u64, 0)
    );
    assert_eq!(worker.receiver.calls(), u64::from(parent || delivered));
    assert_eq!(worker.writes, u64::from(parent && delivered));
    if worker.interactive() {
        let state: String =
            sqlx::query_scalar("SELECT state FROM interaction_requests WHERE kind=?")
                .bind(if work == Work::Approval {
                    "approval"
                } else {
                    "input"
                })
                .fetch_one(service.db())
                .await?;
        assert_eq!(
            state,
            match stop {
                AfterReceipt => "completed",
                BeforeWrite | AbortReceipt => "unknown",
                _ => "cancelled",
            }
        );
    }
    service.close().await.unwrap();
    Ok(())
}

#[tokio::test(flavor = "current_thread")]
async fn dispatch_fault_matrix() -> sqlx::Result<()> {
    use Stop::*;
    for work in [
        Work::Queue,
        Work::Approval,
        Work::Input,
        Work::FollowUp,
        Work::Steer,
    ] {
        for stop in [
            BeforeClaim,
            RevokeClaim,
            AbortAttempt,
            BeforeWrite,
            AbortReceipt,
            AfterReceipt,
        ] {
            eprintln!("testing {work:?} at {stop:?}");
            tokio::time::timeout(Duration::from_secs(30), scenario(work, stop))
                .await
                .unwrap()?;
        }
    }
    Ok(())
}
