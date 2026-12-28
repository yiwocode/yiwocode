//! Bounded password verification and the SQLite password-stage adapter.

mod accounts;
mod administration;
mod audit;
mod authorization;
mod coding;
mod commands;
mod composer;
mod delivery;
mod device;
mod dispatch;
mod git;
mod history;
mod holds;
mod imports;
mod locations;
mod membership;
pub(crate) mod mfa;
mod notifications;
mod onboarding;
mod parameters;
mod profiles;
mod projections;
mod projects;
mod read_grants;
pub(crate) mod replay;
mod revocation;
mod sessions;
mod settings;
mod step_up;
mod worktrees;
mod writers;

use crate::application::Verifier;
use crate::application::login::{
    Account, Attempt, AuthResult, Clock, Failure, LoginStore, PasswordSession,
};
use crate::domain::Password;
use crate::domain::authorization::Role;
use crate::domain::login::{Binding, Client, Denial, Exposure, LoginIntent, Next, Policy, Purpose};
use argon2::{
    Argon2,
    password_hash::{self, PasswordVerifier, phc::PasswordHash},
};
use sha2::{Digest, Sha256};
use sqlx::{Connection, Row, SqliteConnection, SqliteExecutor};
use std::net::IpAddr;
use tokio::sync::Semaphore;
use zeroize::Zeroizing;

pub(crate) struct Protection {
    pub(crate) exposure: Exposure,
    pub(crate) key: Zeroizing<[u8; 32]>,
}

pub(crate) struct Store(
    pub(crate) SqliteConnection,
    pub(crate) Option<Protection>,
    pub(crate) Option<std::sync::Arc<super::roots::Parent>>,
    pub(crate) Option<crate::domain::profiles::Fixture>,
    coding::Pool,
);

impl Store {
    pub(crate) fn new(
        db: SqliteConnection,
        protection: Option<Protection>,
        parent: Option<std::sync::Arc<super::roots::Parent>>,
        fixture: Option<crate::domain::profiles::Fixture>,
    ) -> Self {
        Self(db, protection, parent, fixture, Default::default())
    }

    fn exposure(&self) -> Exposure {
        self.1.as_ref().map_or(Exposure::Local, |p| p.exposure)
    }
}

// One bounded local warning per service process. Keep the original SQLx
// source and the public distinction between storage and uncertain commits.
fn pressure(error: &sqlx::Error) {
    use std::io::Write;
    static WARN: std::sync::Once = std::sync::Once::new();
    if super::database::full(error) {
        WARN.call_once(|| {
            let _ = std::io::stderr()
                .write_all(b"{\"storage\":\"database\",\"kind\":\"StorageFull\"}\n");
        });
    }
}

fn commit_failure(error: sqlx::Error) -> Failure {
    pressure(&error);
    Failure::Commit(Box::new(error))
}

impl From<sqlx::Error> for Failure {
    fn from(error: sqlx::Error) -> Self {
        pressure(&error);
        Self::Storage(Box::new(error))
    }
}

// A dropped caller must not release the budget while its worker still runs.
static HASH_SLOTS: Semaphore = Semaphore::const_new(2);
const PROFILE: &str = "$argon2id$v=19$m=19456,t=2,p=1$";
// Same cost for missing accounts. This public placeholder can never authenticate.
const DUMMY: &str = "$argon2id$v=19$m=19456,t=2,p=1$AAAAAAAAAAAAAAAAAAAAAA$AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA";

pub(crate) async fn verify(
    encoded: Option<Zeroizing<String>>,
    password: Zeroizing<String>,
) -> AuthResult<bool> {
    let permit = HASH_SLOTS.try_acquire().map_err(|_| Failure::Busy)?;
    tokio::task::spawn_blocking(move || {
        let _permit = permit;
        matches_password(
            encoded.as_ref().map(|text| text.as_str()),
            password.as_bytes(),
        )
    })
    .await
    .map_err(|e| Failure::Verification(Box::new(e)))?
}

