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
    /// Any current full device login may discover its issuing service.
    pub(crate) async fn server_id(&mut self, actor: &PasswordSession) -> AuthResult<String> {
        self.require_access(actor, actor.binding)?;
        let (server, _) = self.store.authority(actor, &*self.clock).await?;
        Ok(server)
    }

    pub(crate) async fn authorize(
        &mut self,
        actor: &PasswordSession,
        binding: Binding,
        request: Request,
        grants: &Grants<'_>,
    ) -> AuthResult<()> {
        self.require_access(actor, binding)?;
        let (server, role) = self.store.authority(actor, &*self.clock).await?;
        if !actor.permits(&server, role, request, grants) {
            return Err(Failure::Denied(Denial::Invalid));
        }
        Ok(())
    }
}

impl PasswordSession {
    pub(crate) fn permits(
        &self,
        server: &str,
        role: Role,
        request: Request,
        grants: &Grants<'_>,
    ) -> bool {
        grants.server == server
            && grants.user == self.user
            && grants.binding == self.binding
            && grants.login.0.as_slice() == self.login_id
            && role.permits(request, grants)
    }
}
