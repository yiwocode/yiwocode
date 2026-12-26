//! The caller holds the writer transaction and has checked the owner's
//! active execution grant. Never derive permissions from a parameter row.
use super::step_up::one;
use crate::application::login::{
    Failure,
    projects::{Error, ProjectResult},
};
use crate::domain::profiles::{Launch, Overrides};
use sqlx::{Row, SqliteConnection};

pub(super) async fn session(db: &mut SqliteConnection, id: &str) -> ProjectResult<Overrides> {
    let row = sqlx::query("SELECT model,reasoning FROM session_parameters WHERE session_id=?")
        .bind(id)
        .fetch_optional(db)
        .await?;
    match row {
        Some(row) => Overrides::parse(row.try_get("model")?, row.try_get("reasoning")?)
            .ok_or_else(|| Failure::InvalidState.into()),
        None => Ok(Overrides::default()),
    }
}

pub(super) async fn save(
    db: &mut SqliteConnection,
    id: &str,
    settings: Overrides,
) -> ProjectResult<()> {
    if settings != Overrides::default() {
        one(sqlx::query(
            "INSERT INTO session_parameters(session_id,model,reasoning) VALUES(?,?,?)",
        )
        .bind(id)
        .bind(settings.model())
        .bind(settings.reasoning())
        .execute(db)
        .await?
        .rows_affected())?;
    }
    Ok(())
}

pub(super) async fn resolve(
    db: &mut SqliteConnection,
    id: &str,
    turn: Overrides,
) -> ProjectResult<(Launch, bool)> {
    let (model,since): (String,i64) = sqlx::query_as(
        "SELECT model,since_revision FROM active_bindings WHERE session_id=? AND namespace='mock-local'",
    )
    .bind(id)
    .fetch_optional(&mut *db)
    .await?
    .ok_or(Error::Unsupported)?;
    // Only model and reasoning are projected here. Dispatch independently
    // restores the authorized environment from the pinned launch version.
    let profile = Launch::resolve("mock", &model, "standard").ok_or(Failure::InvalidState)?;
    let baseline = if since == 1 {
        profile.apply(session(db, id).await?)
    } else {
        profile
    };
    let invocation = baseline.apply(turn);
    let from = if turn == Overrides::default() {
        profile
    } else {
        baseline
    };
    Ok((invocation, from.model() != invocation.model()))
}

pub(super) async fn snapshot(
    db: &mut SqliteConnection,
    command: &str,
    settings: Launch,
) -> ProjectResult<()> {
    one(
        sqlx::query("INSERT INTO turn_parameters(command_id,model,reasoning) VALUES(?,?,?)")
            .bind(command)
            .bind(settings.model())
            .bind(settings.reasoning())
            .execute(db)
            .await?
            .rows_affected(),
    )?;
    Ok(())
}

/// Snapshot only the admitted tool set. Device and server authority are
/// checked separately at dispatch. Native host policy still gates each tool.
pub(super) async fn grok_scope(db: &mut SqliteConnection, command: &str) -> ProjectResult<()> {
    if cfg!(any(target_os = "linux", windows)) {
        one(sqlx::query(
            "INSERT INTO grok_tool_scopes(command_id,scope) VALUES(?,'workspace-v1')",
        )
        .bind(command)
        .execute(db)
        .await?
        .rows_affected())?;
    }
    Ok(())
}
