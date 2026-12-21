//! Serialize account edits with device rotation, password changes and other edits.

use super::authorization::current_authority;
use super::step_up::{client, one};
use super::{HASH_SLOTS, Protection, Store, account, mfa, parse_verifier};
use crate::application::Verifier;
use crate::application::login::accounts::{AccountChange, AccountStore};
use crate::application::login::{AuthResult, Clock, Failure, PasswordSession};
use crate::domain::Password;
use crate::domain::authorization::{Grants, Request, Role};
use crate::domain::login::{Denial, Exposure};
use sqlx::{Connection, SqliteConnection};
use zeroize::Zeroizing;

use crate::domain::accounts::TEMPORARY_SECONDS;

pub(super) fn role_name(role: Role) -> &'static str {
    match role {
        Role::Admin => "Admin",
        Role::Member => "Member",
        Role::Viewer => "Viewer",
    }
}

impl AccountStore for Store {
    async fn generate_password(&self) -> AuthResult<(Zeroizing<String>, Verifier)> {
        let permit = HASH_SLOTS.try_acquire().map_err(|_| Failure::Busy)?;
        tokio::task::spawn_blocking(move || {
            let _permit = permit;
            let mut bytes = Zeroizing::new([0u8; 20]);
            getrandom::fill(bytes.as_mut()).map_err(|e| Failure::Random(Box::new(e)))?;
            let mut value = Zeroizing::new(String::with_capacity(40));
            let digits = b"0123456789abcdef";
            for byte in bytes.iter() {
                value.push(digits[usize::from(byte >> 4)] as char);
                value.push(digits[usize::from(byte & 15)] as char);
            }
            let password = Password::validate(value.clone()).map_err(|_| Failure::InvalidState)?;
            let verifier = crate::infrastructure::admin::hash(password)
                .map_err(|e| Failure::Verification(Box::new(e)))?;
            Ok((value, verifier))
        })
        .await
        .map_err(|e| Failure::Verification(Box::new(e)))?
    }

    async fn apply(
        &mut self,
        actor: &PasswordSession,
        grants: &Grants<'_>,
        change: AccountChange<'_>,
        verifier: Option<Verifier>,
        clock: &Clock,
    ) -> AuthResult<(String, i64)> {
        let exposure = self.exposure();
        let mut tx = self.0.begin_with("BEGIN IMMEDIATE").await?;
        let now = clock()?;
        let (server, role) = current_authority(&mut tx, actor, now, exposure).await?;
        let allowed = actor.permits(&server, role, Request::Administer, grants);
        let expires = now
            .checked_add(TEMPORARY_SECONDS)
            .ok_or(Failure::InvalidState)?;
        let result = if !allowed {
            None
        } else {
            match change {
                AccountChange::Create { name, role } => {
                    create(
                        &mut tx,
                        name,
                        role,
                        verifier.ok_or(Failure::InvalidState)?,
                        expires,
                    )
                    .await?
                }
                AccountChange::SetRole(id, _)
                | AccountChange::Disable(id)
                | AccountChange::Reissue(id) => {
                    update(&mut tx, id, change, verifier, now, expires, self.1.as_ref()).await?
                }
            }
        };
        record(&mut tx, actor, now, change, result.as_deref()).await?;
        tx.commit()
            .await
            .map_err(|e| Failure::Commit(Box::new(e)))?;
        result
            .map(|id| (id, expires))
            .ok_or(Failure::Denied(Denial::Invalid))
    }
}

// An unexpired access token does not prove the actor can sign in again.
async fn another_admin(
    db: &mut SqliteConnection,
    user: &str,
    exposure: Exposure,
    protection: Option<&Protection>,
    now: i64,
) -> AuthResult<bool> {
    let id: Option<String> = sqlx::query_scalar(
        "SELECT u.user_id FROM users u JOIN password_policy p USING(user_id)
         WHERE u.user_id<>? AND u.role='Admin' AND p.disabled=0 AND p.temporary_until IS NULL
         AND p.enroll_required=0 AND (? OR EXISTS (SELECT 1 FROM mfa_factors f WHERE f.user_id=u.user_id))
         AND (? OR NOT EXISTS (SELECT 1 FROM mfa_factors f WHERE f.user_id=u.user_id))
         LIMIT 1"
    )
    .bind(user)
    .bind(exposure == Exposure::Local)
    .bind(protection.is_some())
    .fetch_optional(&mut *db)
    .await?;
    let Some(id) = id else {
        return Ok(false);
    };
    let candidate = account(&mut *db, None, Some(&id))
        .await?
        .ok_or(Failure::InvalidState)?;
    if !candidate.policy.usable_admin(now, exposure)
        || candidate.name.len() > 256
        || candidate.name.chars().any(char::is_control)
        || candidate.name != candidate.name.to_ascii_lowercase()
    {
        return Ok(false);
    }
    parse_verifier(&candidate.verifier)?;
    if candidate.policy.has_factor {
        return mfa::factor_available(db, protection, &id).await;
    }
    Ok(true)
}

