//! Persist only digests. Retain a bounded replay window per device.

use super::step_up::{client, one};
use super::{Store, account, current_account};
use crate::application::login::device::{
    AccessToken, DeviceCredentials, DeviceLogin, DeviceStore, RefreshToken,
};
use crate::application::login::{Account, AuthResult, Clock, Failure, PasswordSession};
use crate::domain::login::{Binding, DEVICE_HORIZON, Denial, Exposure, Next};
use sha2::{Digest, Sha256};
use sqlx::{Connection, Row, SqliteConnection};
use zeroize::Zeroizing;

fn secret() -> AuthResult<Zeroizing<[u8; 32]>> {
    let mut bytes = Zeroizing::new([0; 32]);
    getrandom::fill(bytes.as_mut()).map_err(|e| Failure::Random(Box::new(e)))?;
    Ok(bytes)
}

fn digest(value: &[u8; 32]) -> [u8; 32] {
    Sha256::digest(value).into()
}

struct Pair {
    access: AccessToken,
    refresh: RefreshToken,
}

impl Pair {
    fn generate() -> AuthResult<Self> {
        Ok(Self {
            access: AccessToken(secret()?),
            refresh: RefreshToken(secret()?),
        })
    }

    async fn save(
        self,
        db: &mut SqliteConnection,
        id: &[u8],
        now: i64,
        refresh_until: i64,
    ) -> AuthResult<DeviceCredentials> {
        let access_until = refresh_until.min(now.saturating_add(Next::Authenticated.lifetime()));
        let inserted = sqlx::query(
            "INSERT INTO device_tokens(refresh_digest,access_digest,login_id,issued_at,access_until)
             VALUES (?,?,?,?,?)",
        )
        .bind(digest(&self.refresh.0).as_slice())
        .bind(digest(&self.access.0).as_slice())
        .bind(id)
        .bind(now)
        .bind(access_until)
        .execute(db)
        .await?;
        one(inserted.rows_affected())?;
        Ok(DeviceCredentials {
            access: self.access,
            refresh: self.refresh,
            access_until,
            refresh_until,
        })
    }
}

enum Event {
    Issued,
    Rotated,
    Denied,
    Reused,
}

async fn audit(
    db: &mut SqliteConnection,
    now: i64,
    event: Event,
    binding: Binding,
    family: Option<(&str, &[u8])>,
) -> AuthResult<()> {
    let (action, outcome, reason) = match event {
        Event::Issued => ("device.issue", "success", "issued"),
        Event::Rotated => ("device.refresh", "success", "rotated"),
        Event::Denied => ("device.refresh", "denied", "invalid_or_stale"),
        Event::Reused => ("device.refresh", "denied", "refresh_reused"),
    };
    let inserted = sqlx::query(
        "INSERT INTO device_audit(event_id,recorded_at,server_id,user_id,login_id,device_id,
                                  client,request_id,action,outcome,reason)
         SELECT randomblob(16),?,server_id,?,?,?,?,randomblob(16),?,?,?
         FROM server_meta WHERE singleton=1",
    )
    .bind(now)
    .bind(family.map(|f| f.0))
    .bind(family.map(|f| f.1))
    .bind(binding.device.as_slice())
    .bind(client(binding))
    .bind(action)
    .bind(outcome)
    .bind(reason)
    .execute(db)
    .await?;
    one(inserted.rows_affected())
}

// A pre-exchange password session cannot outlive issuance. A session obtained
// from an access token stops working on rotation, even within the same second.
pub(super) async fn current(
    db: &mut SqliteConnection,
    login: &PasswordSession,
    now: i64,
) -> AuthResult<bool> {
    let Some(generation) = login.generation else {
        return Ok(sqlx::query_scalar(
            "SELECT NOT EXISTS(SELECT 1 FROM device_families WHERE login_id=?)",
        )
        .bind(&login.login_id)
        .fetch_one(db)
        .await?);
    };
    Ok(sqlx::query_scalar(
        "SELECT EXISTS(SELECT 1 FROM device_families f JOIN device_tokens t USING(login_id)
         WHERE f.login_id=? AND f.server_id=(SELECT server_id FROM server_meta WHERE singleton=1)
         AND f.user_id=? AND f.credential_version=? AND f.device_id=? AND f.client=?
         AND f.revoked_at IS NULL AND f.expires_at>? AND t.access_digest=? AND t.consumed_at IS NULL
         AND t.issued_at<=? AND t.access_until>?)",
    )
    .bind(&login.login_id)
    .bind(&login.user)
    .bind(login.version)
    .bind(login.binding.device.as_slice())
    .bind(client(login.binding))
    .bind(now)
    .bind(generation.as_slice())
    .bind(now)
    .bind(now)
    .fetch_one(db)
    .await?)
}

