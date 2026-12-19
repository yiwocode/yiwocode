//! Opaque server-owned write authority. Never accept a lease or native key
//! over the client protocol. Losing the handle leaves the resource occupied.

use super::{
    Clock, Failure, LoginFlow, PasswordSession,
    projects::{Error, ProjectResult},
};
use crate::domain::authorization::SessionId;

pub struct WriterLease {
    pub(crate) session: SessionId,
    pub(crate) login: Vec<u8>,
    pub(crate) holder: [u8; 16],
    pub(crate) generation: i64,
}

impl WriterLease {
    /// Monotonic for this physical native key, including after release.
    pub fn generation(&self) -> i64 {
        self.generation
    }
}

#[derive(Debug, thiserror::Error)]
pub enum WriterError {
    #[error("writer denied")]
    Denied,
    #[error("writer busy or stale")]
    Conflict,
    #[error("writer commit uncertain")]
    Uncertain,
    #[error("writer unavailable")]
    Unavailable,
}

impl From<Error> for WriterError {
    fn from(error: Error) -> Self {
        match error {
            Error::Login(Failure::Denied(_)) | Error::Missing | Error::Forbidden => Self::Denied,
            Error::Login(Failure::Commit(_)) => Self::Uncertain,
            Error::Conflict => Self::Conflict,
            _ => Self::Unavailable,
        }
    }
}

pub(crate) trait WriterStore {
    async fn claim(
        &mut self,
        actor: &PasswordSession,
        id: SessionId,
        clock: &Clock,
    ) -> ProjectResult<WriterLease>;
    async fn advance(
        &mut self,
        actor: &PasswordSession,
        lease: &WriterLease,
        position: i64,
        clock: &Clock,
    ) -> ProjectResult<()>;
    async fn release_writer(&mut self, lease: &WriterLease) -> ProjectResult<()>;
}

impl<S: WriterStore + super::LoginStore> LoginFlow<S> {
    pub(crate) async fn claim(
        &mut self,
        actor: &PasswordSession,
        id: SessionId,
    ) -> ProjectResult<WriterLease> {
        self.require_access(actor, actor.binding)?;
        self.store.claim(actor, id, &*self.clock).await
    }
    pub(crate) async fn advance(
        &mut self,
        actor: &PasswordSession,
        lease: &WriterLease,
        position: i64,
    ) -> ProjectResult<()> {
        self.require_access(actor, actor.binding)?;
        if actor.login_id != lease.login {
            return Err(Error::Forbidden);
        }
        self.store
            .advance(actor, lease, position, &*self.clock)
            .await
    }
}
