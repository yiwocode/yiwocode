//! One blind, synchronous in-process receiver. The caller serializes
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

pub(crate) enum Outcome {
    Accepted(Capture),
    Rejected,
    Unknown(Capture),
}

pub(crate) type Receive = fn(&[u8]) -> Outcome;

pub(crate) trait DeliveryStore {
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
    pub(crate) async fn deliver(
        &mut self,
        actor: &PasswordSession,
        confirmation: Confirmation<'_>,
        bytes: &[u8],
        receive: Receive,
    ) -> ProjectResult<Receipt> {
        self.require_access(actor, actor.binding)?;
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
