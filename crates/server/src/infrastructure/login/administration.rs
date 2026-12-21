//! Role checks, account version, proof consumption, revocation and audit share a writer.
use super::{Store, accounts, authorization::current_authority, step_up};
use crate::application::login::{
    AuthResult, Clock, Failure, PasswordSession,
    accounts::AccountChange,
    administration::{DirectoryStore, Edit, Operation, Output, User},
    projects::Scope,
};
use crate::domain::{authorization::Role, login::Purpose};
use sha2::{Digest, Sha256};
use sqlx::{Connection, Row, SqliteConnection};

pub(super) struct Receipt {
    key: [u8; 32],
    request: [u8; 32],
}

impl Receipt {
    pub(super) fn new(key: &str, request: serde_json::Value) -> Self {
        Self {
            key: Sha256::digest(key.as_bytes()).into(),
            request: Sha256::digest(request.to_string().as_bytes()).into(),
        }
    }

    pub(super) async fn accepted(
        &self,
        db: &mut SqliteConnection,
        actor: &PasswordSession,
    ) -> AuthResult<bool> {
        let prior=sqlx::query("SELECT login_id,request_digest FROM administration_receipts WHERE user_id=? AND key_digest=?")
            .bind(&actor.user).bind(self.key.as_slice()).fetch_optional(db).await?;
        let Some(row) = prior else { return Ok(false) };
        if row.try_get::<&[u8], _>("login_id")? != actor.login_id
            || row.try_get::<&[u8], _>("request_digest")? != self.request
        {
            return Err(Failure::KeyConflict);
        }
        Ok(true)
    }

    pub(super) async fn save(
        self,
        db: &mut SqliteConnection,
        actor: &PasswordSession,
    ) -> AuthResult<()> {
        let inserted=sqlx::query("INSERT INTO administration_receipts(user_id,key_digest,login_id,request_digest) VALUES(?,?,?,?)")
            .bind(&actor.user).bind(self.key.as_slice()).bind(&actor.login_id).bind(self.request.as_slice()).execute(db).await?;
        step_up::one(inserted.rows_affected())
    }
}

async fn users(db: &mut SqliteConnection, after: String) -> AuthResult<Output> {
    let rows = sqlx::query(
        "SELECT u.user_id,normalized_name,credential_version,role,disabled FROM users u
        JOIN password_policy USING(user_id) WHERE u.user_id>? ORDER BY u.user_id LIMIT 64",
    )
    .bind(after)
    .fetch_all(db)
    .await?;
    let mut items = Vec::with_capacity(rows.len());
    for row in rows {
        let role = match row.try_get::<&str, _>("role")? {
            "Admin" => Role::Admin,
            "Member" => Role::Member,
            "Viewer" => Role::Viewer,
            _ => return Err(Failure::InvalidState),
        };
        let name: String = row.try_get("normalized_name")?;
        let revision: i64 = row.try_get("credential_version")?;
        if name.is_empty()
            || name.len() > 256
            || name.chars().any(char::is_control)
            || !(1..=9_007_199_254_740_991).contains(&revision)
        {
            return Err(Failure::InvalidState);
        }
        items.push(User {
            id: row.try_get("user_id")?,
            name,
            role,
            revision,
            disabled: row.try_get("disabled")?,
        });
    }
    Ok(Output::Users(items))
}

async fn members(
    db: &mut SqliteConnection,
    owner: &str,
    id: String,
    after: String,
) -> AuthResult<Output> {
    let revision = sqlx::query_scalar("SELECT coalesce((SELECT max(acl_revision) FROM membership_audit
        WHERE project_id=p.project_id),1) FROM projects p WHERE project_id=? AND owner_id=? AND removed=0")
        .bind(&id).bind(owner).fetch_optional(&mut *db).await?;
    let Some(revision) = revision else {
        return Ok(Output::Denied);
    };
    let rows=sqlx::query("SELECT user_id,scope FROM project_members WHERE project_id=? AND user_id>? ORDER BY user_id LIMIT 64")
        .bind(id).bind(after).fetch_all(db).await?;
    let mut items = Vec::with_capacity(rows.len());
    for row in rows {
        items.push((
            row.try_get("user_id")?,
            Scope::decode(row.try_get("scope")?).ok_or(Failure::InvalidState)?,
        ));
    }
    Ok(Output::Members { revision, items })
}

impl DirectoryStore for Store {
    async fn directory(
        &mut self,
        actor: &PasswordSession,
        operation: Operation,
        clock: &Clock,
    ) -> AuthResult<Output> {
        let exposure = self.exposure();
        let mut tx = self.0.begin_with("BEGIN IMMEDIATE").await?;
        let now = clock()?;
        let (_, role) = current_authority(&mut tx, actor, now, exposure).await?;
        let output = match operation {
            Operation::List { .. } if !role.is_admin() => Output::Denied,
            Operation::List {
                project: None,
                after,
            } => users(&mut tx, after).await?,
            Operation::List {
                project: Some(project),
                after,
            } => members(&mut tx, &actor.user, project.encode(), after).await?,
            Operation::Edit {
                target,
                key,
                revision,
                change,
                proof,
            } => {
                let action = match change {
                    Edit::Role(next) => accounts::role_name(next),
                    Edit::Disable => "disable",
                };
                let receipt = Receipt::new(
                    &key,
                    serde_json::json!(["account", target, revision, action]),
                );
                if role.is_admin() && receipt.accepted(&mut tx, actor).await? {
                    tx.commit()
                        .await
                        .map_err(|e| Failure::Commit(Box::new(e)))?;
                    return Ok(Output::Applied);
                }
                let (change, purpose) = match change {
                    Edit::Role(role) => (AccountChange::SetRole(&target, role), Purpose::Role),
                    Edit::Disable => (AccountChange::Disable(&target), Purpose::Disable),
                };
                let authorized = match proof {
                    Some(proof) if role.is_admin() => {
                        step_up::consume(&mut tx, actor, &proof, now, purpose).await?
                    }
                    _ => false,
                };
                let result = if authorized {
                    let actual: Option<i64> =
                        sqlx::query_scalar("SELECT credential_version FROM users WHERE user_id=?")
                            .bind(&target)
                            .fetch_optional(&mut *tx)
                            .await?;
                    if actual != Some(revision) {
                        Output::Conflict
                    } else if accounts::update(
                        &mut tx,
                        &target,
                        change,
                        None,
                        now,
                        now,
                        self.1.as_ref(),
                    )
                    .await?
                    .is_some()
                    {
                        receipt.save(&mut tx, actor).await?;
                        Output::Applied
                    } else {
                        Output::Denied
                    }
                } else {
                    Output::Denied
                };
                let id = matches!(result, Output::Applied).then_some(target.as_str());
                accounts::record(&mut tx, actor, now, change, id).await?;
                result
            }
        };
        tx.commit()
            .await
            .map_err(|e| Failure::Commit(Box::new(e)))?;
        Ok(output)
    }
}
