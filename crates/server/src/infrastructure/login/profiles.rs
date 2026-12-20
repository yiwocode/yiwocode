//! Immutable project launch settings and append-only display edits. The caller
//! holds the project writer transaction and has rechecked administrator rights.
use super::step_up::one;
use crate::application::login::{
    Failure, PasswordSession,
    projects::{Error, Output, ProjectResult, SaveProfile},
};
use crate::domain::{
    authorization::ProjectId,
    profiles::{Alias, Launch, Managed, valid_name},
};
use sha2::{Digest, Sha256};
use sqlx::{Row, SqliteConnection, sqlite::SqliteRow};

const LIMIT: usize = 32;

fn read(row: SqliteRow) -> ProjectResult<Managed> {
    let name: String = row.try_get("name")?;
    let revision = row.try_get("revision")?;
    let edit = row.try_get("edit_revision")?;
    if !valid_name(&name) || revision < 1 || edit < revision {
        return Err(Failure::InvalidState.into());
    }
    Ok(Managed {
        alias: Alias::parse(row.try_get("profile_id")?).ok_or(Failure::InvalidState)?,
        name,
        revision,
        edit,
        launch: Launch::resolve(
            row.try_get("executable")?,
            row.try_get("model")?,
            row.try_get("environment")?,
        )
        .ok_or(Failure::InvalidState)?,
    })
}

pub(super) async fn list(
    db: &mut SqliteConnection,
    project: ProjectId,
) -> ProjectResult<Vec<Managed>> {
    let rows = sqlx::query(
        "SELECT profile_id,name,revision,edit_revision,executable,model,environment
        FROM current_profiles WHERE project_id=? ORDER BY profile_id LIMIT ?",
    )
    .bind(project.encode())
    .bind(LIMIT as i64 + 1)
    .fetch_all(db)
    .await?;
    if rows.len() > LIMIT {
        return Err(Failure::InvalidState.into());
    }
    rows.into_iter().map(read).collect()
}

pub(super) async fn save(
    db: &mut SqliteConnection,
    actor: &PasswordSession,
    server: &str,
    now: i64,
    input: SaveProfile,
) -> ProjectResult<Output> {
    let project = input.project.encode();
    let key = Sha256::digest(input.key.as_bytes());
    let items = list(db, input.project).await?;
    let current = items.iter().find(|p| p.alias == input.alias);
    let edit = input
        .expected_edit
        .unwrap_or(0)
        .checked_add(1)
        .filter(|n| *n <= 9007199254740991)
        .ok_or(Error::Conflict)?;
    if let Some(row) = sqlx::query(
        "SELECT e.profile_id,e.name,e.edit_revision,e.revision,v.executable,v.model,v.environment
        FROM profile_edits e JOIN profile_versions v USING(project_id,profile_id,revision)
        WHERE e.project_id=? AND e.user_id=? AND e.request_key=?",
    )
    .bind(&project)
    .bind(&actor.user)
    .bind(key.as_slice())
    .fetch_optional(&mut *db)
    .await?
    {
        let receipt = read(row)?;
        if receipt.alias != input.alias
            || receipt.name != input.name
            || receipt.launch != input.launch
            || receipt.edit != edit
        {
            return Err(Error::Key);
        }
        if current.map(|p| p.edit) != Some(edit) {
            return Err(Error::Conflict);
        }
        return Ok(Output::Managed(receipt, true));
    }
    if current.map(|p| p.edit) != input.expected_edit || (current.is_none() && items.len() >= LIMIT)
    {
        return Err(Error::Conflict);
    }
    let mut revision = current.map_or(0, |p| p.revision);
    let reason = match current {
        None => "create",
        Some(p) if p.launch != input.launch => "launch",
        Some(_) => "metadata",
    };
    if current.is_none_or(|p| p.launch != input.launch) {
        revision += 1;
        one(sqlx::query("INSERT INTO profile_versions(project_id,profile_id,revision,executable,model,environment)
            VALUES(?,?,?,'mock',?,?)")
            .bind(&project).bind(input.alias.id()).bind(revision).bind(input.launch.model())
            .bind(input.launch.environment()).execute(&mut *db).await?.rows_affected())?;
    }
    one(sqlx::query(
        "INSERT INTO profile_edits(project_id,profile_id,edit_revision,revision,name,event_id,
        request_id,action,outcome,reason,request_key,server_id,user_id,device_id,recorded_at)
        VALUES(?,?,?,?,?,randomblob(16),randomblob(16),'profile.save','success',?,?,?,?,?,?)",
    )
    .bind(project)
    .bind(input.alias.id())
    .bind(edit)
    .bind(revision)
    .bind(&input.name)
    .bind(reason)
    .bind(key.as_slice())
    .bind(server)
    .bind(&actor.user)
    .bind(actor.binding.device.as_slice())
    .bind(now)
    .execute(db)
    .await?
    .rows_affected())?;
    Ok(Output::Managed(
        Managed {
            alias: input.alias,
            name: input.name,
            launch: input.launch,
            revision,
            edit,
        },
        true,
    ))
}

/// Resolve the immutable version, even when a newer launch has been published.
pub(super) async fn pinned(
    db: &mut SqliteConnection,
    project: ProjectId,
    row: &SqliteRow,
) -> ProjectResult<Option<Launch>> {
    let id: &str = row.try_get("profile_id")?;
    if !id.starts_with("mock-") {
        return Ok(None);
    }
    let stored = sqlx::query(
        "SELECT executable,model,environment FROM profile_versions
        WHERE project_id=? AND profile_id=? AND revision=? AND model=?",
    )
    .bind(project.encode())
    .bind(id)
    .bind(row.try_get::<i64, _>("profile_revision")?)
    .bind(row.try_get::<&str, _>("model")?)
    .fetch_optional(db)
    .await?;
    let Some(spec) = stored else { return Ok(None) };
    Ok(Some(
        Launch::resolve(
            spec.try_get("executable")?,
            spec.try_get("model")?,
            spec.try_get("environment")?,
        )
        .ok_or(Failure::InvalidState)?,
    ))
}
