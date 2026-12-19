//! Bind server-owned resource facts to a fresh account and device decision.

use super::{AuthResult, Clock, Failure, LoginFlow, LoginStore, PasswordSession};
use crate::domain::authorization::{Grants, Request, Role};
use crate::domain::login::{Binding, Denial};

pub(crate) trait AuthorizationStore: LoginStore {
    /// Read the server and role together with the current device and account checks.
    async fn authority(
        &mut self,
        actor: &PasswordSession,
        clock: &Clock,
    ) -> AuthResult<(String, Role)>;
}

impl<S: AuthorizationStore> LoginFlow<S> {
    pub(crate) async fn authorize(
        &mut self,
        actor: &PasswordSession,
        binding: Binding,
        request: Request,
        grants: &Grants<'_>,
    ) -> AuthResult<()> {
        self.require_access(actor, binding)?;
        let (server, role) = self.store.authority(actor, &*self.clock).await?;
        if grants.server != server
            || grants.user != actor.user
            || grants.binding != binding
            || grants.login.0.as_slice() != actor.login_id
            || !role.permits(request, grants)
        {
            return Err(Failure::Denied(Denial::Invalid));
        }
        Ok(())
    }
}
