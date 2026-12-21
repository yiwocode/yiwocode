//! Serialize management with refresh, credential changes and other revocations.

use super::step_up::{client, one};
use super::{Store, current_account};
use crate::application::login::revocation::{
    DeviceLoginId, DeviceSummary, ManagementStore, Revocation,
};
use crate::application::login::{AuthResult, Clock, Failure, PasswordSession};
use crate::domain::login::{Binding, Client, Denial};
use sqlx::{Connection, Row, Sqlite, Transaction};

struct Request<'a> {
    actor: &'a PasswordSession,
    owner: &'a str,
    target: Option<DeviceLoginId>,
}

impl Request<'_> {
    async fn authorize<'a>(
        &self,
        store: &'a mut Store,
        clock: &Clock,
    ) -> AuthResult<(Transaction<'a, Sqlite>, i64)> {
        let exposure = store.exposure();
        let mut tx = store.0.begin_with("BEGIN IMMEDIATE").await?;
        let now = clock()?;
        let actor = current_account(&mut tx, self.actor, now)
            .await?
            .filter(|a| a.policy.permits_device(now, exposure))
            .ok_or(Failure::Denied(Denial::Changed))?;
        if !actor.policy.can_manage_devices(&actor.id, self.owner) {
            self.finish(tx, now, false).await?;
            return Err(Failure::Denied(Denial::Invalid));
        }
        Ok((tx, now))
    }

    async fn finish(
        &self,
        mut tx: Transaction<'_, Sqlite>,
        now: i64,
        success: bool,
    ) -> AuthResult<()> {
        let (action, reason) = if self.target.is_some() {
            ("device.revoke", "revoked")
        } else {
            ("device.list", "listed")
        };
        // Resolve owner IDs from storage only on success. Never log arbitrary input.
        let inserted = sqlx::query(
            "INSERT INTO device_management_audit(event_id,recorded_at,server_id,user_id,device_id,
                client,request_id,action,owner_id,login_id,outcome,reason)
             SELECT randomblob(16),?,server_id,?,?,?,randomblob(16),?,
                    (SELECT user_id FROM users WHERE user_id=?),?,?,?
             FROM server_meta WHERE singleton=1",
        )
        .bind(now)
        .bind(&self.actor.user)
        .bind(self.actor.binding.device.as_slice())
        .bind(client(self.actor.binding))
        .bind(action)
        .bind(success.then_some(self.owner))
        .bind(
            self.target
                .as_ref()
                .filter(|_| success)
                .map(|id| id.0.as_slice()),
        )
        .bind(if success { "success" } else { "denied" })
        .bind(if success { reason } else { "denied" })
        .execute(&mut *tx)
        .await?;
        one(inserted.rows_affected())?;
        tx.commit().await.map_err(|e| Failure::Commit(Box::new(e)))
    }
}

impl ManagementStore for Store {
    async fn list(
        &mut self,
        actor: &PasswordSession,
        owner: &str,
        after: Option<DeviceLoginId>,
        clock: &Clock,
    ) -> AuthResult<Vec<DeviceSummary>> {
        let request = Request {
            actor,
            owner,
            target: None,
        };
        let (mut tx, now) = request.authorize(self, clock).await?;
        // An empty blob sorts before every fixed-length login ID, including all zeroes.
        let rows = sqlx::query(
            "SELECT login_id,device_id,client,created_at,expires_at
             FROM device_families WHERE user_id=? AND login_id>? AND revoked_at IS NULL
             AND server_id=(SELECT server_id FROM server_meta WHERE singleton=1)
             AND credential_version=(SELECT credential_version FROM users WHERE user_id=?)
             AND expires_at>? ORDER BY login_id LIMIT 64",
        )
        .bind(owner)
        .bind(after.as_ref().map_or(&[][..], |id| id.0.as_slice()))
        .bind(owner)
        .bind(now)
        .fetch_all(&mut *tx)
        .await?;
        let mut devices = Vec::with_capacity(rows.len());
        for row in rows {
            let login: Vec<u8> = row.try_get("login_id")?;
            let device: Vec<u8> = row.try_get("device_id")?;
            let client = match row.try_get::<&str, _>("client")? {
                "cli" => Client::Cli,
                "web" => Client::Web,
                _ => return Err(Failure::InvalidState),
            };
            devices.push(DeviceSummary {
                current: login == actor.login_id,
                id: DeviceLoginId(login.try_into().map_err(|_| Failure::InvalidState)?),
                binding: Binding {
                    client,
                    device: device.try_into().map_err(|_| Failure::InvalidState)?,
                },
                created_at: row.try_get("created_at")?,
                expires_at: row.try_get("expires_at")?,
            });
        }
        request.finish(tx, now, true).await?;
        Ok(devices)
    }

    async fn revoke(
        &mut self,
        actor: &PasswordSession,
        owner: &str,
        id: DeviceLoginId,
        proof: Revocation,
        clock: &Clock,
    ) -> AuthResult<()> {
        let request = Request {
            actor,
            owner,
            target: Some(id),
        };
        let (mut tx, now) = request.authorize(self, clock).await?;
        let receipt = if let Revocation::Remote(key, proof) = proof {
            let receipt = super::administration::Receipt::new(
                &key,
                serde_json::json!(["device", owner, id.0]),
            );
            if receipt.accepted(&mut tx, actor).await? {
                tx.commit()
                    .await
                    .map_err(|e| Failure::Commit(Box::new(e)))?;
                return Ok(());
            }
            let allowed = match proof {
                Some(proof) => {
                    super::step_up::consume(
                        &mut tx,
                        actor,
                        &proof,
                        now,
                        crate::Purpose::RevokeDevice,
                    )
                    .await?
                }
                None => false,
            };
            if !allowed {
                request.finish(tx, now, false).await?;
                return Err(Failure::Denied(Denial::Invalid));
            }
            Some(receipt)
        } else {
            None
        };
        let result = sqlx::query(
            "UPDATE device_families SET revoked_at=? WHERE user_id=? AND login_id=?
             AND server_id=(SELECT server_id FROM server_meta WHERE singleton=1)
             AND credential_version=(SELECT credential_version FROM users WHERE user_id=?)
             AND revoked_at IS NULL AND expires_at>?",
        )
        .bind(now)
        .bind(owner)
        .bind(id.0.as_slice())
        .bind(owner)
        .bind(now)
        .execute(&mut *tx)
        .await?;
        let revoked = result.rows_affected() == 1;
        if revoked && let Some(receipt) = receipt {
            receipt.save(&mut tx, actor).await?;
        }
        request.finish(tx, now, revoked).await?;
        if !revoked {
            return Err(Failure::Denied(Denial::Invalid));
        }
        Ok(())
    }
}