fn matches_password(encoded: Option<&str>, password: &[u8]) -> AuthResult<bool> {
    let text = encoded.unwrap_or(DUMMY);
    let parsed = parse_verifier(text)?;
    match Argon2::default().verify_password(password, &parsed) {
        Ok(()) => Ok(encoded.is_some() && !password.is_empty()),
        Err(password_hash::Error::PasswordInvalid) => Ok(false),
        Err(e) => Err(Failure::Verification(Box::new(e))),
    }
}

fn parse_verifier(text: &str) -> AuthResult<PasswordHash> {
    // Never let an untrusted PHC record select memory or iteration costs.
    if !text.starts_with(PROFILE) || text.len() != DUMMY.len() {
        return Err(Failure::InvalidState);
    }
    let parsed = PasswordHash::new(text).map_err(|e| Failure::Verification(Box::new(e)))?;
    if !parsed.salt.as_ref().is_some_and(|s| s.len() == 16)
        || !parsed.hash.as_ref().is_some_and(|h| h.len() == 32)
    {
        return Err(Failure::InvalidState);
    }
    Ok(parsed)
}

pub(crate) async fn replacement(
    encoded: Zeroizing<String>,
    password: Password,
) -> AuthResult<Verifier> {
    let permit = HASH_SLOTS.try_acquire().map_err(|_| Failure::Busy)?;
    tokio::task::spawn_blocking(move || {
        let _permit = permit;
        if matches_password(Some(&encoded), password.bytes())? {
            return Err(Failure::Denied(Denial::Invalid));
        }
        super::admin::hash(password).map_err(|e| Failure::Verification(Box::new(e)))
    })
    .await
    .map_err(|e| Failure::Verification(Box::new(e)))?
}

pub(super) async fn account(
    db: impl SqliteExecutor<'_>,
    name: Option<&str>,
    id: Option<&str>,
) -> AuthResult<Option<Account>> {
    // A missing policy must not grant a normal login.
    let Some(row) = sqlx::query(
        "SELECT u.user_id, u.normalized_name, u.credential_version, u.password_hash, u.role,
                EXISTS(SELECT 1 FROM mfa_factors f WHERE f.user_id=u.user_id) AS has_factor,
                p.temporary_until, p.consumed_at, p.disabled, p.enroll_required
         FROM users u LEFT JOIN password_policy p ON u.user_id=p.user_id
         WHERE u.normalized_name=? OR u.user_id=?",
    )
    .bind(name)
    .bind(id)
    .fetch_optional(db)
    .await?
    else {
        return Ok(None);
    };
    let id: String = row.try_get("user_id")?;
    let name: String = row.try_get("normalized_name")?;
    let version: i64 = row.try_get("credential_version")?;
    let disabled: Option<i64> = row.try_get("disabled")?;
    // Validate the legacy marker for storage integrity only. Enrollment is opt-in.
    let enroll: Option<i64> = row.try_get("enroll_required")?;
    let (Some(disabled @ 0..=1), Some(0..=1)) = (disabled, enroll) else {
        return Err(Failure::InvalidState);
    };
    if version <= 0 || id.is_empty() || name.is_empty() {
        return Err(Failure::InvalidState);
    }
    Ok(Some(Account {
        id,
        name,
        version,
        verifier: Zeroizing::new(row.try_get("password_hash")?),
        policy: Policy {
            temporary_until: row.try_get("temporary_until")?,
            consumed_at: row.try_get("consumed_at")?,
            disabled: disabled == 1,
            role: match row.try_get::<&str, _>("role")? {
                "Admin" => Role::Admin,
                "Member" => Role::Member,
                "Viewer" => Role::Viewer,
                _ => return Err(Failure::InvalidState),
            },
            has_factor: row.try_get("has_factor")?,
        },
    }))
}

