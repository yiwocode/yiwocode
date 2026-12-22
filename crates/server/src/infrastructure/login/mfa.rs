//! Transactional challenge verification. The immutable login binds the issuer,
//! device and client. Its random ID links that context to one durable challenge.

mod secrets;

use super::step_up::{authorized, client, one};
use super::{Protection, Store, WINDOW, consume_temporary, current_account, release};
use crate::application::login::mfa::{Enrollment, FactorCode, FactorStore, RecoveryCodes};
use crate::application::login::step_up::RecentAuth;
use crate::application::login::{Account, Attempt, AuthResult, Clock, Failure, PasswordSession};
use crate::domain::login::{Action, Denial, Next, Purpose};
use sha2::{Digest, Sha256};
use sqlx::{Connection, SqliteConnection};

async fn server(db: &mut SqliteConnection) -> AuthResult<String> {
    Ok(
        sqlx::query_scalar("SELECT server_id FROM server_meta WHERE singleton=1")
            .fetch_one(db)
            .await?,
    )
}

async fn audit(
    db: &mut SqliteConnection,
    login: &PasswordSession,
    action: &str,
    now: i64,
    success: bool,
    reason: &str,
) -> AuthResult<()> {
    let inserted = sqlx::query(
        "INSERT INTO mfa_audit(event_id,recorded_at,server_id,user_id,device_id,client,action,request_id,outcome,reason)
         SELECT randomblob(16),?,server_id,?,?,?,?,randomblob(16),?,? FROM server_meta WHERE singleton=1")
        .bind(now)
        .bind(&login.user)
        .bind(login.binding.device.as_slice())
        .bind(client(login.binding))
        .bind(action)
        .bind(if success { "success" } else { "denied" })
        .bind(if success { reason } else { "invalid_or_stale" })
        .execute(db).await?;
    one(inserted.rows_affected())
}

pub(super) async fn revoke(db: &mut SqliteConnection, user: &str) -> AuthResult<()> {
    sqlx::query("DELETE FROM mfa_challenges WHERE user_id=?")
        .bind(user)
        .execute(db)
        .await?;
    Ok(())
}

async fn cleanup(db: &mut SqliteConnection, now: i64) -> AuthResult<()> {
    sqlx::query("DELETE FROM mfa_challenges WHERE expires_at<=?")
        .bind(now)
        .execute(db)
        .await?;
    Ok(())
}

pub(super) async fn challenge(
    db: &mut SqliteConnection,
    user: &Account,
    login: &[u8],
    now: i64,
) -> AuthResult<()> {
    cleanup(db, now).await?;
    let deadline = now.saturating_add(Next::VerifyMfa.lifetime());
    let expires = user
        .policy
        .temporary_until
        .map_or(deadline, |t| t.min(deadline));
    let inserted = sqlx::query(
        "INSERT INTO mfa_challenges(challenge_id,login_id,user_id,credential_version,kind,issued_at,expires_at)
         VALUES(?,?,?,?,'login',?,?)")
        .bind(login)
        .bind(login)
        .bind(&user.id)
        .bind(user.version)
        .bind(now)
        .bind(expires)
        .execute(db).await?;
    one(inserted.rows_affected())
}

// A failed code consumes one try. An expired, stale or unrelated challenge
// cannot provide a seed or authorize a factor check.
async fn claim(
    db: &mut SqliteConnection,
    login: &PasswordSession,
    attempt: &Attempt,
    enrollment: Option<&Enrollment>,
    now: i64,
) -> AuthResult<bool> {
    let (action, kind, id) = match enrollment {
        Some(e) if !e.scope.matches(login) => return Ok(false),
        Some(e) => (Action::VerifyEnrollment, "enroll", &e.id),
        None => (Action::VerifyMfa, "login", &login.login_id),
    };
    let current = current_account(db, login, now).await?;
    if !login.next().permits(action)
        || !(attempt.at..attempt.at.saturating_add(WINDOW)).contains(&now)
        || current != attempt.account
        || current.is_none()
    {
        return Ok(false);
    }
    let updated = sqlx::query(
        "UPDATE mfa_challenges SET attempts=attempts+1
         WHERE challenge_id=? AND login_id=? AND user_id=? AND credential_version=? AND kind=?
         AND issued_at<=? AND expires_at>? AND attempts<5",
    )
    .bind(id)
    .bind(&login.login_id)
    .bind(&login.user)
    .bind(login.version)
    .bind(kind)
    .bind(now)
    .bind(now)
    .execute(db)
    .await?;
    Ok(updated.rows_affected() == 1)
}

// Both login and step-up consume the same TOTP counter or recovery digest
// while holding the writer lock. No factor may be substituted for enrollment.
pub(super) async fn verify_active(
    db: &mut SqliteConnection,
    protection: Option<&Protection>,
    login: &PasswordSession,
    code: Option<&FactorCode>,
    now: i64,
) -> AuthResult<bool> {
    let sealed: Option<Vec<u8>> =
        sqlx::query_scalar("SELECT sealed FROM mfa_factors WHERE user_id=?")
            .bind(&login.user)
            .fetch_optional(&mut *db)
            .await?;
    let (sealed, code) = match (sealed, code) {
        (None, None) => return Ok(true),
        (Some(sealed), Some(code)) => (sealed, code),
        _ => return Ok(false),
    };
    let context = format!("active:{}:{}", server(db).await?, login.user);
    let secret = secrets::open(protection.ok_or(Failure::InvalidState)?, &sealed, &context)?;
    let result = match code {
        FactorCode::Totp(code) => {
            let Some(step) = secrets::check(secret, code, now)? else {
                return Ok(false);
            };
            sqlx::query("UPDATE mfa_factors SET last_step=? WHERE user_id=? AND last_step<?")
                .bind(step)
                .bind(&login.user)
                .bind(step)
                .execute(db)
                .await?
        }
        FactorCode::Recovery(code) => {
            if code.len() != 32 {
                return Ok(false);
            }
            sqlx::query("DELETE FROM mfa_recovery WHERE user_id=? AND digest=?")
                .bind(&login.user)
                .bind(Sha256::digest(code.as_bytes()).as_slice())
                .execute(db)
                .await?
        }
    };
    Ok(result.rows_affected() == 1)
}

async fn activate(
    db: &mut SqliteConnection,
    login: &PasswordSession,
    sealed: &[u8],
    step: i64,
    codes: &RecoveryCodes,
) -> AuthResult<()> {
    let changed = sqlx::query(
        "UPDATE users SET credential_version=credential_version+1
        WHERE user_id=? AND credential_version=?",
    )
    .bind(&login.user)
    .bind(login.version)
    .execute(&mut *db)
    .await?;
    one(changed.rows_affected())?;
    let cleared =
        sqlx::query("UPDATE password_policy SET enroll_required=0 WHERE user_id=? AND disabled=0")
            .bind(&login.user)
            .execute(&mut *db)
            .await?;
    one(cleared.rows_affected())?;
    let active = sqlx::query(
        "INSERT INTO mfa_factors(user_id,sealed,last_step) VALUES(?,?,?)
        ON CONFLICT(user_id) DO UPDATE SET sealed=excluded.sealed,last_step=excluded.last_step",
    )
    .bind(&login.user)
    .bind(sealed)
    .bind(step)
    .execute(&mut *db)
    .await?;
    one(active.rows_affected())?;
    sqlx::query("DELETE FROM mfa_recovery WHERE user_id=?")
        .bind(&login.user)
        .execute(&mut *db)
        .await?;
    for code in &codes.0 {
        let inserted = sqlx::query("INSERT INTO mfa_recovery(user_id,digest) VALUES(?,?)")
            .bind(&login.user)
            .bind(Sha256::digest(code.as_bytes()).as_slice())
            .execute(&mut *db)
            .await?;
        one(inserted.rows_affected())?;
    }
    sqlx::query("DELETE FROM recent_auth WHERE user_id=?")
        .bind(&login.user)
        .execute(&mut *db)
        .await?;
    revoke(db, &login.user).await
}

impl FactorStore for Store {
    async fn disable_factor(
        &mut self,
        actor: &PasswordSession,
        attempt: &Attempt,
        verified: bool,
        factor: &FactorCode,
        clock: &Clock,
    ) -> AuthResult<()> {
        let mut tx = self.0.begin_with("BEGIN IMMEDIATE").await?;
        let now = clock()?;
        let current = current_account(&mut tx, actor, now).await?;
        let allowed = verified
            && actor.generation.is_some()
            && actor.next() == Next::Authenticated
            && actor.has_factor()
            && current.is_some()
            && current == attempt.account
            && (attempt.at..attempt.at.saturating_add(WINDOW)).contains(&now)
            && verify_active(&mut tx, self.1.as_ref(), actor, Some(factor), now).await?;
        if allowed {
            let updated = sqlx::query("UPDATE users SET credential_version=credential_version+1 WHERE user_id=? AND credential_version=?")
                .bind(&actor.user).bind(actor.version).execute(&mut *tx).await?;
            one(updated.rows_affected())?;
            sqlx::query("DELETE FROM mfa_recovery WHERE user_id=?")
                .bind(&actor.user)
                .execute(&mut *tx)
                .await?;
            let removed = sqlx::query("DELETE FROM mfa_factors WHERE user_id=?")
                .bind(&actor.user)
                .execute(&mut *tx)
                .await?;
            one(removed.rows_affected())?;
            let cleared = sqlx::query(
                "UPDATE password_policy SET enroll_required=0 WHERE user_id=? AND disabled=0",
            )
            .bind(&actor.user)
            .execute(&mut *tx)
            .await?;
            one(cleared.rows_affected())?;
            sqlx::query("DELETE FROM recent_auth WHERE user_id=?")
                .bind(&actor.user)
                .execute(&mut *tx)
                .await?;
            revoke(&mut tx, &actor.user).await?;
            release(&mut tx, attempt).await?;
        }
        audit(&mut tx, actor, "mfa.confirm", now, allowed, "disabled").await?;
        tx.commit()
            .await
            .map_err(|e| Failure::Commit(Box::new(e)))?;
        if allowed {
            Ok(())
        } else {
            Err(Failure::Denied(Denial::Invalid))
        }
    }

    async fn enroll(
        &mut self,
        login: &PasswordSession,
        proof: &RecentAuth,
        clock: &Clock,
    ) -> AuthResult<Enrollment> {
        let protection = self.1.as_ref().ok_or(Failure::InvalidState)?;
        let secret = secrets::generate()?;
        let mut tx = self.0.begin_with("BEGIN IMMEDIATE").await?;
        let now = clock()?;
        let current = authorized(&mut tx, login, proof, now, Purpose::MfaEnroll).await?;
        let result = if let Some(user) = current {
            cleanup(&mut tx, now).await?;
            let server = server(&mut tx).await?;
            let sealed = secrets::seal(
                protection,
                &secret,
                &format!("pending:{server}:{}", user.id),
            )?;
            let expires = now.saturating_add(300).min(login.expires_at());
            let removed = sqlx::query("DELETE FROM recent_auth WHERE digest=?")
                .bind(Sha256::digest(proof.secret.as_slice()).as_slice())
                .execute(&mut *tx)
                .await?;
            one(removed.rows_affected())?;
            let id = sqlx::query_scalar(
                "INSERT INTO mfa_challenges(challenge_id,login_id,user_id,credential_version,kind,pending,issued_at,expires_at)
                 VALUES(randomblob(16),?,?,?,'enroll',?,?,?)
                 ON CONFLICT(user_id,kind,login_id) DO UPDATE SET challenge_id=excluded.challenge_id,
                 pending=excluded.pending,issued_at=excluded.issued_at,expires_at=excluded.expires_at,attempts=0
                 RETURNING challenge_id")
                .bind(&login.login_id)
                .bind(&user.id)
                .bind(user.version)
                .bind(sealed)
                .bind(now)
                .bind(expires)
                .fetch_one(&mut *tx).await?;
            Some(Enrollment {
                scope: login.scope(),
                id,
                uri: secrets::provision(&secret, &server, &user.name),
                expires,
            })
        } else {
            None
        };
        audit(
            &mut tx,
            login,
            "mfa.enroll",
            now,
            result.is_some(),
            "accepted",
        )
        .await?;
        tx.commit()
            .await
            .map_err(|e| Failure::Commit(Box::new(e)))?;
        result.ok_or(Failure::Denied(Denial::Invalid))
    }

    async fn confirm(
        &mut self,
        login: &PasswordSession,
        attempt: &Attempt,
        enrollment: &Enrollment,
        code: &str,
        clock: &Clock,
    ) -> AuthResult<RecoveryCodes> {
        let protection = self.1.as_ref().ok_or(Failure::InvalidState)?;
        let mut tx = self.0.begin_with("BEGIN IMMEDIATE").await?;
        let now = clock()?;
        let mut result = None;
        if claim(&mut tx, login, attempt, Some(enrollment), now).await? {
            let sealed: Vec<u8> =
                sqlx::query_scalar("SELECT pending FROM mfa_challenges WHERE challenge_id=?")
                    .bind(&enrollment.id)
                    .fetch_one(&mut *tx)
                    .await?;
            let server = server(&mut tx).await?;
            let secret = secrets::open(
                protection,
                &sealed,
                &format!("pending:{server}:{}", login.user),
            )?;
            if let Some(step) = secrets::check(secret.clone(), code, now)? {
                let codes = secrets::recovery()?;
                let active = secrets::seal(
                    protection,
                    &secret,
                    &format!("active:{server}:{}", login.user),
                )?;
                activate(&mut tx, login, &active, step, &codes).await?;
                release(&mut tx, attempt).await?;
                result = Some(codes);
            }
        }
        audit(
            &mut tx,
            login,
            "mfa.confirm",
            now,
            result.is_some(),
            "accepted",
        )
        .await?;
        tx.commit()
            .await
            .map_err(|e| Failure::Commit(Box::new(e)))?;
        result.ok_or(Failure::Denied(Denial::Invalid))
    }

    async fn complete(
        &mut self,
        login: &PasswordSession,
        attempt: &Attempt,
        code: &FactorCode,
        clock: &Clock,
    ) -> AuthResult<(Next, i64)> {
        let mut tx = self.0.begin_with("BEGIN IMMEDIATE").await?;
        let now = clock()?;
        let action = match code {
            FactorCode::Totp(_) => "mfa.login",
            FactorCode::Recovery(_) => "mfa.recovery",
        };
        let result = if claim(&mut tx, login, attempt, None, now).await?
            && verify_active(&mut tx, self.1.as_ref(), login, Some(code), now).await?
        {
            let user = attempt.account.as_ref().ok_or(Failure::InvalidState)?;
            let next = user.policy.decide(now).map_err(Failure::Denied)?;
            if next == Next::ChangePassword {
                consume_temporary(&mut tx, user, now).await?;
            }
            let consumed = sqlx::query("DELETE FROM mfa_challenges WHERE challenge_id=?")
                .bind(&login.login_id)
                .execute(&mut *tx)
                .await?;
            one(consumed.rows_affected())?;
            release(&mut tx, attempt).await?;
            Some((next, now))
        } else {
            None
        };
        audit(&mut tx, login, action, now, result.is_some(), "accepted").await?;
        tx.commit()
            .await
            .map_err(|e| Failure::Commit(Box::new(e)))?;
        result.ok_or(Failure::Denied(Denial::Invalid))
    }
}

/// A remaining administrator with a bound factor must be able to start
/// verification under the active host key. Never consume the factor here.
pub(crate) async fn factor_available(
    db: &mut SqliteConnection,
    protection: Option<&Protection>,
    user: &str,
) -> AuthResult<bool> {
    let Some(key) = protection else {
        return Ok(false);
    };
    let sealed: Vec<u8> = sqlx::query_scalar("SELECT sealed FROM mfa_factors WHERE user_id=?")
        .bind(user)
        .fetch_one(&mut *db)
        .await?;
    let context = format!("active:{}:{user}", server(db).await?);
    secrets::open(key, &sealed, &context)?;
    Ok(true)
}
