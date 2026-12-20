//! Only the digest and ownership coordinates may cross the durable boundary.
use super::{
    Clock, PasswordSession,
    handoff::{Plan, Query},
    projects::ProjectResult,
};

pub(crate) const LIMIT: usize = 32;
pub(crate) const TTL: i64 = 90;
pub(crate) type Token = [u8; 32];

pub(crate) struct Reservation<'a> {
    pub query: &'a Query,
    pub current: &'a Plan,
    pub token: Token,
    pub digest: [u8; 32],
}

pub(crate) trait HoldStore: super::delivery::DeliveryStore {
    async fn reserve_preview(
        &mut self,
        actor: &PasswordSession,
        request: Reservation<'_>,
        clock: &Clock,
    ) -> ProjectResult<i64>;
    async fn release_preview(
        &mut self,
        actor: &PasswordSession,
        session: &str,
        token: Token,
        revision: i64,
        cancel: bool,
        clock: &Clock,
    ) -> ProjectResult<i64>;
    async fn sweep_previews(
        &mut self,
        expected: &[(Token, Token)],
        clock: &Clock,
    ) -> ProjectResult<Vec<Token>>;
}