async fn audit(
    db: &mut SqliteConnection,
    attempt: &Attempt,
    binding: Binding,
    now: i64,
    decision: Result<Next, Denial>,
) -> AuthResult<()> {
    let (outcome, reason) = match decision {
        Ok(Next::Authenticated) => ("authenticated", "password_verified"),
        Ok(Next::ChangePassword) => ("restricted", "change_password"),
        Ok(Next::VerifyMfa) => ("restricted", "verify_mfa"),
        Ok(Next::EnrollMfa) => ("restricted", "enroll_mfa"),
        Err(why) => (
            "denied",
            match why {
                Denial::Invalid => "invalid_credential",
                Denial::Expired => "expired",
                Denial::Used => "already_used",
                Denial::Disabled => "disabled",
                Denial::Changed => "credential_changed",
                Denial::Throttled => "throttled",
            },
        ),
    };
    let result=sqlx::query(
        "INSERT INTO password_audit(event_id,recorded_at,server_id,user_id,device_id,client,action,request_id,outcome,reason)
         SELECT randomblob(16), ?, server_id, ?, ?, ?, 'password.login', ?, ?, ? FROM server_meta WHERE singleton=1"
    ).bind(now)
    .bind(attempt.account.as_ref().map(|a|a.id.as_str()))
    .bind(binding.device.as_slice())
    .bind(match binding.client { Client::Web=>"web",Client::Cli=>"cli"})
    .bind(&attempt.id)
    .bind(outcome).bind(reason).execute(db).await?;
    if result.rows_affected() != 1 {
        return Err(Failure::InvalidState);
    }
    Ok(())
}

async fn release(db: &mut SqliteConnection, attempt: &Attempt) -> AuthResult<()> {
    let released =
        sqlx::query("DELETE FROM password_attempts WHERE attempt_id=? AND reserved_at=?")
            .bind(&attempt.id)
            .bind(attempt.at)
            .execute(db)
            .await?;
    if released.rows_affected() != 1 {
        return Err(Failure::InvalidState);
    }
    Ok(())
}

async fn consume_temporary(
    db: &mut SqliteConnection,
    account: &Account,
    now: i64,
) -> AuthResult<()> {
    let changed = sqlx::query(
        "UPDATE password_policy SET consumed_at=?
         WHERE user_id=? AND consumed_at IS NULL AND temporary_until>? AND disabled=0",
    )
    .bind(now)
    .bind(&account.id)
    .bind(now)
    .execute(db)
    .await?;
    step_up::one(changed.rows_affected())
}

const WINDOW: i64 = 60;
const PER_ACCOUNT: i64 = 5;
const PER_SOURCE: i64 = 20;

impl LoginStore for Store {
    async fn reserve(
        &mut self,
        name: &str,
        source: IpAddr,
        binding: Binding,
        purpose: Option<Purpose>,
        clock: &Clock,
    ) -> AuthResult<Attempt> {
        let mut tx = self.0.begin_with("BEGIN IMMEDIATE").await?;
        let now = clock()?;
        let key = Sha256::digest(name.as_bytes());
        let peer = Sha256::digest(source.to_string().as_bytes());
        sqlx::query("DELETE FROM password_attempts WHERE reserved_at <= ?")
            .bind(now.saturating_sub(WINDOW))
            .execute(&mut *tx)
            .await?;
        let (names, peers, id): (i64, i64, Vec<u8>) = sqlx::query_as(
            "SELECT (SELECT count(*) FROM password_attempts WHERE account_key=?),
                    (SELECT count(*) FROM password_attempts WHERE source_key=?), randomblob(16)",
        )
        .bind(key.as_slice())
        .bind(peer.as_slice())
        .fetch_one(&mut *tx)
        .await?;
        let mut attempt = Attempt {
            id,
            at: now,
            account: None,
        };
        if names >= PER_ACCOUNT || peers >= PER_SOURCE {
            if let Some(purpose) = purpose {
                step_up::record(
                    &mut tx,
                    binding,
                    None,
                    now,
                    step_up::reauth_action(purpose),
                    "throttled",
                    false,
                )
                .await?;
            } else {
                audit(&mut tx, &attempt, binding, now, Err(Denial::Throttled)).await?;
            }
            tx.commit()
                .await
                .map_err(|e| Failure::Commit(Box::new(e)))?;
            return Err(Failure::Denied(Denial::Throttled));
        }
        let reserved = sqlx::query(
            "INSERT INTO password_attempts(attempt_id, source_key, account_key, reserved_at)
             VALUES (?, ?, ?, ?)",
        )
        .bind(&attempt.id)
        .bind(peer.as_slice())
        .bind(key.as_slice())
        .bind(now)
        .execute(&mut *tx)
        .await?;
        if reserved.rows_affected() != 1 {
            return Err(Failure::InvalidState);
        }
        attempt.account = account(&mut *tx, Some(name), None).await?;
        tx.commit()
            .await
            .map_err(|e| Failure::Commit(Box::new(e)))?;
        Ok(attempt)
    }

