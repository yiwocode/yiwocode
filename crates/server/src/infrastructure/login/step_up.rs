//! Proof issuance and password replacement under the SQLite writer lock.

use super::{Store, WINDOW, current_account, mfa, release};
use crate::application::Verifier;
use crate::application::login::mfa::FactorCode;
use crate::application::login::step_up::{RecentAuth, StepUpStore};
use crate::application::login::{Account, Attempt, AuthResult, Clock, Failure, PasswordSession};
use crate::domain::login::{Binding, Client, Denial, Purpose};
use sha2::{Digest, Sha256};
use sqlx::{Connection, SqliteConnection};
use zeroize::Zeroizing;

pub(super) fn client(binding: Binding) -> &'static str {
    match binding.client {
        Client::Web => "web",
        Client::Cli => "cli",
    }
}

pub(super) fn reauth_action(purpose: Purpose) -> &'static str {
    match purpose {
        Purpose::Password => "password.reauth",
        Purpose::MfaEnroll => "mfaEnroll.reauth",
        Purpose::Settings => "settings.reauth",
        Purpose::Role => "role.reauth",
        Purpose::Disable => "disable.reauth",
        Purpose::RevokeDevice => "revokeDevice.reauth",
    }
}

pub(super) fn one(count: u64) -> AuthResult<()> {
    if count != 1 {
        return Err(Failure::InvalidState);
    }
    Ok(())
}

pub(super) async fn record(
    db: &mut SqliteConnection,
    binding: Binding,
    user: Option<&str>,
    now: i64,
    action: &str,
    reason: &str,
    success: bool,
) -> AuthResult<()> {
    let inserted = sqlx::query(
        "INSERT INTO step_up_audit(event_id, recorded_at, server_id, user_id, device_id,
                                   client, action, request_id, outcome, reason)
         SELECT randomblob(16), ?, server_id, ?, ?, ?, ?, randomblob(16), ?, ?
         FROM server_meta WHERE singleton=1",
    )
    .bind(now)
    .bind(user)
    .bind(binding.device.as_slice())
    .bind(client(binding))
    .bind(action)
    .bind(if success { "success" } else { "denied" })
    .bind(reason)
    .execute(db)
    .await?;
    one(inserted.rows_affected())
}

fn purpose_name(purpose: Purpose) -> &'static str {
    match purpose {
        Purpose::Password => "password",
        Purpose::MfaEnroll => "mfaEnroll",
        Purpose::Settings => "settings",
        Purpose::Role => "role",
        Purpose::Disable => "disable",
        Purpose::RevokeDevice => "revokeDevice",
    }
}

/// Consume inside the same transaction as the guarded change and its audit.
pub(super) async fn consume(
    db: &mut SqliteConnection,
    actor: &PasswordSession,
    proof: &RecentAuth,
    now: i64,
    purpose: Purpose,
) -> AuthResult<bool> {
    if authorized(db, actor, proof, now, purpose).await?.is_none() {
        return Ok(false);
    }
    let consumed = sqlx::query("DELETE FROM recent_auth WHERE digest=?")
        .bind(Sha256::digest(proof.secret.as_slice()).as_slice())
        .execute(db)
        .await?;
    one(consumed.rows_affected())?;
    Ok(true)
}

async fn save(
    db: &mut SqliteConnection,
    session: &PasswordSession,
    proof: &RecentAuth,
    purpose: Purpose,
    now: i64,
) -> AuthResult<()> {
    sqlx::query("DELETE FROM recent_auth WHERE expires_at<=?")
        .bind(now)
        .execute(&mut *db)
        .await?;
    let inserted = sqlx::query(
        "INSERT INTO recent_auth(digest, server_id, user_id, credential_version,
                                 login_id, device_id, client, purpose, issued_at, expires_at)
         SELECT ?, server_id, ?, ?, ?, ?, ?, ?, ?, ? FROM server_meta WHERE singleton=1",
    )
    .bind(Sha256::digest(proof.secret.as_slice()).as_slice())
    .bind(&session.user)
    .bind(session.version)
    .bind(&session.login_id)
    .bind(session.binding.device.as_slice())
    .bind(client(session.binding))
    .bind(purpose_name(purpose))
    .bind(now)
    .bind(proof.expires)
    .execute(db)
    .await?;
    one(inserted.rows_affected())
}

// The same predicate guards both preflight and the final write transaction.
pub(super) async fn authorized(
    db: &mut SqliteConnection,
    session: &PasswordSession,
    proof: &RecentAuth,
    now: i64,
    purpose: Purpose,
) -> AuthResult<Option<Account>> {
    if !proof.scope.matches(session) || !session.next().permits(purpose.action()) {
        return Ok(None);
    }
    let valid: bool = sqlx::query_scalar(
        "SELECT EXISTS (SELECT 1 FROM recent_auth
         WHERE digest=? AND server_id=(SELECT server_id FROM server_meta WHERE singleton=1)
         AND user_id=? AND credential_version=? AND login_id=? AND device_id=? AND client=?
         AND purpose=? AND issued_at<=? AND expires_at>? AND expires_at=?)",
    )
    .bind(Sha256::digest(proof.secret.as_slice()).as_slice())
    .bind(&session.user)
    .bind(session.version)
    .bind(&session.login_id)
    .bind(session.binding.device.as_slice())
    .bind(client(session.binding))
    .bind(purpose_name(purpose))
    .bind(now)
    .bind(now)
    .bind(proof.expires)
    .fetch_one(&mut *db)
    .await?;
    if !valid {
        return Ok(None);
    }
    current_account(db, session, now).await
}

