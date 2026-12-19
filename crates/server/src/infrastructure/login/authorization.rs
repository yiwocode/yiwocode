//! Read identity and login state from the same SQLite snapshot.

use super::{Store, current_account};
use crate::application::login::authorization::AuthorizationStore;
use crate::application::login::{AuthResult, Clock, Failure, PasswordSession};
use crate::domain::authorization::Role;
use crate::domain::login::{Denial, Exposure};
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
        let authority = current_authority(&mut tx, actor, now, exposure).await?;
        tx.commit()
            .await
            .map_err(|e| Failure::Commit(Box::new(e)))?;
        Ok(authority)
    }
}

pub(super) async fn current_authority(
    db: &mut sqlx::SqliteConnection,
    actor: &PasswordSession,
    now: i64,
    exposure: Exposure,
) -> AuthResult<(String, Role)> {
    let account = current_account(db, actor, now)
        .await?
        .filter(|a| a.policy.permits_device(now, exposure))
        .ok_or(Failure::Denied(Denial::Changed))?;
    let server = sqlx::query_scalar("SELECT server_id FROM server_meta WHERE singleton=1")
        .fetch_one(db)
        .await?;
    Ok((server, account.policy.role))
}
