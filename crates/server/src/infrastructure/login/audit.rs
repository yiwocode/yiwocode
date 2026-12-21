//! Read the immutable source events directly. Never join mutable account names or credentials.

use super::step_up::{client, one};
use super::{Store, current_account};
use crate::application::login::audit::{
    AuditCursor, AuditDecision, AuditRecord, AuditResource, AuditStore,
};
use crate::application::login::revocation::DeviceLoginId;
use crate::application::login::{AuthResult, Clock, Failure, PasswordSession};
use crate::domain::login::{Binding, Client, Denial};
use sqlx::sqlite::SqliteRow;
use sqlx::{Connection, Row, SqliteConnection};

fn identifier(value: Vec<u8>) -> AuthResult<[u8; 16]> {
    value.try_into().map_err(|_| Failure::InvalidState)
}

// The server generates account and server IDs from 16 random bytes. Do not
// forward arbitrary text from legacy columns or substitute a display name.
fn checked_id(value: String) -> AuthResult<String> {
    if value.len() == 32 && value.bytes().all(|b| b.is_ascii_hexdigit()) {
        Ok(value)
    } else {
        Err(Failure::InvalidState)
    }
}

const ACTIONS: &[&str] = &[
    "account.create",
    "account.reissue",
    "account.role",
    "account.disable",
    "admin.init",
    "admin.recover",
    "password.login",
    "password.reauth",
    "mfaEnroll.reauth",
    "settings.reauth",
    "role.reauth",
    "disable.reauth",
    "revokeDevice.reauth",
    "project.grant",
    "project.revoke",
    "settings.change",
    "password.change",
    "mfa.enroll",
    "mfa.confirm",
    "mfa.login",
    "mfa.recovery",
    "device.issue",
    "device.refresh",
    "device.list",
    "device.revoke",
    "audit.query",
];

const OUTCOMES: &[&str] = &[
    "created",
    "authenticated",
    "restricted",
    "success",
    "denied",
];

const REASONS: &[&str] = &[
    "admin",
    "member",
    "viewer",
    "first_admin",
    "recovered",
    "already_initialized",
    "password_verified",
    "change_password",
    "verify_mfa",
    "enroll_mfa",
    "invalid_credential",
    "expired",
    "already_used",
    "disabled",
    "credential_changed",
    "throttled",
    "verified_totp",
    "verified_recovery",
    "verified",
    "invalid_proof",
    "changed",
    "accepted",
    "invalid_or_stale",
    "issued",
    "rotated",
    "refresh_reused",
    "listed",
    "revoked",
    "denied",
    "forbidden",
    "owner_change",
];

fn label(value: &str, choices: &'static [&'static str]) -> AuthResult<&'static str> {
    choices
        .iter()
        .copied()
        .find(|s| *s == value)
        .ok_or(Failure::InvalidState)
}

