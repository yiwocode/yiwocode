//! Direct host entry points. No transport, plugin execution or durable writes.
use super::{PasswordService, PasswordSession};
use crate::{
    authorization::SessionId,
    display::{Channel, DisplayError, Kind, Step, Subscription, Update},
};

impl PasswordService {
    /// Open a source generation for the active binding as its authorized owner.
    /// Replace it on provider changes. Use Channel::reset on process restart.
    pub async fn display_channel(
        &mut self,
        actor: &PasswordSession,
        session: SessionId,
    ) -> Result<Channel, DisplayError> {
        self.flow.display_channel(actor, session).await
    }

    /// Subscribe at an applied event cursor after checking current authority.
    /// Supply the negotiated and authorized intersection of display types.
    /// Drop the old subscription first on reconnect or policy change.
    pub async fn subscribe_display(
        &mut self,
        actor: &PasswordSession,
        channel: &Channel,
        kinds: &[Kind],
        applied: u64,
    ) -> Result<Subscription, DisplayError> {
        self.flow
            .subscribe_display(actor, channel, kinds, applied)
            .await
    }

    /// Process a complete replacement or read under fresh authorization.
    /// Consume the view before releasing the service. Do not queue the result.
    /// Close on revocation. Authorization failure or a conflicting view closes
    /// the subscription, as does cancellation during the authorization read.
    pub async fn display<'a>(
        &'a mut self,
        actor: &PasswordSession,
        channel: &'a Channel,
        subscription: &'a mut Subscription,
        step: Step<'_>,
    ) -> Result<Update<'a>, DisplayError> {
        self.flow.display(actor, channel, subscription, step).await
    }
}