struct Family {
    id: Vec<u8>,
    user: String,
    version: i64,
    binding_matches: bool,
    admin: bool,
    has_factor: bool,
    revoked: bool,
    consumed: bool,
    issued: i64,
    access_until: i64,
    refresh_until: i64,
}

enum Presented<'a> {
    Access(&'a AccessToken),
    Refresh(&'a RefreshToken),
}

impl Family {
    async fn find(
        db: &mut SqliteConnection,
        token: Presented<'_>,
        binding: Binding,
    ) -> AuthResult<Option<Self>> {
        let (access, refresh) = match token {
            Presented::Access(token) => (Some(digest(&token.0)), None),
            Presented::Refresh(token) => (None, Some(digest(&token.0))),
        };
        let Some(row) = sqlx::query(
            "SELECT f.login_id,f.user_id,f.credential_version,f.admin,f.has_factor,
                    f.device_id=? AND f.client=? AS binding_matches,
                    f.revoked_at IS NOT NULL AS revoked,t.consumed_at IS NOT NULL AS consumed,
                    t.issued_at,t.access_until,f.expires_at
             FROM device_tokens t JOIN device_families f USING(login_id)
             WHERE (t.access_digest=? OR t.refresh_digest=?)
             AND f.server_id=(SELECT server_id FROM server_meta WHERE singleton=1)",
        )
        .bind(binding.device.as_slice())
        .bind(client(binding))
        .bind(access.as_ref().map(|d| d.as_slice()))
        .bind(refresh.as_ref().map(|d| d.as_slice()))
        .fetch_optional(db)
        .await?
        else {
            return Ok(None);
        };
        Ok(Some(Self {
            id: row.try_get("login_id")?,
            user: row.try_get("user_id")?,
            version: row.try_get("credential_version")?,
            binding_matches: row.try_get("binding_matches")?,
            admin: row.try_get("admin")?,
            has_factor: row.try_get("has_factor")?,
            revoked: row.try_get("revoked")?,
            consumed: row.try_get("consumed")?,
            issued: row.try_get("issued_at")?,
            access_until: row.try_get("access_until")?,
            refresh_until: row.try_get("expires_at")?,
        }))
    }

    async fn identity(
        &self,
        db: &mut SqliteConnection,
        now: i64,
        exposure: Exposure,
    ) -> AuthResult<Option<Account>> {
        if !self.binding_matches
            || self.revoked
            || self.consumed
            || !(self.issued..self.refresh_until).contains(&now)
        {
            return Ok(None);
        }
        Ok(account(db, None, Some(&self.user)).await?.filter(|a| {
            self.version == a.version
                && self.has_factor == a.policy.has_factor
                && self.admin == a.policy.role.is_admin()
                && a.policy.permits_device(now, exposure)
        }))
    }
}

impl DeviceStore for Store {
    async fn issue_credentials(
        &mut self,
        login: &PasswordSession,
        clock: &Clock,
    ) -> AuthResult<DeviceCredentials> {
        let pair = Pair::generate()?;
        let exposure = self.exposure();
        let mut tx = self.0.begin_with("BEGIN IMMEDIATE").await?;
        let now = clock()?;
        let user = current_account(&mut tx, login, now)
            .await?
            .filter(|a| {
                login.next() == Next::Authenticated
                    && login.generation.is_none()
                    && a.policy.permits_device(now, exposure)
            })
            .ok_or(Failure::Denied(Denial::Changed))?;
        let until = DEVICE_HORIZON;
        // Password and factor changes invalidate immediately by version. Timestamp
        // those families before cleanup so the expiry trigger never emits the horizon.
        sqlx::query(
            "UPDATE device_families SET revoked_at=?
                     WHERE revoked_at IS NULL AND EXISTS (
                        SELECT 1 FROM users u WHERE u.user_id=device_families.user_id
                        AND u.credential_version<>device_families.credential_version)",
        )
        .bind(now)
        .execute(&mut *tx)
        .await?;
        sqlx::query("DELETE FROM device_families WHERE expires_at<=? OR revoked_at<=?")
            .bind(now)
            .bind(now.saturating_sub(30 * 86400))
            .execute(&mut *tx)
            .await?;
        let inserted = sqlx::query(
            "INSERT INTO device_families(login_id,server_id,user_id,credential_version,
                                         device_id,client,has_factor,admin,created_at,expires_at)
             SELECT ?,server_id,?,?,?,?,?,?,?,? FROM server_meta WHERE singleton=1",
        )
        .bind(&login.login_id)
        .bind(&user.id)
        .bind(user.version)
        .bind(login.binding.device.as_slice())
        .bind(client(login.binding))
        .bind(user.policy.has_factor)
        .bind(user.policy.role.is_admin())
        .bind(now)
        .bind(until)
        .execute(&mut *tx)
        .await?;
        one(inserted.rows_affected())?;
        let credentials = pair.save(&mut tx, &login.login_id, now, until).await?;
        audit(
            &mut tx,
            now,
            Event::Issued,
            login.binding,
            Some((&user.id, &login.login_id)),
        )
        .await?;
        tx.commit()
            .await
            .map_err(|e| Failure::Commit(Box::new(e)))?;
        Ok(credentials)
    }

    async fn access(
        &mut self,
        token: &AccessToken,
        binding: Binding,
        clock: &Clock,
    ) -> AuthResult<DeviceLogin> {
        let exposure = self.exposure();
        let mut tx = self.0.begin().await?;
        let family = Family::find(&mut tx, Presented::Access(token), binding)
            .await?
            .ok_or(Failure::Denied(Denial::Invalid))?;
        let now = clock()?;
        if now >= family.access_until {
            return Err(Failure::Denied(Denial::Expired));
        }
        let account = family
            .identity(&mut tx, now, exposure)
            .await?
            .ok_or(Failure::Denied(Denial::Changed))?;
        tx.commit()
            .await
            .map_err(|e| Failure::Commit(Box::new(e)))?;
        Ok(DeviceLogin {
            account,
            login_id: family.id,
            generation: digest(&token.0),
            issued: family.issued,
            expires: family.access_until,
        })
    }

    async fn renewable(
        &mut self,
        token: &RefreshToken,
        binding: Binding,
        clock: &Clock,
    ) -> AuthResult<()> {
        let exposure = self.exposure();
        let mut tx = self.0.begin().await?;
        let family = Family::find(&mut tx, Presented::Refresh(token), binding)
            .await?
            .ok_or(Failure::Denied(Denial::Invalid))?;
        family
            .identity(&mut tx, clock()?, exposure)
            .await?
            .ok_or(Failure::Denied(Denial::Changed))?;
        tx.commit().await.map_err(|e| Failure::Commit(Box::new(e)))
    }

    async fn rotate(
        &mut self,
        token: &RefreshToken,
        binding: Binding,
        clock: &Clock,
    ) -> AuthResult<DeviceCredentials> {
        let pair = Pair::generate()?;
        let exposure = self.exposure();
        let mut tx = self.0.begin_with("BEGIN IMMEDIATE").await?;
        let now = clock()?;
        let family = Family::find(&mut tx, Presented::Refresh(token), binding).await?;
        let mut result = None;
        let mut event = Event::Denied;
        if let Some(f) = &family {
            // Look up the owner by the consumed secret alone. A different
            // presented binding must never redirect revocation to another login.
            if f.consumed && !f.revoked {
                let revoked = sqlx::query(
                    "UPDATE device_families SET revoked_at=?
                     WHERE login_id=? AND revoked_at IS NULL",
                )
                .bind(now)
                .bind(&f.id)
                .execute(&mut *tx)
                .await?;
                one(revoked.rows_affected())?;
                event = Event::Reused;
            } else if f.identity(&mut tx, now, exposure).await?.is_some() {
                let consumed = sqlx::query(
                    "UPDATE device_tokens SET consumed_at=?
                     WHERE refresh_digest=? AND login_id=? AND consumed_at IS NULL",
                )
                .bind(now)
                .bind(digest(&token.0).as_slice())
                .bind(&f.id)
                .execute(&mut *tx)
                .await?;
                one(consumed.rows_affected())?;
                result = Some(pair.save(&mut tx, &f.id, now, f.refresh_until).await?);
                // Older digests cease to identify a family and always fail closed.
                sqlx::query(
                    "DELETE FROM device_tokens WHERE rowid IN (
                    SELECT rowid FROM device_tokens WHERE login_id=? AND consumed_at IS NOT NULL
                    ORDER BY consumed_at DESC, rowid DESC LIMIT -1 OFFSET 128)",
                )
                .bind(&f.id)
                .execute(&mut *tx)
                .await?;
                event = Event::Rotated;
            }
        }
        audit(
            &mut tx,
            now,
            event,
            binding,
            family.as_ref().map(|f| (f.user.as_str(), f.id.as_slice())),
        )
        .await?;
        tx.commit()
            .await
            .map_err(|e| Failure::Commit(Box::new(e)))?;
        result.ok_or(Failure::Denied(Denial::Invalid))
    }
}
