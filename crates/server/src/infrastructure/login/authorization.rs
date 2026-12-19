//! Read identity and login state from the same SQLite snapshot.

use super::{Store, current_account};
use crate::application::login::authorization::AuthorizationStore;
use crate::application::login::{AuthResult, Clock, Failure, PasswordSession};
use crate::domain::authorization::Role;
use crate::domain::login::Denial;
use sqlx::Connection;

impl AuthorizationStore for Store {
    async fn authority(
        &mut self,
        actor: &PasswordSession,
        clock: &Clock,
    ) -> AuthResult<(String, Role)> {
        let exposure = self.exposure();
        let mut tx = self.0.begin().await?;
        let now = clock()?;
        let account = current_account(&mut tx, actor, now)
            .await?
            .filter(|a| a.policy.permits_device(now, exposure))
            .ok_or(Failure::Denied(Denial::Changed))?;
        let server = sqlx::query_scalar("SELECT server_id FROM server_meta WHERE singleton=1")
            .fetch_one(&mut *tx)
            .await?;
        tx.commit()
            .await
            .map_err(|e| Failure::Commit(Box::new(e)))?;
        Ok((server, account.policy.role))
    }
}