async fn update(
    db: &mut SqliteConnection,
    expected: &Account,
    replacement: Verifier,
) -> AuthResult<()> {
    let changed = sqlx::query(
        "UPDATE users SET password_hash=?, credential_version=credential_version+1
         WHERE user_id=? AND credential_version=?",
    )
    .bind(replacement.0.as_str())
    .bind(&expected.id)
    .bind(expected.version)
    .execute(&mut *db)
    .await?;
    one(changed.rows_affected())?;
    let cleared = sqlx::query(
        "UPDATE password_policy SET temporary_until=NULL, consumed_at=NULL
         WHERE user_id=? AND disabled=0",
    )
    .bind(&expected.id)
    .execute(&mut *db)
    .await?;
    one(cleared.rows_affected())?;
    // The writer still holds the lock from authorization. Consume this proof
    // together with every other proof tied to the previous credential.
    mfa::revoke(db, &expected.id).await?;
    let revoked = sqlx::query("DELETE FROM recent_auth WHERE user_id=?")
        .bind(&expected.id)
        .execute(db)
        .await?;
    if revoked.rows_affected() == 0 {
        return Err(Failure::InvalidState);
    }
    Ok(())
}

impl StepUpStore for Store {
    async fn issue(
        &mut self,
        session: &PasswordSession,
        attempt: &Attempt,
        purpose: Purpose,
        verified: bool,
        factor: Option<&FactorCode>,
        clock: &Clock,
    ) -> AuthResult<RecentAuth> {
        let mut secret = Zeroizing::new([0; 32]);
        getrandom::fill(secret.as_mut()).map_err(|e| Failure::Random(Box::new(e)))?;
        let mut tx = self.0.begin_with("BEGIN IMMEDIATE").await?;
        let now = clock()?;
        let current = current_account(&mut tx, session, now).await?;
        let allowed = verified
            && session.next().permits(purpose.action())
            && (attempt.at..attempt.at.saturating_add(WINDOW)).contains(&now)
            && current == attempt.account
            && current.is_some()
            && mfa::verify_active(&mut tx, self.1.as_ref(), session, factor, now).await?;
        let proof = RecentAuth {
            scope: session.scope(),
            secret,
            expires: purpose.deadline(now, session.expires_at()),
        };
        if allowed {
            release(&mut tx, attempt).await?;
            save(&mut tx, session, &proof, purpose, now).await?;
        }
        record(
            &mut tx,
            session.binding,
            Some(&session.user),
            now,
            reauth_action(purpose),
            match (allowed, factor) {
                (false, _) => "invalid_credential",
                (true, Some(FactorCode::Recovery(_))) => "verified_recovery",
                (true, Some(FactorCode::Totp(_))) => "verified_totp",
                (true, None) => "verified",
            },
            allowed,
        )
        .await?;
        tx.commit()
            .await
            .map_err(|e| Failure::Commit(Box::new(e)))?;
        allowed
            .then_some(proof)
            .ok_or(Failure::Denied(Denial::Invalid))
    }

    async fn inspect(
        &mut self,
        session: &PasswordSession,
        proof: &RecentAuth,
        clock: &Clock,
    ) -> AuthResult<Account> {
        let now = clock()?;
        if let Some(current) =
            authorized(&mut self.0, session, proof, now, Purpose::Password).await?
        {
            return Ok(current);
        }
        record(
            &mut self.0,
            session.binding,
            Some(&session.user),
            now,
            "password.change",
            "invalid_proof",
            false,
        )
        .await?;
        Err(Failure::Denied(Denial::Invalid))
    }

    async fn replace(
        &mut self,
        session: &PasswordSession,
        proof: &RecentAuth,
        expected: &Account,
        replacement: Verifier,
        clock: &Clock,
    ) -> AuthResult<()> {
        let mut tx = self.0.begin_with("BEGIN IMMEDIATE").await?;
        let now = clock()?;
        let current = authorized(&mut tx, session, proof, now, Purpose::Password).await?;
        let allowed = current.as_ref() == Some(expected);
        if allowed {
            update(&mut tx, expected, replacement).await?;
        }
        record(
            &mut tx,
            session.binding,
            Some(&session.user),
            now,
            "password.change",
            if allowed { "changed" } else { "invalid_proof" },
            allowed,
        )
        .await?;
        tx.commit()
            .await
            .map_err(|e| Failure::Commit(Box::new(e)))?;
        allowed
            .then_some(())
            .ok_or(Failure::Denied(Denial::Changed))
    }
}