fn project(row: SqliteRow, query_limit: i64) -> AuthResult<AuditRecord> {
    let action = label(row.try_get("action")?, ACTIONS)?;
    let outcome = label(row.try_get("outcome")?, OUTCOMES)?;
    let decision = match outcome {
        "denied" => AuditDecision::Denied,
        "restricted" => AuditDecision::Restricted,
        _ => AuditDecision::Allowed,
    };
    let reason = label(row.try_get("reason")?, REASONS)?;
    let owner = row
        .try_get::<Option<String>, _>("owner_id")?
        .map(checked_id)
        .transpose()?;
    let resource = match action {
        "settings.change" => AuditResource::Server {
            created_user_id: None,
        },
        "admin.init" => AuditResource::Server {
            created_user_id: owner,
        },
        "device.list" => AuditResource::DeviceList(owner),
        "device.issue" | "device.refresh" | "device.revoke" => {
            let login = row
                .try_get::<Option<Vec<u8>>, _>("login_id")?
                .map(identifier)
                .transpose()?;
            AuditResource::DeviceLogin {
                owner_id: owner,
                login_id: login.map(DeviceLoginId),
            }
        }
        "audit.query" => AuditResource::Audit,
        "project.grant" | "project.revoke" => AuditResource::Membership {
            project_id: checked_id(row.try_get("project_id")?)?,
            target_id: owner.ok_or(Failure::InvalidState)?,
            device_id: identifier(row.try_get("device_id")?)?,
        },
        _ => AuditResource::Account(owner),
    };
    // A candidate account or the owner of a replayed refresh token is not
    // evidence that the person making that attempt was the account owner.
    let actor_id = match (action, decision) {
        ("password.login", AuditDecision::Denied | AuditDecision::Restricted)
        | ("mfa.login" | "mfa.recovery" | "device.refresh", AuditDecision::Denied) => None,
        _ => row
            .try_get::<Option<String>, _>("user_id")?
            .map(checked_id)
            .transpose()?,
    };
    let binding = match row.try_get::<Option<&str>, _>("client")? {
        None => None,
        Some(client) => Some(Binding {
            client: match client {
                "web" => Client::Web,
                "cli" => Client::Cli,
                _ => return Err(Failure::InvalidState),
            },
            device: identifier(row.try_get("device_id")?)?,
        }),
    };
    let recorded_at = row.try_get("recorded_at")?;
    let event_id = identifier(row.try_get("event_id")?)?;
    Ok(AuditRecord {
        recorded_at,
        event_id,
        request_id: identifier(row.try_get("request_id")?)?,
        server_id: checked_id(row.try_get("server_id")?)?,
        actor_id,
        binding,
        action,
        resource,
        decision,
        outcome,
        reason,
        cursor: AuditCursor {
            at: recorded_at,
            event: event_id,
            source: row.try_get("source")?,
            query_limit,
        },
    })
}

async fn read(
    db: &mut SqliteConnection,
    before: Option<AuditCursor>,
) -> AuthResult<Vec<AuditRecord>> {
    // Do not paginate through the audit events generated by this very scan.
    let key = match before {
        Some(key) => key,
        None => AuditCursor {
            at: i64::MAX,
            event: [255; 16],
            source: i64::MAX,
            query_limit: sqlx::query_scalar("SELECT coalesce(max(rowid),0) FROM audit_queries")
                .fetch_one(&mut *db)
                .await?,
        },
    };
    sqlx::query(include_str!("audit.sql"))
        .bind(key.at)
        .bind(key.event.as_slice())
        .bind(key.source)
        .bind(key.query_limit)
        .fetch_all(db)
        .await?
        .into_iter()
        .map(|row| project(row, key.query_limit))
        .collect()
}

impl AuditStore for Store {
    async fn page(
        &mut self,
        actor: &PasswordSession,
        before: Option<AuditCursor>,
        clock: &Clock,
    ) -> AuthResult<Vec<AuditRecord>> {
        let exposure = self.exposure();
        let mut tx = self.0.begin_with("BEGIN IMMEDIATE").await?;
        let now = clock()?;
        let current = current_account(&mut tx, actor, now)
            .await?
            .filter(|a| a.policy.permits_device(now, exposure))
            .ok_or(Failure::Denied(Denial::Changed))?;
        let (result, outcome, reason) = if current.policy.can_read_audit() {
            (Ok(read(&mut tx, before).await?), "success", "listed")
        } else {
            (Err(Failure::Denied(Denial::Invalid)), "denied", "forbidden")
        };
        let saved = sqlx::query(
            "INSERT INTO audit_queries(event_id,recorded_at,server_id,user_id,device_id,client,
                                       action,request_id,outcome,reason)
             SELECT randomblob(16),?,server_id,?,?,?,'audit.query',randomblob(16),?,?
             FROM server_meta WHERE singleton=1",
        )
        .bind(now)
        .bind(&current.id)
        .bind(actor.binding.device.as_slice())
        .bind(client(actor.binding))
        .bind(outcome)
        .bind(reason)
        .execute(&mut *tx)
        .await?;
        one(saved.rows_affected())?;
        tx.commit()
            .await
            .map_err(|e| Failure::Commit(Box::new(e)))?;
        result
    }
}
