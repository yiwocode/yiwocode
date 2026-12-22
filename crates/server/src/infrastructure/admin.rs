//! Local ownership, credential hashing and atomic administrator maintenance.
mod recovery;

use super::data;
use crate::application::{AdminError, AdminResult, AdminStore, Verifier};
use crate::domain::{self, Password};
use argon2::{Argon2, password_hash::PasswordHasher};
use sqlx::{Connection, SqliteConnection};
use std::path::Path;
use zeroize::Zeroizing;

pub(super) const SCHEMA: &str = include_str!("database/001_admin.sql");

pub(crate) fn hash(password: Password) -> AdminResult<Verifier> {
    let encoded = Argon2::default()
        .hash_password(password.bytes())
        .map_err(|e| AdminError::Hash(Box::new(e)))?;
    Ok(Verifier(Zeroizing::new(encoded.to_string())))
}

/// Initialization requires the exclusive instance lock. This decision remains
/// valid until shutdown because no remote route can initialize the instance.
pub(crate) async fn initialized_id(db: &mut SqliteConnection) -> AdminResult<Option<String>> {
    Ok(sqlx::query_scalar(
        "SELECT m.server_id FROM bootstrap_audit b
         JOIN users u ON u.user_id=b.created_user_id
         JOIN server_meta m ON m.singleton=1 AND m.server_id=b.server_id
         WHERE b.result='created' AND b.action='admin.init' LIMIT 1",
    )
    .fetch_optional(db)
    .await?)
}

pub(crate) struct LocalStore<'a> {
    pub(crate) db: &'a mut SqliteConnection,
    pub(crate) root: &'a Path,
}

impl From<sqlx::Error> for AdminError {
    fn from(error: sqlx::Error) -> Self {
        Self::Storage(Box::new(error))
    }
}

impl AdminStore for LocalStore<'_> {
    async fn check(&mut self) -> AdminResult<()> {
        self.attempt(None).await
    }

    async fn create_once(&mut self, verifier: Verifier) -> AdminResult<()> {
        self.attempt(Some(verifier)).await
    }
}

impl LocalStore<'_> {
    // Both checks run under the directory lock. Never hold a transaction
    // while waiting for the password or computing the verifier.
    async fn attempt(&mut self, verifier: Option<Verifier>) -> AdminResult<()> {
        data::verify_owner(self.root).map_err(|e| AdminError::Owner(Box::new(e)))?;
        let mut tx = self.db.begin_with("BEGIN IMMEDIATE").await?;
        let (accounts, previous): (bool, bool) = sqlx::query_as(
            "SELECT EXISTS (SELECT 1 FROM users),
                    EXISTS (SELECT 1 FROM bootstrap_audit WHERE result='created')",
        )
        .fetch_one(&mut *tx)
        .await?;
        let decision = domain::first_admin(accounts, previous);
        let (result, reason, created) = match (&decision, verifier) {
            (Err(_), _) => ("denied", "already_initialized", None),
            (Ok(()), None) => {
                tx.rollback().await?;
                return Ok(());
            }
            (Ok(()), Some(verifier)) => {
                let id: String = sqlx::query_scalar(
                    "INSERT INTO users(user_id, normalized_name, role, password_hash, credential_version)
                     VALUES (lower(hex(randomblob(16))), 'admin', 'Admin', ?, 1) RETURNING user_id",
                )
                .bind(verifier.0.as_str())
                .fetch_one(&mut *tx)
                .await?;
                let policy = sqlx::query("INSERT INTO password_policy(user_id) VALUES (?)")
                    .bind(&id)
                    .execute(&mut *tx)
                    .await?;
                if policy.rows_affected() != 1 {
                    return Err(AdminError::InvalidState);
                }
                ("created", "first_admin", Some(id))
            }
        };
        let saved = sqlx::query(
            "INSERT INTO bootstrap_audit(event_id, server_id, action, resource_type, request_id,
                                         result, reason, created_user_id)
             SELECT lower(hex(randomblob(16))), server_id, 'admin.init', 'server',
                    lower(hex(randomblob(16))), ?, ?, ?
             FROM server_meta WHERE singleton=1",
        )
        .bind(result)
        .bind(reason)
        .bind(created)
        .execute(&mut *tx)
        .await?;
        if saved.rows_affected() != 1 {
            return Err(AdminError::InvalidState);
        }
        tx.commit()
            .await
            .map_err(|e| AdminError::Commit(Box::new(e)))?;
        decision.map_err(AdminError::from)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use argon2::password_hash::{PasswordVerifier, phc::PasswordHash};

    #[test]
    fn admin_hash_is_salted_and_verifiable() {
        let create = || {
            let make = || Zeroizing::new("private-secret-fixture".to_owned());
            hash(Password::confirmed(make(), make()).unwrap()).unwrap()
        };
        let first = create();
        assert!(first.0 != create().0);
        let encoded = PasswordHash::new(&first.0).unwrap();
        let engine = Argon2::default();
        engine
            .verify_password(b"private-secret-fixture", &encoded)
            .unwrap();
        assert!(engine.verify_password(b"wrong", &encoded).is_err());
    }
}
