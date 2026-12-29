//! Bootstrap one SQLite identity under the service's exclusive directory lock.

pub(crate) mod backup;
#[cfg(test)]
mod migration_tests;
mod migrations;
mod recovery;
pub(crate) mod restore;
pub(crate) mod retention;

use super::data;
use sqlx::sqlite::{SqliteConnectOptions, SqliteSynchronous};
use sqlx::{ConnectOptions, Connection, Executor, SqliteConnection};
use std::fs::{self, OpenOptions};
use std::io;
use std::path::{Path, PathBuf};
use std::time::Duration;

const NAME: &str = "yiwocode.sqlite3";
const CREATE_META: &str = "CREATE TABLE server_meta (
    singleton INTEGER PRIMARY KEY CHECK (singleton = 1),
    server_id TEXT NOT NULL CHECK (length(server_id) = 32 AND server_id NOT GLOB '*[^0-9a-f]*'),
    schema_version INTEGER NOT NULL CHECK (schema_version >= 0)
) STRICT";

type DatabaseResult<T> = Result<T, DatabaseError>;

#[derive(thiserror::Error)]
pub(crate) enum DatabaseError {
    #[error("database: retention batch changed or empty, preview again")]
    Retention,
    #[error("database: cannot inspect file")]
    Inspect(#[source] std::io::Error),
    #[error("database: invalid root")]
    Root(#[source] std::io::Error),
    #[error("database: cannot create file")]
    Create(#[source] std::io::Error),
    #[error("database: cannot check upgrade space")]
    SpaceCheck(#[source] std::io::Error),
    #[error("database: conflicting recovery point")]
    Conflict(#[source] std::io::Error),
    #[error("database: cannot establish recovery point")]
    Copy(#[source] std::io::Error),
    #[error("database: expected a writable regular file")]
    NotFile,
    #[cfg(unix)]
    #[error("database: expected a private file owned by the service user")]
    Ownership,
    #[error("database: expected a UTF-8 path")]
    PathEncoding,
    #[error("database: unexpected journal or sidecar")]
    Sidecar,
    #[error("database: integrity check failed")]
    Integrity,
    #[error("database: foreign key check failed")]
    ForeignKey,
    #[error("database: WAL unavailable")]
    Wal,
    #[error("database: invalid migration plan")]
    Plan,
    #[error("database: unsupported schema version")]
    UnsupportedVersion,
    #[error("database: migration history mismatch")]
    History,
    #[error("database: upgrade space estimate overflow")]
    SpaceOverflow,
    #[error("database: insufficient space for upgrade")]
    InsufficientSpace,
    #[error("database: invalid identity or unsupported format")]
    InvalidIdentity,
    #[error("database: backup validation failed")]
    Snapshot,
    #[error("database: restore factor verification failed")]
    Factor(#[source] crate::application::login::Failure),
    #[error("database: invalid backup directory")]
    BackupDirectory(#[source] data::DirectoryError),
    #[error("database: shutdown checkpoint incomplete")]
    Checkpoint,
    #[error("database: cannot establish recovery point")]
    MissingSource,
    #[error("database: recovery worker failed")]
    Worker(#[source] tokio::task::JoinError),
    #[error("database: SQLite operation failed")]
    Sqlite(#[from] sqlx::Error),
    #[error("{source}")]
    Cleanup {
        #[source]
        source: Box<Self>,
        _secondary: Box<Self>,
    },
    #[error("{source}")]
    Migration {
        version: i64,
        #[source]
        source: Box<Self>,
    },
}

impl std::fmt::Debug for DatabaseError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        std::fmt::Display::fmt(self, f)
    }
}

/// SQLite encodes the primary result in the low byte. Do not infer disk
/// pressure from an arbitrary I/O failure or a provider-supplied message.
pub(super) fn full(error: &sqlx::Error) -> bool {
    error
        .as_database_error()
        .and_then(|e| e.code())
        .and_then(|s| s.parse::<i32>().ok())
        .is_some_and(|code| code & 255 == 13)
}

impl DatabaseError {
    fn at_version(self, version: i64) -> Self {
        Self::Migration {
            version,
            source: Box::new(self),
        }
    }

    pub(crate) fn version(&self) -> Option<i64> {
        match self {
            Self::Cleanup { source, .. } => source.version(),
            Self::Migration { version, .. } => Some(*version),
            _ => None,
        }
    }

    pub(crate) fn cleanup_failed(&self) -> bool {
        match self {
            Self::Migration { source, .. } => source.cleanup_failed(),
            Self::Cleanup { .. } => true,
            _ => false,
        }
    }

    pub(crate) fn kind(&self) -> io::ErrorKind {
        match self {
            Self::Cleanup { source, .. } | Self::Migration { source, .. } => source.kind(),
            Self::Sqlite(error) if full(error) => io::ErrorKind::StorageFull,
            Self::Sqlite(_) => io::ErrorKind::Other,
            Self::Inspect(e)
            | Self::Root(e)
            | Self::Create(e)
            | Self::SpaceCheck(e)
            | Self::Conflict(e)
            | Self::Copy(e) => e.kind(),
            _ => io::ErrorKind::InvalidInput,
        }
    }
}

fn inspect(path: &Path) -> DatabaseResult<Option<u64>> {
    let meta = match fs::symlink_metadata(path) {
        Ok(meta) => meta,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(None),
        Err(error) => return Err(DatabaseError::Inspect(error)),
    };
    if !meta.is_file() || data::redirected(&meta) || meta.permissions().readonly() {
        return Err(DatabaseError::NotFile);
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        if meta.uid() != rustix::process::geteuid().as_raw()
            || meta.mode() & 0o077 != 0
            || meta.nlink() != 1
        {
            return Err(DatabaseError::Ownership);
        }
    }
    Ok(Some(meta.len()))
}

pub(crate) struct DatabasePath {
    file: PathBuf,
    fresh: bool,
}

pub(crate) fn present(root: &Path) -> DatabaseResult<bool> {
    Ok(inspect(&root.join(NAME))?.is_some())
}

pub(crate) fn prepare(root: &Path) -> DatabaseResult<DatabasePath> {
    prepare_file(root, true)
}

pub(crate) fn existing(root: &Path) -> DatabaseResult<DatabasePath> {
    prepare_file(root, false)
}

fn prepare_file(root: &Path, create: bool) -> DatabaseResult<DatabasePath> {
    // Absolute paths cannot be interpreted as user-supplied SQLite file: URIs.
    let root = std::path::absolute(root).map_err(DatabaseError::Root)?;
    let file = root.join(NAME);
    if file.to_str().is_none() {
        return Err(DatabaseError::PathEncoding);
    }
    let fresh = inspect(&file)?.is_none();
    // Offline setup may leave uncheckpointed changes if interrupted.
    // Never ignore pending writes when probing an immutable main file.
    for suffix in ["-journal", "-wal", "-shm"] {
        if let Some(len) = inspect(&root.join(format!("{NAME}{suffix}")))?
            && (fresh || suffix == "-journal" || (suffix == "-wal" && len != 0))
        {
            return Err(DatabaseError::Sidecar);
        }
    }
    if fresh && !create {
        return Err(DatabaseError::NotFile);
    }
    if fresh {
        let mut options = OpenOptions::new();
        options.write(true).create_new(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            options.mode(0o600);
        }
        options.open(&file).map_err(DatabaseError::Create)?;
    }
    Ok(DatabasePath { file, fresh })
}

fn options(path: &Path) -> SqliteConnectOptions {
    SqliteConnectOptions::new()
        .filename(path)
        .foreign_keys(true)
        .pragma("trusted_schema", "OFF")
        .synchronous(SqliteSynchronous::Full)
        .busy_timeout(Duration::from_secs(1))
}

async fn initialize(db: &mut SqliteConnection) -> DatabaseResult<()> {
    let mut tx = db.begin().await?;
    tx.execute("PRAGMA application_id = 0x5949574f").await?;
    tx.execute(CREATE_META).await?;
    tx.execute("INSERT INTO server_meta VALUES (1, lower(hex(randomblob(16))), 0)")
        .await?;
    verify_metadata(&mut tx, &[]).await?;
    check_integrity(&mut tx).await?;
    tx.commit().await.map_err(DatabaseError::from)
}

async fn validate(db: &mut SqliteConnection) -> sqlx::Result<bool> {
    validate_as(db, 0x5949_574f).await
}

async fn validate_as(db: &mut SqliteConnection, format: i64) -> sqlx::Result<bool> {
    let id: i64 = sqlx::query_scalar("PRAGMA application_id")
        .fetch_one(&mut *db)
        .await?;
    if id != format {
        return Ok(false);
    }
    // Check the bootstrap format before evaluating any columns of an unknown object.
    let table: bool = sqlx::query_scalar(
        "SELECT EXISTS (SELECT 1 FROM sqlite_schema
                        WHERE type='table' AND name='server_meta' AND sql = ?)",
    )
    .bind(CREATE_META)
    .fetch_one(&mut *db)
    .await?;
    if !table {
        return Ok(false);
    }
    let rows: Vec<bool> = sqlx::query_scalar(
        "SELECT singleton = 1 AND typeof(server_id) = 'text'
            AND length(CAST(server_id AS BLOB)) = 32 AND length(server_id) = 32
            AND server_id NOT GLOB '*[^0-9a-f]*' FROM server_meta LIMIT 2",
    )
    .fetch_all(db)
    .await?;
    Ok(rows == [true])
}

async fn verify_metadata(
    db: &mut SqliteConnection,
    steps: &[migrations::Migration],
) -> DatabaseResult<usize> {
    if !validate(db).await? {
        return Err(DatabaseError::InvalidIdentity);
    }
    migrations::applied(db, steps).await
}

// SQLite omits CHECK expressions when parsing a read-only database. Use the
// service connection before any migration SQL and before each commit.
async fn check_integrity(db: &mut SqliteConnection) -> DatabaseResult<()> {
    // Limit the error count, not the coverage. A quick check skips index consistency.
    let status: String = sqlx::query_scalar("PRAGMA main.integrity_check(1)")
        .fetch_one(&mut *db)
        .await?;
    if status != "ok" {
        return Err(DatabaseError::Integrity);
    }
    if sqlx::query("PRAGMA main.foreign_key_check")
        .fetch_optional(db)
        .await?
        .is_some()
    {
        return Err(DatabaseError::ForeignKey);
    }
    Ok(())
}

const NATIVE_NOTIFICATION_SCHEMA: &str = include_str!("database/050_native_notifications.sql");
const ACTION_GRANTS_SCHEMA: &str = include_str!("database/067_action_grants.sql");
const GROK_FORKS_SCHEMA: &str = include_str!("database/066_grok_forks.sql");
const READ_GRANTS_SCHEMA: &str = include_str!("database/065_read_grants.sql");
const CODEX_SERVICES_SCHEMA: &str = include_str!("database/064_codex_services.sql");
const RPI_TRANSFERS_SCHEMA: &str = include_str!("database/063_rpi_transfers.sql");
const PI_BRANCHES_SCHEMA: &str = include_str!("database/062_pi_branches.sql");
const CLAUDE_HISTORY_SCHEMA: &str = include_str!("database/061_claude_history.sql");
const CLAUDE_FORKS_SCHEMA: &str = include_str!("database/060_claude_forks.sql");
const GROK_TOOLS_SCHEMA: &str = include_str!("database/059_grok_tools.sql");
const RPI_INPUTS_SCHEMA: &str = include_str!("database/058_rpi_inputs.sql");
const PI_INPUTS_SCHEMA: &str = include_str!("database/057_pi_inputs.sql");
const CLAUDE_INPUTS_SCHEMA: &str = include_str!("database/056_claude_inputs.sql");
const PI_TOOLS_SCHEMA: &str = include_str!("database/055_pi_tools.sql");
const MANAGED_BRANCH_SCHEMA: &str = include_str!("database/054_managed_branch.sql");
const GROK_SCHEMA: &str = include_str!("database/053_grok.sql");
const PI_SCHEMA: &str = include_str!("database/052_pi.sql");
const HISTORY_READ_SCHEMA: &str = include_str!("database/051_history_reads.sql");
const NATIVE_TRANSFER_SCHEMA: &str = include_str!("database/049_native_transfers.sql");
const NATIVE_HISTORY_SCHEMA: &str = include_str!("database/048_native_history.sql");
const ACP_SCHEMA: &str = include_str!("database/047_acp.sql");
const AGY_SCHEMA: &str = include_str!("database/046_agy.sql");
const CLAUDE_SCHEMA: &str = include_str!("database/045_claude.sql");
const MANAGED_SCHEMA: &str = include_str!("database/044_managed_access.sql");
const INPUT_SCHEMA: &str = include_str!("database/043_coding_inputs.sql");
const COMPOSER_SCHEMA: &str = include_str!("database/042_composer.sql");
const RPI_SCHEMA: &str = include_str!("database/041_rpi.sql");
const CODING_SCHEMA: &str = include_str!("database/040_coding.sql");
const NATIVE_SCHEMA: &str = include_str!("database/039_native_profiles.sql");
const RENEWAL_SCHEMA: &str = include_str!("database/038_renewal.sql");
const RETENTION_SCHEMA: &str = include_str!("database/037_retention.sql");
const ADMINISTRATION_SCHEMA: &str = include_str!("database/036_administration.sql");
const NOTIFICATIONS_SCHEMA: &str = include_str!("database/035_notifications.sql");
const HISTORY_HOLDS_SCHEMA: &str = include_str!("database/034_history_holds.sql");
const DEADLINES_SCHEMA: &str = include_str!("database/033_approval_deadlines.sql");
const SETTINGS_SCHEMA: &str = include_str!("database/032_settings.sql");
const GIT_SCHEMA: &str = include_str!("database/031_git.sql");
const WORKTREE_SCHEMA: &str = include_str!("database/030_worktrees.sql");
const DELIVERY_SCHEMA: &str = include_str!("database/029_delivery.sql");
const HANDOFF_SCHEMA: &str = include_str!("database/028_handoff.sql");
const ATTACHMENTS_SCHEMA: &str = include_str!("database/027_attachments.sql");
const INTERACTIONS_SCHEMA: &str = include_str!("database/026_interactions.sql");
const QUEUE_SCHEMA: &str = include_str!("database/025_queue.sql");
const SHARES_SCHEMA: &str = include_str!("database/024_shares.sql");
const ARCHIVE_SCHEMA: &str = include_str!("database/023_archive.sql");
const HISTORY_SCHEMA: &str = include_str!("database/022_history.sql");
const PARAMETERS_SCHEMA: &str = include_str!("database/021_parameters.sql");
const PROFILE_SCHEMA: &str = include_str!("database/020_profiles.sql");
const PROBE_SCHEMA: &str = include_str!("database/019_probe.sql");
const RESOLUTION_SCHEMA: &str = include_str!("database/018_resolution.sql");
const DISPATCH_SCHEMA: &str = include_str!("database/017_dispatch.sql");
const TIMELINE_SCHEMA: &str = include_str!("database/016_timeline.sql");
const PROJECTION_SCHEMA: &str = include_str!("database/015_projections.sql");
const COMMAND_SCHEMA: &str = include_str!("database/014_commands.sql");
const BINDING_SCHEMA: &str = include_str!("database/013_bindings.sql");
const SESSION_SCHEMA: &str = include_str!("database/012_sessions.sql");
const MEMBERSHIP_SCHEMA: &str = include_str!("database/011_membership.sql");
const PROJECT_SCHEMA: &str = include_str!("database/010_projects.sql");
const ACCOUNT_SCHEMA: &str = include_str!("database/009_accounts.sql");
const RECOVERY_SCHEMA: &str = include_str!("database/008_recovery.sql");
const AUDIT_SCHEMA: &str = include_str!("database/007_audit.sql");
const MANAGEMENT_SCHEMA: &str = include_str!("database/006_device_management.sql");
const DEVICE_SCHEMA: &str = include_str!("database/005_devices.sql");
const MFA_SCHEMA: &str = include_str!("database/004_mfa.sql");
const STEP_UP_SCHEMA: &str = include_str!("database/003_step_up.sql");
const LOGIN_SCHEMA: &str = include_str!("database/002_login.sql");

// The migration history authenticates neither live DDL nor extra triggers.
// Check all identity objects before either direct handler can accept input.
async fn check_identity_schema(db: &mut SqliteConnection) -> DatabaseResult<usize> {
    verify_identity_objects(
        db,
        RENEWAL_SCHEMA,
        MANAGED_BRANCH_SCHEMA,
        Some(ACTION_GRANTS_SCHEMA),
    )
    .await
}

async fn verify_identity_objects(
    db: &mut SqliteConnection,
    devices: &str,
    worktrees: &str,
    interactions: Option<&str>,
) -> DatabaseResult<usize> {
    let actions = interactions == Some(ACTION_GRANTS_SCHEMA);
    let grok_forks = actions || interactions == Some(GROK_FORKS_SCHEMA);
    let grants = grok_forks || interactions == Some(READ_GRANTS_SCHEMA);
    let codex_services = grants || interactions == Some(CODEX_SERVICES_SCHEMA);
    let rpi_transfers = codex_services || interactions == Some(RPI_TRANSFERS_SCHEMA);
    let pi_branches = rpi_transfers || interactions == Some(PI_BRANCHES_SCHEMA);
    let history = pi_branches || interactions == Some(CLAUDE_HISTORY_SCHEMA);
    let claude = history || interactions == Some(CLAUDE_FORKS_SCHEMA);
    let grok_tools = claude || interactions == Some(GROK_TOOLS_SCHEMA);
    let interactions = if grok_tools {
        Some(RPI_INPUTS_SCHEMA)
    } else {
        interactions
    };
    let mut expected: Vec<&str> = [
        super::admin::SCHEMA,
        LOGIN_SCHEMA,
        MFA_SCHEMA,
        DEVICE_SCHEMA,
        MANAGEMENT_SCHEMA,
    ]
    .into_iter()
    .flat_map(|script| script.split(';'))
    .map(str::trim)
    .filter(|statement| {
        statement.starts_with("CREATE ") && !statement.starts_with("CREATE TABLE device_families ")
    })
    .chain(
        devices
            .split(';')
            .map(str::trim)
            .filter(|s| s.starts_with("CREATE TABLE device_families ")),
    )
    .collect();
    // Migrations from 007 onward separate DDL with blank lines. Trigger bodies contain
    // interior semicolons. SQLite stores the text without its final terminator.
    expected.extend(
        [
            if actions { ACTION_GRANTS_SCHEMA } else { "" },
            if grok_forks { GROK_FORKS_SCHEMA } else { "" },
            if grants { READ_GRANTS_SCHEMA } else { "" },
            if codex_services {
                CODEX_SERVICES_SCHEMA
            } else {
                ""
            },
            if rpi_transfers {
                RPI_TRANSFERS_SCHEMA
            } else {
                ""
            },
            if pi_branches { PI_BRANCHES_SCHEMA } else { "" },
            if history { CLAUDE_HISTORY_SCHEMA } else { "" },
            if claude { CLAUDE_FORKS_SCHEMA } else { "" },
            if grok_tools { GROK_TOOLS_SCHEMA } else { "" },
            if interactions.is_some() {
                PI_TOOLS_SCHEMA
            } else {
                ""
            },
            if interactions == Some(RPI_INPUTS_SCHEMA) {
                RPI_INPUTS_SCHEMA
            } else {
                ""
            },
            if interactions == Some(PI_INPUTS_SCHEMA) || interactions == Some(RPI_INPUTS_SCHEMA) {
                PI_INPUTS_SCHEMA
            } else if interactions == Some(CLAUDE_INPUTS_SCHEMA) {
                CLAUDE_INPUTS_SCHEMA
            } else {
                ""
            },
            AUDIT_SCHEMA,
            RECOVERY_SCHEMA,
            ACCOUNT_SCHEMA,
            PROJECT_SCHEMA,
            MEMBERSHIP_SCHEMA,
            SESSION_SCHEMA,
            BINDING_SCHEMA,
            COMMAND_SCHEMA,
            PROJECTION_SCHEMA,
            TIMELINE_SCHEMA,
            DISPATCH_SCHEMA,
            RESOLUTION_SCHEMA,
            PROBE_SCHEMA,
            PROFILE_SCHEMA,
            PARAMETERS_SCHEMA,
            HISTORY_SCHEMA,
            ARCHIVE_SCHEMA,
            SHARES_SCHEMA,
            if devices == RENEWAL_SCHEMA {
                NATIVE_TRANSFER_SCHEMA
            } else {
                ""
            },
            if devices == RENEWAL_SCHEMA {
                NATIVE_HISTORY_SCHEMA
            } else {
                ""
            },
            if devices == RENEWAL_SCHEMA {
                GROK_SCHEMA
            } else {
                ""
            },
            if devices == RENEWAL_SCHEMA {
                PI_SCHEMA
            } else {
                ""
            },
            if devices == RENEWAL_SCHEMA {
                ACP_SCHEMA
            } else {
                ""
            },
            if devices == RENEWAL_SCHEMA {
                AGY_SCHEMA
            } else {
                ""
            },
            if devices == RENEWAL_SCHEMA {
                CLAUDE_SCHEMA
            } else {
                ""
            },
            if devices == RENEWAL_SCHEMA {
                INPUT_SCHEMA
            } else {
                ""
            },
            if devices == RENEWAL_SCHEMA {
                MANAGED_SCHEMA
            } else {
                ""
            },
            QUEUE_SCHEMA,
            INTERACTIONS_SCHEMA,
            ATTACHMENTS_SCHEMA,
            HANDOFF_SCHEMA,
            DELIVERY_SCHEMA,
            worktrees,
            GIT_SCHEMA,
            SETTINGS_SCHEMA,
            DEADLINES_SCHEMA,
            HISTORY_HOLDS_SCHEMA,
            NOTIFICATIONS_SCHEMA,
            if devices == RENEWAL_SCHEMA {
                NATIVE_NOTIFICATION_SCHEMA
            } else {
                ""
            },
            ADMINISTRATION_SCHEMA,
            RETENTION_SCHEMA,
            if devices == RENEWAL_SCHEMA {
                HISTORY_READ_SCHEMA
            } else {
                ""
            },
            if devices == RENEWAL_SCHEMA {
                RPI_SCHEMA
            } else {
                ""
            },
            if devices == RENEWAL_SCHEMA {
                CODING_SCHEMA
            } else {
                ""
            },
            if devices == RENEWAL_SCHEMA {
                NATIVE_SCHEMA
            } else {
                ""
            },
        ]
        .into_iter()
        .flat_map(|schema| {
            schema.trim().split("\n\n").filter(move |ddl| {
                ddl.starts_with("CREATE ")
                    && !(rpi_transfers
                        && schema == NATIVE_TRANSFER_SCHEMA
                        && ddl.starts_with("CREATE TRIGGER native_transfers_no_replace "))
                    && !(history
                        && schema == NATIVE_HISTORY_SCHEMA
                        && ddl.starts_with("CREATE TRIGGER history_import_no_replace "))
                    && !ddl.starts_with("CREATE TEMP ")
                    && !(interactions.is_some_and(|current| schema != current)
                        && ddl.starts_with("CREATE VIEW live_requests "))
                    && !(interactions.is_some()
                        && schema != PI_TOOLS_SCHEMA
                        && (ddl.starts_with("CREATE VIEW current_responders ")
                            || ddl.starts_with("CREATE VIEW notification_access ")))
                    && !(devices == RENEWAL_SCHEMA
                        && ((schema == NOTIFICATIONS_SCHEMA
                            && ddl.starts_with("CREATE VIEW notification_access "))
                            || (schema == RPI_SCHEMA
                                && !ddl.starts_with("CREATE UNIQUE INDEX rpi_threads "))
                            || (schema == ACP_SCHEMA
                                && !ddl.starts_with("CREATE UNIQUE INDEX acp_threads "))
                            || (schema == PI_SCHEMA
                                && !ddl.starts_with("CREATE UNIQUE INDEX pi_threads ")
                                && !ddl.starts_with("CREATE TABLE pi_history ")
                                && !ddl.starts_with("CREATE TRIGGER pi_history_"))
                            || (schema == GROK_SCHEMA
                                && (ddl.starts_with("CREATE VIEW active_coding ")
                                    || ddl.starts_with(
                                        "CREATE TRIGGER history_import_no_replace ",
                                    )))
                            || (schema == AGY_SCHEMA
                                && !ddl.starts_with("CREATE UNIQUE INDEX agy_threads "))
                            || (schema == CLAUDE_SCHEMA
                                && !(ddl.starts_with("CREATE UNIQUE INDEX claude_threads ")
                                    || ddl.starts_with("CREATE VIEW live_requests ")))
                            || (schema == INPUT_SCHEMA
                                && ddl.starts_with("CREATE VIEW live_requests "))
                            || (schema == MANAGED_SCHEMA
                                && (ddl.starts_with("CREATE VIEW current_responders ")
                                    || ddl.starts_with("CREATE VIEW current_session_views ")))
                            || (schema == SHARES_SCHEMA
                                && ddl.starts_with("CREATE VIEW current_session_views "))
                            || (schema == CODING_SCHEMA
                                && (ddl.starts_with("CREATE TABLE coding_opens ")
                                    || ddl.starts_with("CREATE VIEW live_requests ")
                                    || ddl.starts_with("CREATE VIEW current_responders ")
                                    || ddl.starts_with("CREATE TRIGGER coding_opens_")
                                    || ddl
                                        .starts_with("CREATE TRIGGER session_initial_binding ")))
                            || (schema == HISTORY_SCHEMA
                                && ddl.starts_with("CREATE TRIGGER session_initial_binding "))
                            || (schema == INTERACTIONS_SCHEMA
                                && (ddl.starts_with("CREATE TABLE interaction_requests ")
                                    || ddl.starts_with("CREATE TRIGGER request_")))
                            || (schema == DEADLINES_SCHEMA
                                && ddl
                                    .starts_with("CREATE TRIGGER approval_deadline_no_replace "))
                            || (schema == DELIVERY_SCHEMA
                                && (ddl.starts_with("CREATE TRIGGER binding_matches_session ")
                                    || ddl.starts_with(
                                        "CREATE TRIGGER history_import_no_replace ",
                                    )
                                    || ddl.starts_with("CREATE VIEW current_responders ")
                                    || ddl.starts_with("CREATE VIEW live_requests ")))))
                    && !ddl.starts_with("CREATE TABLE request_copy ")
                    && !(schema == PROJECTION_SCHEMA
                        && ddl.starts_with("CREATE TRIGGER event_no_update "))
                    && !(schema == SETTINGS_SCHEMA
                        && (ddl.starts_with("CREATE TABLE recent_auth ")
                            || ddl.starts_with("CREATE TABLE step_up_audit ")
                            || ddl.starts_with("CREATE INDEX proof_")
                            || ddl.starts_with("CREATE INDEX step_up_")
                            || ddl.starts_with("CREATE TRIGGER step_up_")))
                    && !(schema == AUDIT_SCHEMA
                        && (ddl.starts_with("CREATE INDEX step_up_")
                            || ddl.starts_with("CREATE TRIGGER step_up_")))
                    && !(schema == INTERACTIONS_SCHEMA
                        && (ddl.starts_with("CREATE TRIGGER history_import_no_replace ")
                            || ddl.starts_with("CREATE VIEW current_responders ")
                            || ddl.starts_with("CREATE VIEW live_requests ")))
                    && !ddl.starts_with("CREATE TABLE binding_copy ")
                    && !ddl.starts_with("CREATE TABLE import_copy ")
                    && !(schema == HISTORY_SCHEMA
                        && (ddl.starts_with("CREATE TABLE history_imports ")
                            || ddl.starts_with("CREATE TRIGGER history_import_")))
                    && !(schema == BINDING_SCHEMA
                        && (ddl.starts_with("CREATE TABLE bindings ")
                            || ddl.starts_with("CREATE TRIGGER binding_")))
                    && !(schema == HANDOFF_SCHEMA
                        && ddl.starts_with("CREATE VIEW available_dispatch "))
                    && !((schema == BINDING_SCHEMA
                        || schema == PROBE_SCHEMA
                        || schema == PROFILE_SCHEMA)
                        && ddl.starts_with("CREATE TRIGGER session_initial_binding "))
            })
        })
        .map(|ddl| ddl.trim_end_matches(';')),
    );
    expected.sort_unstable();
    let actual: Vec<String> = sqlx::query_scalar(
        "SELECT sql FROM sqlite_schema WHERE sql IS NOT NULL AND tbl_name COLLATE NOCASE
         IN ('users','bootstrap_audit','password_policy','password_attempts','password_audit',
             'recent_auth','step_up_audit','mfa_factors','mfa_challenges','mfa_recovery','mfa_audit',
             'device_families','device_tokens','device_audit','device_management_audit','audit_queries',
             'recovery_audit','account_audit','projects','workspaces','project_audit','project_members','membership_audit','project_ancestors',
             'sessions','session_creation_audit','bindings','native_leases','commands','turns','events','outbox','items',
             'dispatch_grants','dispatch_claims','dispatch_attempts','dispatch_audit','dispatch_resolutions','coding_opens','active_coding','native_transfers','coding_turns','pi_history','pi_branches','pi_history_effects','pi_branch_sources','grok_history','grok_tool_scopes','grok_forks','grok_compactable','grok_fork_sources','claude_forks','claude_fork_sources','claude_checkpoints','coding_approvals','optional_actions','action_grants','action_attempts','optional_reads','read_grants','read_attempts','coding_inputs','input_formats','codex_profile_services','codex_settings','native_queue_turns','coding_command_models','codex_forks','codex_fork_sources','coding_services','native_profile_edits','profile_versions','profile_edits','current_profiles','session_parameters','turn_parameters','history_imports','history_items','session_transitions','archived_sessions','session_shares','current_session_views','queue_entries','queue_events','dispatch_candidates','session_controls','current_responders','interaction_requests','live_requests','attachments','handoff_holds','handoff_log','available_dispatch','active_bindings','session_access_versions','handoff_attempts','handoff_outcomes','handoff_closures','unresolved_handoffs','worktree_attempts','worktree_results','managed_worktrees','git_previews','git_attempts','git_results','settings_revisions','approval_deadlines','history_holds','ready_dispatch','administration_receipts','notifications','notification_access','visible_notifications','retention_batches','attachment_links','attachment_tombstones','compact_items','compact_candidates','retained_events')
         ORDER BY sql LIMIT ?",
    )
    .bind(expected.len() as i64 + 1)
    .fetch_all(db)
    .await?;
    if actual != expected {
        return Err(DatabaseError::InvalidIdentity);
    }
    Ok(expected.len())
}

const PLAN: &[migrations::Migration] = &[
    migrations::Migration {
        version: 1,
        sql: super::admin::SCHEMA,
    },
    migrations::Migration {
        version: 2,
        sql: LOGIN_SCHEMA,
    },
    migrations::Migration {
        version: 3,
        sql: STEP_UP_SCHEMA,
    },
    migrations::Migration {
        version: 4,
        sql: MFA_SCHEMA,
    },
    migrations::Migration {
        version: 5,
        sql: DEVICE_SCHEMA,
    },
    migrations::Migration {
        version: 6,
        sql: MANAGEMENT_SCHEMA,
    },
    migrations::Migration {
        version: 7,
        sql: AUDIT_SCHEMA,
    },
    migrations::Migration {
        version: 8,
        sql: RECOVERY_SCHEMA,
    },
    migrations::Migration {
        version: 9,
        sql: ACCOUNT_SCHEMA,
    },
    migrations::Migration {
        version: 10,
        sql: PROJECT_SCHEMA,
    },
    migrations::Migration {
        version: 11,
        sql: MEMBERSHIP_SCHEMA,
    },
    migrations::Migration {
        version: 12,
        sql: SESSION_SCHEMA,
    },
    migrations::Migration {
        version: 13,
        sql: BINDING_SCHEMA,
    },
    migrations::Migration {
        version: 14,
        sql: COMMAND_SCHEMA,
    },
    migrations::Migration {
        version: 15,
        sql: PROJECTION_SCHEMA,
    },
    migrations::Migration {
        version: 16,
        sql: TIMELINE_SCHEMA,
    },
    migrations::Migration {
        version: 17,
        sql: DISPATCH_SCHEMA,
    },
    migrations::Migration {
        version: 18,
        sql: RESOLUTION_SCHEMA,
    },
    migrations::Migration {
        version: 19,
        sql: PROBE_SCHEMA,
    },
    migrations::Migration {
        version: 20,
        sql: PROFILE_SCHEMA,
    },
    migrations::Migration {
        version: 21,
        sql: PARAMETERS_SCHEMA,
    },
    migrations::Migration {
        version: 22,
        sql: HISTORY_SCHEMA,
    },
    migrations::Migration {
        version: 23,
        sql: ARCHIVE_SCHEMA,
    },
    migrations::Migration {
        version: 24,
        sql: SHARES_SCHEMA,
    },
    migrations::Migration {
        version: 25,
        sql: QUEUE_SCHEMA,
    },
    migrations::Migration {
        version: 26,
        sql: INTERACTIONS_SCHEMA,
    },
    migrations::Migration {
        version: 27,
        sql: ATTACHMENTS_SCHEMA,
    },
    migrations::Migration {
        version: 28,
        sql: HANDOFF_SCHEMA,
    },
    migrations::Migration {
        version: 29,
        sql: DELIVERY_SCHEMA,
    },
    migrations::Migration {
        version: 30,
        sql: WORKTREE_SCHEMA,
    },
    migrations::Migration {
        version: 31,
        sql: GIT_SCHEMA,
    },
    migrations::Migration {
        version: 32,
        sql: SETTINGS_SCHEMA,
    },
    migrations::Migration {
        version: 33,
        sql: DEADLINES_SCHEMA,
    },
    migrations::Migration {
        version: 34,
        sql: HISTORY_HOLDS_SCHEMA,
    },
    migrations::Migration {
        version: 35,
        sql: NOTIFICATIONS_SCHEMA,
    },
    migrations::Migration {
        version: 36,
        sql: ADMINISTRATION_SCHEMA,
    },
    migrations::Migration {
        version: 37,
        sql: RETENTION_SCHEMA,
    },
    migrations::Migration {
        version: 38,
        sql: RENEWAL_SCHEMA,
    },
    migrations::Migration {
        version: 39,
        sql: NATIVE_SCHEMA,
    },
    migrations::Migration {
        version: 40,
        sql: CODING_SCHEMA,
    },
    migrations::Migration {
        version: 41,
        sql: RPI_SCHEMA,
    },
    migrations::Migration {
        version: 42,
        sql: COMPOSER_SCHEMA,
    },
    migrations::Migration {
        version: 43,
        sql: INPUT_SCHEMA,
    },
    migrations::Migration {
        version: 44,
        sql: MANAGED_SCHEMA,
    },
    migrations::Migration {
        version: 45,
        sql: CLAUDE_SCHEMA,
    },
    migrations::Migration {
        version: 46,
        sql: AGY_SCHEMA,
    },
    migrations::Migration {
        version: 47,
        sql: ACP_SCHEMA,
    },
    migrations::Migration {
        version: 48,
        sql: NATIVE_HISTORY_SCHEMA,
    },
    migrations::Migration {
        version: 49,
        sql: NATIVE_TRANSFER_SCHEMA,
    },
    migrations::Migration {
        version: 50,
        sql: NATIVE_NOTIFICATION_SCHEMA,
    },
    migrations::Migration {
        version: 51,
        sql: HISTORY_READ_SCHEMA,
    },
    migrations::Migration {
        version: 52,
        sql: PI_SCHEMA,
    },
    migrations::Migration {
        version: 53,
        sql: GROK_SCHEMA,
    },
    migrations::Migration {
        version: 54,
        sql: MANAGED_BRANCH_SCHEMA,
    },
    migrations::Migration {
        version: 55,
        sql: PI_TOOLS_SCHEMA,
    },
    migrations::Migration {
        version: 56,
        sql: CLAUDE_INPUTS_SCHEMA,
    },
    migrations::Migration {
        version: 57,
        sql: PI_INPUTS_SCHEMA,
    },
    migrations::Migration {
        version: 58,
        sql: RPI_INPUTS_SCHEMA,
    },
    migrations::Migration {
        version: 59,
        sql: GROK_TOOLS_SCHEMA,
    },
    migrations::Migration {
        version: 60,
        sql: CLAUDE_FORKS_SCHEMA,
    },
    migrations::Migration {
        version: 61,
        sql: CLAUDE_HISTORY_SCHEMA,
    },
    migrations::Migration {
        version: 62,
        sql: PI_BRANCHES_SCHEMA,
    },
    migrations::Migration {
        version: 63,
        sql: RPI_TRANSFERS_SCHEMA,
    },
    migrations::Migration {
        version: 64,
        sql: CODEX_SERVICES_SCHEMA,
    },
    migrations::Migration {
        version: 65,
        sql: READ_GRANTS_SCHEMA,
    },
    migrations::Migration {
        version: 66,
        sql: GROK_FORKS_SCHEMA,
    },
    migrations::Migration {
        version: 67,
        sql: ACTION_GRANTS_SCHEMA,
    },
];
pub(crate) async fn open(path: DatabasePath) -> DatabaseResult<SqliteConnection> {
    let mut db = open_with(path, PLAN, recovery::LOCAL).await?;
    if let Err(error) = check_identity_schema(&mut db).await {
        return finish(Err(error), close(db).await);
    }
    if let Err(error) = retention::verify(&mut db).await {
        return finish(Err(error), close(db).await);
    }
    Ok(db)
}

async fn open_with(
    path: DatabasePath,
    plan: &[migrations::Migration],
    storage: recovery::Storage,
) -> DatabaseResult<SqliteConnection> {
    let steps = migrations::ordered(plan)?;
    let options = options(&path.file);
    let applied = if path.fresh {
        0
    } else {
        // Even a normal read-only WAL connection may create or change sidecars.
        let mut probe = options
            .clone()
            .read_only(true)
            .immutable(true)
            .connect()
            .await?;
        let result = verify_metadata(&mut probe, &steps).await;
        finish(result, close(probe).await)?
    };
    if !path.fresh
        && let Some(next) = steps.get(applied)
    {
        let version = applied.checked_sub(1).map_or(0, |i| steps[i].version);
        tokio::task::spawn_blocking(move || recovery::protect(&path.file, version, storage))
            .await
            .map_err(DatabaseError::Worker)?
            .map_err(|error| error.at_version(i64::from(next.version)))?;
    }
    let mut db = options.connect().await?;
    let result = async {
        if path.fresh {
            initialize(&mut db).await?;
        } else {
            // Exercise write access without changing data. SQLite can fall back
            // to a read-only handle even when read-write access was requested.
            let mut tx = db.begin_with("BEGIN IMMEDIATE").await?;
            check_integrity(&mut tx).await?;
            tx.rollback().await?;
        }
        for (index, step) in steps.iter().enumerate().skip(applied) {
            // A table rebuild must not erase evidence of legacy DDL drift.
            if step.sql == RENEWAL_SCHEMA {
                verify_identity_objects(&mut db, DEVICE_SCHEMA, WORKTREE_SCHEMA, None).await?;
            } else if step.sql == MANAGED_BRANCH_SCHEMA {
                verify_identity_objects(&mut db, RENEWAL_SCHEMA, WORKTREE_SCHEMA, None).await?;
            } else if step.sql == PI_TOOLS_SCHEMA {
                verify_identity_objects(&mut db, RENEWAL_SCHEMA, MANAGED_BRANCH_SCHEMA, None)
                    .await?;
            } else if step.sql == ACTION_GRANTS_SCHEMA {
                verify_identity_objects(
                    &mut db,
                    RENEWAL_SCHEMA,
                    MANAGED_BRANCH_SCHEMA,
                    Some(GROK_FORKS_SCHEMA),
                )
                .await?;
            } else if step.sql == GROK_FORKS_SCHEMA {
                verify_identity_objects(
                    &mut db,
                    RENEWAL_SCHEMA,
                    MANAGED_BRANCH_SCHEMA,
                    Some(READ_GRANTS_SCHEMA),
                )
                .await?;
            } else if step.sql == READ_GRANTS_SCHEMA {
                verify_identity_objects(
                    &mut db,
                    RENEWAL_SCHEMA,
                    MANAGED_BRANCH_SCHEMA,
                    Some(CODEX_SERVICES_SCHEMA),
                )
                .await?;
            } else if step.sql == CODEX_SERVICES_SCHEMA {
                verify_identity_objects(
                    &mut db,
                    RENEWAL_SCHEMA,
                    MANAGED_BRANCH_SCHEMA,
                    Some(RPI_TRANSFERS_SCHEMA),
                )
                .await?;
            } else if step.sql == RPI_TRANSFERS_SCHEMA {
                verify_identity_objects(
                    &mut db,
                    RENEWAL_SCHEMA,
                    MANAGED_BRANCH_SCHEMA,
                    Some(PI_BRANCHES_SCHEMA),
                )
                .await?;
            } else if step.sql == PI_BRANCHES_SCHEMA {
                verify_identity_objects(
                    &mut db,
                    RENEWAL_SCHEMA,
                    MANAGED_BRANCH_SCHEMA,
                    Some(CLAUDE_HISTORY_SCHEMA),
                )
                .await?;
            } else if step.sql == CLAUDE_HISTORY_SCHEMA {
                verify_identity_objects(
                    &mut db,
                    RENEWAL_SCHEMA,
                    MANAGED_BRANCH_SCHEMA,
                    Some(CLAUDE_FORKS_SCHEMA),
                )
                .await?;
            } else if step.sql == CLAUDE_FORKS_SCHEMA {
                verify_identity_objects(
                    &mut db,
                    RENEWAL_SCHEMA,
                    MANAGED_BRANCH_SCHEMA,
                    Some(GROK_TOOLS_SCHEMA),
                )
                .await?;
            } else if step.sql == GROK_TOOLS_SCHEMA {
                verify_identity_objects(
                    &mut db,
                    RENEWAL_SCHEMA,
                    MANAGED_BRANCH_SCHEMA,
                    Some(RPI_INPUTS_SCHEMA),
                )
                .await?;
            } else if step.sql == RPI_INPUTS_SCHEMA {
                verify_identity_objects(
                    &mut db,
                    RENEWAL_SCHEMA,
                    MANAGED_BRANCH_SCHEMA,
                    Some(PI_INPUTS_SCHEMA),
                )
                .await?;
            } else if step.sql == PI_INPUTS_SCHEMA {
                verify_identity_objects(
                    &mut db,
                    RENEWAL_SCHEMA,
                    MANAGED_BRANCH_SCHEMA,
                    Some(CLAUDE_INPUTS_SCHEMA),
                )
                .await?;
            } else if step.sql == CLAUDE_INPUTS_SCHEMA {
                verify_identity_objects(
                    &mut db,
                    RENEWAL_SCHEMA,
                    MANAGED_BRANCH_SCHEMA,
                    Some(PI_TOOLS_SCHEMA),
                )
                .await?;
            }
            migrations::apply(&mut db, &steps, index)
                .await
                .map_err(|error| error.at_version(i64::from(step.version)))?;
        }
        let mode: String = sqlx::query_scalar("PRAGMA journal_mode = WAL")
            .fetch_one(&mut db)
            .await?;
        if mode != "wal" {
            return Err(DatabaseError::Wal);
        }
        Ok(())
    }
    .await;
    if let Err(error) = result {
        return finish(Err(error), close(db).await);
    }
    Ok(db)
}

// A close failure must never mask the primary error or expose the driver text.
fn finish<T>(primary: DatabaseResult<T>, closed: DatabaseResult<()>) -> DatabaseResult<T> {
    match (primary, closed) {
        (Err(error), Err(secondary)) => Err(DatabaseError::Cleanup {
            source: Box::new(error),
            _secondary: Box::new(secondary),
        }),
        (result, Ok(())) => result,
        (Ok(_), Err(error)) => Err(error),
    }
}

// A read-only backup may outlive the last writer. SQLite cannot then rely
// on close-time exclusive locking to drain the WAL before the next startup.
pub(crate) async fn shutdown(mut db: SqliteConnection) -> DatabaseResult<()> {
    let result = async {
        let deadline = std::time::Instant::now() + Duration::from_secs(905);
        loop {
            let (busy, pages, checkpointed): (i64, i64, i64) =
                sqlx::query_as("PRAGMA wal_checkpoint(TRUNCATE)")
                    .fetch_one(&mut db)
                    .await?;
            if (busy, pages, checkpointed) == (0, 0, 0) {
                return Ok(());
            }
            if busy == 0 || std::time::Instant::now() >= deadline {
                return Err(DatabaseError::Checkpoint);
            }
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
    }
    .await;
    finish(result, close(db).await)
}

pub(crate) async fn close(db: SqliteConnection) -> DatabaseResult<()> {
    db.close().await.map_err(DatabaseError::from)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn startup_preserves_primary_error_when_cleanup_fails() {
        let cases = [
            (
                DatabaseError::Integrity,
                r#"{"error":"database: integrity check failed","kind":"InvalidInput","cleanup_failed":true}"#,
            ),
            (
                DatabaseError::Copy(io::ErrorKind::StorageFull.into()),
                r#"{"error":"database: cannot establish recovery point","kind":"StorageFull","version":3,"cleanup_failed":true}"#,
            ),
        ];
        for (primary, expected) in cases {
            let copy = matches!(primary, DatabaseError::Copy(_));
            let secondary = DatabaseError::Copy(io::Error::other("private-marker"));
            let result: DatabaseResult<()> = finish(Err(primary), Err(secondary));
            let error = result.unwrap_err();
            let error = if copy { error.at_version(3) } else { error };
            let mut output = Vec::new();
            crate::bootstrap::StartupError::from(error)
                .report(&mut output)
                .unwrap();
            assert_eq!(String::from_utf8(output).unwrap(), format!("{expected}\n"));
        }
    }

    #[tokio::test(flavor = "current_thread")]
    async fn aborted_bootstrap_leaves_neither_marker_nor_table() -> sqlx::Result<()> {
        let mut db = options(Path::new(":memory:")).connect().await?;
        db.lock_handle().await?.set_commit_hook(|| false);
        assert!(initialize(&mut db).await.is_err());
        let id: i64 = sqlx::query_scalar("PRAGMA application_id")
            .fetch_one(&mut db)
            .await?;
        let tables: i64 = sqlx::query_scalar("SELECT count(*) FROM sqlite_schema")
            .fetch_one(&mut db)
            .await?;
        assert_eq!((id, tables), (0, 0));
        db.close().await
    }

    #[tokio::test(flavor = "current_thread")]
    async fn every_connection_rejects_orphans() -> sqlx::Result<()> {
        for _ in 0..2 {
            let mut db = options(Path::new(":memory:")).connect().await?;
            db.execute("CREATE TABLE parent (id INTEGER PRIMARY KEY)")
                .await?;
            db.execute("CREATE TABLE child (id INTEGER REFERENCES parent(id))")
                .await?;
            let error = db
                .execute("INSERT INTO child VALUES (1)")
                .await
                .unwrap_err();
            assert!(
                error
                    .as_database_error()
                    .is_some_and(|e| e.is_foreign_key_violation())
            );
            db.execute("INSERT INTO parent VALUES (1)").await?;
            db.execute("INSERT INTO child VALUES (1)").await?;
            db.close().await?;
        }
        Ok(())
    }
}
