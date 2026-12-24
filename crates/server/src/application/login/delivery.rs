//! Commit an attempt before a bounded write to a freshly verified receiver. The caller serializes
//! authorization through the start of delivery. A missing result always
//! means unknown, including cancellation at either commit boundary.
use super::{
    Clock, LoginFlow, PasswordSession,
    commands::{Receipt, Submission},
    holds::Reservation,
    projects::ProjectResult,
};
use sha2::{Digest, Sha256};
use std::time::Instant;

pub(crate) struct Confirmation<'a> {
    pub request: Reservation<'a>,
    pub command: &'a Submission,
    pub deadline: Instant,
    pub expires: i64,
}

pub(crate) struct Capture {
    pub digest: [u8; 32],
    pub bytes: i64,
}

impl Capture {
    pub(crate) fn of(data: &[u8]) -> Self {
        Self {
            digest: Sha256::digest(data).into(),
            bytes: data.len() as i64,
        }
    }
}

pub(crate) struct Binding {
    pub id: String,
    pub directory: String,
    pub effort: String,
    pub answer: [u8; 32],
}

pub(crate) enum Outcome {
    Native(Capture, Binding),
    Uncertain,
    Accepted(Capture),
    Rejected,
    Unknown(Capture),
}

pub(crate) type Receive = fn(&[u8]) -> Outcome;

pub(crate) enum Stage {
    Prepare,
    Write,
    Observe,
}

pub(crate) trait DeliveryStore {
    fn receiver_failure(stage: Stage, cause: &super::projects::Error);
    type Launch;
    type Receiver;
    async fn launch_plan(
        &mut self,
        query: &super::handoff::Query,
        limits: crate::MockLimits,
    ) -> ProjectResult<Self::Launch>;
    async fn open_receiver(plan: Self::Launch) -> ProjectResult<Self::Receiver>;
    async fn write_receiver(
        receiver: &mut Self::Receiver,
        text: &str,
        attempt: &str,
    ) -> ProjectResult<()>;
    async fn observe_receiver(receiver: Self::Receiver, sent: Capture) -> ProjectResult<Outcome>;

    async fn begin_transfer(
        &mut self,
        actor: &PasswordSession,
        confirmation: &Confirmation<'_>,
        expected: Capture,
        clock: &Clock,
    ) -> ProjectResult<Receipt>;
    async fn finish_transfer(
        &mut self,
        attempt: &str,
        outcome: Outcome,
        clock: &Clock,
    ) -> ProjectResult<()>;
}

impl<S: DeliveryStore + super::LoginStore> LoginFlow<S> {
    // Hold the authorization gate through the write, but release it during the model response.
    pub(crate) async fn start_native(
        &mut self,
        actor: &PasswordSession,
        confirmation: Confirmation<'_>,
        text: &str,
        mut receiver: Option<S::Receiver>,
    ) -> ProjectResult<(Receipt, Option<S::Receiver>)> {
        self.require_access(actor, actor.binding)?;
        if confirmation.request.query.native.is_none() {
            return Err(super::projects::Error::Invalid);
        }
        let receipt = self
            .store
            .begin_transfer(
                actor,
                &confirmation,
                Capture::of(text.as_bytes()),
                &*self.clock,
            )
            .await?;
        let outcome = if let Some(process) = receiver.as_mut()
            && (self.clock)().map_err(|e| super::Failure::Commit(Box::new(e)))?
                < confirmation.expires
            && Instant::now() < confirmation.deadline
        {
            match S::write_receiver(process, text, &receipt.turn_id).await {
                Ok(()) => return Ok((receipt, receiver)),
                Err(error) => {
                    S::receiver_failure(Stage::Write, &error);
                    Outcome::Uncertain
                }
            }
        } else {
            Outcome::Rejected
        };
        self.settle(&receipt.turn_id, outcome).await?;
        Ok((receipt, None))
    }

    pub(crate) async fn settle(&mut self, attempt: &str, outcome: Outcome) -> ProjectResult<()> {
        self.store
            .finish_transfer(attempt, outcome, &*self.clock)
            .await
            .map_err(|e| super::Failure::Commit(Box::new(e)).into())
    }

    pub(crate) async fn deliver(
        &mut self,
        actor: &PasswordSession,
        confirmation: Confirmation<'_>,
        bytes: &[u8],
        receive: Receive,
    ) -> ProjectResult<Receipt> {
        self.require_access(actor, actor.binding)?;
        if confirmation.request.query.native.is_some() {
            return Err(super::projects::Error::Invalid);
        }
        let receipt = self
            .store
            .begin_transfer(actor, &confirmation, Capture::of(bytes), &*self.clock)
            .await?;
        // No await or external I/O between the committed fence and the
        // bounded local receiver. Never retry if the second write fails.
        let outcome = if (self.clock)().map_err(|e| super::Failure::Commit(Box::new(e)))?
            >= confirmation.expires
            || Instant::now() >= confirmation.deadline
        {
            Outcome::Rejected
        } else {
            receive(bytes)
        };
        self.store
            .finish_transfer(&receipt.turn_id, outcome, &*self.clock)
            .await
            .map_err(|e| super::Failure::Commit(Box::new(e)))?;
        Ok(receipt)
    }
}
