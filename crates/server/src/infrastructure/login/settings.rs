//! Each accepted revision is also its durable, login-bound idempotency receipt.
use super::{Store, authorization::current_authority, step_up};
use crate::application::login::{
    AuthResult, Clock, Failure, PasswordSession,
    settings::{Decision, Save, SettingsStore},
};
use crate::domain::{
    login::Purpose,
    settings::{self, Settings, Value},
};
use sha2::{Digest, Sha256};
use sqlx::{Connection, Row, SqliteConnection, sqlite::SqliteRow};
use std::collections::BTreeMap;

fn encode(value: Value) -> serde_json::Value {
    match value {
        Value::Choice(s) => s.into(),
        Value::Number(n) => n.into(),
    }
}

fn decode(row: SqliteRow) -> AuthResult<Settings> {
    let mut raw: BTreeMap<String, serde_json::Value> =
        serde_json::from_str(row.try_get("overrides")?)
            .map_err(|error| Failure::Storage(Box::new(error)))?;
    let mut overrides = BTreeMap::new();
    for field in settings::fields() {
        if let Some(value) = raw.remove(field.name) {
            let checked = value
                .as_u64()
                .and_then(|n| field.number(n))
                .or_else(|| value.as_str().and_then(|s| field.choice(s)))
                .ok_or(Failure::InvalidState)?;
            overrides.insert(field.name, checked);
        }
    }
    if !raw.is_empty() {
        return Err(Failure::InvalidState);
    }
    Settings::restore(row.try_get("revision")?, overrides).ok_or(Failure::InvalidState)
}

pub(super) async fn current(db: &mut SqliteConnection) -> AuthResult<Settings> {
    sqlx::query("SELECT revision,overrides FROM settings_revisions ORDER BY revision DESC LIMIT 1")
        .fetch_optional(db)
        .await?
        .map(decode)
        .unwrap_or_else(|| Ok(Settings::initial()))
}

async fn save(
    db: &mut SqliteConnection,
    actor: &PasswordSession,
    now: i64,
    input: Save,
) -> AuthResult<Decision> {
    let key = Sha256::digest(input.key.as_bytes());
    let changes: BTreeMap<_, _> = input
        .changes
        .iter()
        .map(|(k, v)| (*k, v.map(encode)))
        .collect();
    let digest = Sha256::digest(serde_json::json!([input.revision, changes]).to_string());
    if let Some(row) = sqlx::query(
        "SELECT revision,overrides,device_id,login_id,request_digest FROM settings_revisions
         WHERE user_id=? AND key_digest=?",
    )
    .bind(&actor.user)
    .bind(key.as_slice())
    .fetch_optional(&mut *db)
    .await?
    {
        if row.try_get::<&[u8], _>("device_id")? != actor.binding.device
            || row.try_get::<&[u8], _>("login_id")? != actor.login_id
            || row.try_get::<&[u8], _>("request_digest")? != digest.as_slice()
        {
            return Ok(Decision::KeyConflict);
        }
        return Ok(Decision::Replay {
            saved: decode(row)?,
            current: current(db).await?,
        });
    }

    let Some(proof) = input.proof else {
        return Ok(Decision::Denied);
    };
    if step_up::authorized(db, actor, &proof, now, Purpose::Settings)
        .await?
        .is_none()
    {
        return Ok(Decision::Denied);
    }
    let mut settings = current(db).await?;
    if settings.revision() != input.revision {
        return Ok(Decision::Conflict);
    }
    if settings.update(input.changes).is_none() {
        return Ok(Decision::Invalid);
    }
    let overrides: BTreeMap<_, _> = settings
        .overrides()
        .iter()
        .map(|(k, v)| (*k, encode(*v)))
        .collect();
    let snapshot =
        serde_json::to_string(&overrides).map_err(|error| Failure::Storage(Box::new(error)))?;
    let consumed = sqlx::query("DELETE FROM recent_auth WHERE digest=?")
        .bind(Sha256::digest(proof.secret.as_slice()).as_slice())
        .execute(&mut *db)
        .await?;
    step_up::one(consumed.rows_affected())?;
    let inserted = sqlx::query(
        "INSERT INTO settings_revisions(revision,user_id,device_id,login_id,key_digest,request_digest,overrides,recorded_at)
         VALUES (?,?,?,?,?,?,?,?)")
        .bind(settings.revision()).bind(&actor.user).bind(actor.binding.device.as_slice())
        .bind(&actor.login_id).bind(key.as_slice()).bind(digest.as_slice()).bind(snapshot)
        .bind(now).execute(&mut *db).await?;
    step_up::one(inserted.rows_affected())?;
    step_up::record(
        db,
        actor.binding,
        Some(&actor.user),
        now,
        "settings.change",
        "changed",
        true,
    )
    .await?;
    Ok(Decision::Read(settings))
}

impl SettingsStore for Store {
    async fn settings(
        &mut self,
        actor: &PasswordSession,
        input: Option<Save>,
        clock: &Clock,
    ) -> AuthResult<Decision> {
        let exposure = self.exposure();
        let writing = input.is_some();
        let mut tx = if writing {
            self.0.begin_with("BEGIN IMMEDIATE").await?
        } else {
            self.0.begin().await?
        };
        let now = clock()?;
        let (_, role) = current_authority(&mut tx, actor, now, exposure).await?;
        let decision = if !role.is_admin() {
            Decision::Denied
        } else if let Some(change) = input {
            save(&mut tx, actor, now, change).await?
        } else {
            Decision::Read(current(&mut tx).await?)
        };
        if writing && !matches!(decision, Decision::Read(_) | Decision::Replay { .. }) {
            let reason = match decision {
                Decision::Denied => "forbidden",
                _ => "invalid_or_stale",
            };
            step_up::record(
                &mut tx,
                actor.binding,
                Some(&actor.user),
                now,
                "settings.change",
                reason,
                false,
            )
            .await?;
        }
        tx.commit()
            .await
            .map_err(|error| Failure::Commit(Box::new(error)))?;
        Ok(decision)
    }
}
