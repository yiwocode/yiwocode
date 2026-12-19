//! Resolve the original administrator by the immutable bootstrap record.

use super::LocalStore;
use crate::application::login::Account;
use crate::application::recovery::RecoveryStore;
use crate::application::{AdminError, AdminResult, Verifier};
use crate::infrastructure::{data, login};
use sqlx::{Connection, Sqlite, SqliteConnection, Transaction};

impl LocalStore<'_> {
    async fn begin_recovery(&mut self) -> AdminResult<(Transaction<'_, Sqlite>, Account)> {
        data::verify_owner(self.root).map_err(|e| AdminError::Owner(Box::new(e)))?;
        let mut tx = self.db.begin_with("BEGIN IMMEDIATE").await?;
        let id: Option<String> = sqlx::query_scalar(
            "SELECT created_user_id FROM bootstrap_audit
             WHERE result='created' AND server_id=(SELECT server_id FROM server_meta WHERE singleton=1)",
        )
        .fetch_optional(&mut *tx)
        .await?;
        let target = login::account(&mut *tx, None, id.as_deref())
            .await
            .map_err(|e| AdminError::Storage(Box::new(e)))?;
        match target {
            Some(account) if account.policy.can_recover_admin() => Ok((tx, account)),
            _ => {
                record(tx, id.as_deref(), false).await?;
                Err(AdminError::RecoveryDenied)
            }
        }
    }
}

impl RecoveryStore for LocalStore<'_> {
    async fn recovery_target(&mut self) -> AdminResult<Account> {
        let (tx, target) = self.begin_recovery().await?;
        tx.rollback().await?;
        Ok(target)
    }

    async fn finish_recovery(
        &mut self,
        expected: &Account,
        replacement: Option<Verifier>,
    ) -> AdminResult<()> {
        let (mut tx, current) = self.begin_recovery().await?;
        let Some(next) = replacement.filter(|_| current == *expected) else {
            record(tx, Some(&current.id), false).await?;
            return Err(AdminError::RecoveryDenied);
        };
        reset(&mut tx, &current, next).await?;
        record(tx, Some(&current.id), true).await
    }
}

async fn reset(db: &mut SqliteConnection, target: &Account, next: Verifier) -> AdminResult<()> {
    let version = target
        .version
        .checked_add(1)
        .ok_or(AdminError::InvalidState)?;
    let updated = sqlx::query(
        "UPDATE users SET password_hash=?, credential_version=?
         WHERE user_id=? AND credential_version=? AND role='Admin'",
    )
    .bind(next.0.as_str())
    .bind(version)
    .bind(&target.id)
    .bind(target.version)
    .execute(&mut *db)
    .await?;
    let policy = sqlx::query(
        "UPDATE password_policy SET temporary_until=NULL, consumed_at=NULL, enroll_required=?
         WHERE user_id=? AND disabled=0",
    )
    .bind(target.policy.enroll_required || target.policy.has_factor)
    .bind(&target.id)
    .execute(&mut *db)
    .await?;
    if updated.rows_affected() != 1 || policy.rows_affected() != 1 {
        return Err(AdminError::InvalidState);
    }
    for statement in [
        "DELETE FROM recent_auth WHERE user_id=?",
        "DELETE FROM mfa_challenges WHERE user_id=?",
        "DELETE FROM mfa_recovery WHERE user_id=?",
        "DELETE FROM mfa_factors WHERE user_id=?",
        "UPDATE device_families SET revoked_at=unixepoch() WHERE user_id=? AND revoked_at IS NULL",
    ] {
        sqlx::query(statement)
            .bind(&target.id)
            .execute(&mut *db)
            .await?;
    }
    Ok(())
}

async fn record(
    mut tx: Transaction<'_, Sqlite>,
    target: Option<&str>,
    success: bool,
) -> AdminResult<()> {
    let saved = sqlx::query(
        "INSERT INTO recovery_audit(event_id,recorded_at,server_id,user_id,action,request_id,outcome,reason)
         SELECT randomblob(16),unixepoch(),server_id,?,'admin.recover',randomblob(16),?,?
         FROM server_meta WHERE singleton=1",
    )
    .bind(target)
    .bind(if success { "success" } else { "denied" })
    .bind(if success { "recovered" } else { "denied" })
    .execute(&mut *tx).await?;
    if saved.rows_affected() != 1 {
        return Err(AdminError::InvalidState);
    }
    tx.commit()
        .await
        .map_err(|e| AdminError::Commit(Box::new(e)))
}