async fn create(
    db: &mut SqliteConnection,
    name: &str,
    role: Role,
    verifier: Verifier,
    expires: i64,
) -> AuthResult<Option<String>> {
    let id: Option<String> = sqlx::query_scalar(
        "INSERT INTO users(user_id,normalized_name,role,password_hash,credential_version)
         VALUES(lower(hex(randomblob(16))),?,?,?,1)
         ON CONFLICT(normalized_name) DO NOTHING RETURNING user_id",
    )
    .bind(name.to_ascii_lowercase())
    .bind(role_name(role))
    .bind(verifier.0.as_str())
    .fetch_optional(&mut *db)
    .await?;
    if let Some(user) = &id {
        let inserted =
            sqlx::query("INSERT INTO password_policy(user_id,temporary_until) VALUES (?,?)")
                .bind(user)
                .bind(expires)
                .execute(db)
                .await?;
        one(inserted.rows_affected())?;
    }
    Ok(id)
}

pub(super) async fn update(
    db: &mut SqliteConnection,
    id: &str,
    change: AccountChange<'_>,
    verifier: Option<Verifier>,
    now: i64,
    expires: i64,
    protection: Option<&Protection>,
) -> AuthResult<Option<String>> {
    let Some(target) = account(&mut *db, None, Some(id)).await? else {
        return Ok(None);
    };
    let alternative =
        if target.policy.role.is_admin() && !matches!(change, AccountChange::Reissue(_)) {
            let exposure = protection.map_or(Exposure::Local, |p| p.exposure);
            another_admin(db, id, exposure, protection, now).await?
        } else {
            false
        };
    if !change.allowed_for(&target.policy, alternative) {
        return Ok(None);
    }
    let mut role = target.policy.role;
    let mut hash = target.verifier;
    let policy = match change {
        AccountChange::SetRole(_, next) => {
            role = next;
            None
        }
        AccountChange::Disable(_) => Some(
            sqlx::query("UPDATE password_policy SET disabled=1 WHERE user_id=?")
                .bind(id)
                .execute(&mut *db)
                .await?,
        ),
        AccountChange::Reissue(_) => {
            hash = verifier.ok_or(Failure::InvalidState)?.0;
            Some(
                sqlx::query(
                    "UPDATE password_policy SET temporary_until=?,consumed_at=NULL WHERE user_id=?",
                )
                .bind(expires)
                .bind(id)
                .execute(&mut *db)
                .await?,
            )
        }
        AccountChange::Create { .. } => return Err(Failure::InvalidState),
    };
    if let Some(saved) = policy {
        one(saved.rows_affected())?;
    }
    let updated = sqlx::query(
        "UPDATE users SET role=?,password_hash=?,credential_version=credential_version+1
         WHERE user_id=? AND credential_version=?",
    )
    .bind(role_name(role))
    .bind(hash.as_str())
    .bind(id)
    .bind(target.version)
    .execute(&mut *db)
    .await?;
    one(updated.rows_affected())?;
    sqlx::query("DELETE FROM recent_auth WHERE user_id=?")
        .bind(id)
        .execute(&mut *db)
        .await?;
    mfa::revoke(db, id).await?;
    sqlx::query("UPDATE device_families SET revoked_at=? WHERE user_id=? AND revoked_at IS NULL")
        .bind(now)
        .bind(id)
        .execute(db)
        .await?;
    Ok(Some(target.id))
}

pub(super) async fn record(
    db: &mut SqliteConnection,
    actor: &PasswordSession,
    now: i64,
    change: AccountChange<'_>,
    result: Option<&str>,
) -> AuthResult<()> {
    let (action, reason, target) = match change {
        AccountChange::Create { role, .. } => ("account.create", role_name(role), result),
        AccountChange::Reissue(id) => ("account.reissue", "issued", Some(id)),
        AccountChange::SetRole(id, role) => ("account.role", role_name(role), Some(id)),
        AccountChange::Disable(id) => ("account.disable", "disabled", Some(id)),
    };
    let saved = sqlx::query(
        "INSERT INTO account_audit(event_id,recorded_at,server_id,user_id,device_id,client,
         action,request_id,target_id,outcome,reason)
         SELECT randomblob(16),?,server_id,?,?,?,?,randomblob(16),
         (SELECT user_id FROM users WHERE user_id=?),?,? FROM server_meta WHERE singleton=1",
    )
    .bind(now)
    .bind(&actor.user)
    .bind(actor.binding.device.as_slice())
    .bind(client(actor.binding))
    .bind(action)
    .bind(target)
    .bind(if result.is_some() {
        "success"
    } else {
        "denied"
    })
    .bind(if result.is_some() {
        reason.to_ascii_lowercase()
    } else {
        "denied".to_owned()
    })
    .execute(db)
    .await?;
    one(saved.rows_affected())
}