    async fn finish(
        &mut self,
        attempt: &Attempt,
        verified: Option<LoginIntent>,
        binding: Binding,
        clock: &Clock,
    ) -> AuthResult<(Next, i64)> {
        let mut tx = self.0.begin_with("BEGIN IMMEDIATE").await?;
        let now = clock()?;
        let decision = match (&attempt.account, verified) {
            (Some(original), Some(intent)) => {
                let current = account(&mut *tx, None, Some(&original.id)).await?;
                if current.as_ref() != Some(original)
                    || now < attempt.at
                    || now >= attempt.at.saturating_add(WINDOW)
                {
                    Err(Denial::Changed)
                } else {
                    original.policy.after_password(now, intent)
                }
            }
            _ => Err(Denial::Invalid),
        };
        if let Ok(next) = decision {
            release(&mut tx, attempt).await?;
            let account = attempt.account.as_ref().ok_or(Failure::InvalidState)?;
            if next == Next::VerifyMfa {
                mfa::challenge(&mut tx, account, &attempt.id, now).await?;
            } else if next == Next::ChangePassword {
                consume_temporary(&mut tx, account, now).await?;
            }
        }
        audit(&mut tx, attempt, binding, now, decision).await?;
        tx.commit()
            .await
            .map_err(|e| Failure::Commit(Box::new(e)))?;
        decision.map(|next| (next, now)).map_err(Failure::Denied)
    }

    async fn current(&mut self, session: &PasswordSession, clock: &Clock) -> AuthResult<bool> {
        Ok(current_account(&mut self.0, session, clock()?)
            .await?
            .is_some())
    }
}

// Use the writer's connection for the last check on every protected mutation.
async fn current_account(
    db: &mut SqliteConnection,
    session: &PasswordSession,
    now: i64,
) -> AuthResult<Option<Account>> {
    let current = account(&mut *db, None, Some(&session.user)).await?;
    if !current.as_ref().is_some_and(|a| session.accepts(a, now))
        || (session.next() == Next::Authenticated && !device::current(db, session, now).await?)
    {
        return Ok(None);
    }
    Ok(current)
}

impl crate::application::login::SetupStore for Store {
    fn project_root_configured(&self) -> bool {
        self.2.is_some()
    }

    fn factor_support(&self) -> bool {
        self.1.is_some()
    }
    async fn matches_server(&mut self, expected: &str) -> AuthResult<bool> {
        Ok(
            sqlx::query_scalar("SELECT server_id=? FROM server_meta WHERE singleton=1")
                .bind(expected)
                .fetch_one(&mut self.0)
                .await?,
        )
    }
    async fn replacement(encoded: Zeroizing<String>, password: Password) -> AuthResult<Verifier> {
        replacement(encoded, password).await
    }
}
