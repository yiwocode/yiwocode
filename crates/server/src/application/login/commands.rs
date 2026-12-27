//! A retry is an authenticated operation. The transport never determines
//! whether another device may receive a stored acknowledgement.

use super::{
    Clock, LoginFlow, PasswordSession,
    projects::{Error, ProjectResult},
    sessions::SessionStore,
};
use crate::domain::authorization::SessionId;
use zeroize::Zeroizing;

pub(crate) enum Queue {
    Add { binding: String },
    Update { entry: String },
    Cancel { entry: String },
}

pub(crate) enum Intent {
    Confirm {
        preview: String,
    },
    Live {
        turn: String,
        action: super::follow_up::LiveAction,
    },
    Respond {
        id: String,
        approval: bool,
    },
    Queue(Queue),
    Composed(Option<Box<super::composer::Scope>>),
    /// Plain text with an effort outside the Mock vocabulary. Validate
    /// against the authorized native binding before admitting it.
    NativeEffort,
    Subagent,
    NativeChoice(yiwocode_protocol::native::turn::Choice),
    TextStart(Option<crate::domain::profiles::Overrides>),
    Interrupt {
        turn: String,
    },
    CloseWithoutRetry {
        attempt: String,
    },
    Unsupported,
}

pub(crate) struct Submission {
    pub session: SessionId,
    pub request: String,
    pub expected_revision: i64,
    pub intent: Intent,
    pub canonical: Zeroizing<Vec<u8>>,
    pub device_bound: bool,
    /// Bound inside the service after reauthorization. Never deserialized.
    pub checked_binding: Option<String>,
}

pub(crate) struct Receipt {
    pub attempt: Option<super::dispatch::Attempt>,
    pub request_id: String,
    pub operation: String,
    pub revision: i64,
    pub turn_id: String,
    pub state: String,
}

pub(crate) trait CommandStore: SessionStore {
    type Verification;
    async fn validation(
        &mut self,
        actor: &PasswordSession,
        command: &Submission,
        clock: &Clock,
    ) -> ProjectResult<Self::Verification>;
    async fn verify(input: Self::Verification) -> ProjectResult<super::composer::Scope>;
    async fn context_plan(
        &mut self,
        actor: &PasswordSession,
        session: SessionId,
        clock: &Clock,
    ) -> ProjectResult<super::composer::Plan>;
    async fn receipt(
        &mut self,
        actor: &PasswordSession,
        session: SessionId,
        request: &str,
        submission: Option<&Submission>,
        limits: crate::MockLimits,
        clock: &Clock,
    ) -> ProjectResult<Receipt>;
}

impl<S: CommandStore> LoginFlow<S> {
    pub(crate) async fn submit(
        &mut self,
        actor: &PasswordSession,
        input: &Submission,
    ) -> ProjectResult<Receipt> {
        self.receipt(actor, input.session, &input.request, Some(input))
            .await
    }

    pub(crate) async fn lookup(
        &mut self,
        actor: &PasswordSession,
        session: SessionId,
        request: &str,
    ) -> ProjectResult<Receipt> {
        self.receipt(actor, session, request, None).await
    }

    async fn receipt(
        &mut self,
        actor: &PasswordSession,
        session: SessionId,
        request: &str,
        input: Option<&Submission>,
    ) -> ProjectResult<Receipt> {
        self.require_access(actor, actor.binding)?;
        if !valid_request_id(request) {
            return Err(Error::Invalid);
        }
        self.store
            .receipt(actor, session, request, input, self.limits, &*self.clock)
            .await
    }
}

pub(crate) fn valid_request_id(request: &str) -> bool {
    !request.is_empty()
        && request.len() <= 128
        && request
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.' | b'~'))
        && !matches!(request, "." | "..")
}
