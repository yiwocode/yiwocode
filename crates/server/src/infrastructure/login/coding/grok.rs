//! The new session is private. Its first real prompt creates the native branch.
use super::{Error, PasswordSession, ProjectResult, Selection, SqliteConnection};
use sha2::{Digest, Sha256};
use sqlx::Row;

#[derive(PartialEq, Eq)]
pub(super) struct Source {
    pub native: String,
    pub digest: String,
    pub command: String,
    pub revision: i64,
}

pub(super) async fn resolve(
    db: &mut SqliteConnection,
    actor: &PasswordSession,
    selection: &Selection,
) -> ProjectResult<Option<Source>> {
    let input = &selection.input;
    let prior = sqlx::query(
        "SELECT c.session_id,c.binding_id,f.source_revision FROM sessions s
        LEFT JOIN grok_forks f ON f.session_id=s.session_id
        LEFT JOIN commands c ON c.command_id=f.command_id WHERE s.owner_id=? AND s.create_key=?",
    )
    .bind(&actor.user)
    .bind(Sha256::digest(input.key.as_bytes()).as_slice())
    .fetch_optional(&mut *db)
    .await?;
    if let Some(row) = prior {
        let previous: Option<&str> = row.try_get("session_id")?;
        match (&selection.origin, previous) {
            (None, None) => (),
            (Some(origin), Some(session))
                if !origin.clear
                    && session == origin.session.encode()
                    && origin.binding == row.try_get::<&str, _>("binding_id")?
                    && origin.revision == row.try_get::<i64, _>("source_revision")? => {}
            _ => return Err(Error::Key),
        }
        // Only an idempotent lookup can use this result. A racing insert
        // causes begin/bind to differ from the original plan.
        return Ok(None);
    }
    let Some(origin) = &selection.origin else {
        return Ok(None);
    };
    let row = sqlx::query(
        "SELECT native_id,digest,command_id FROM grok_fork_sources
        WHERE session_id=? AND binding_id=? AND revision=? AND owner_id=? AND workspace_id=?
        AND profile_revision=? AND model=? AND effort=?",
    )
    .bind(origin.session.encode())
    .bind(&origin.binding)
    .bind(origin.revision)
    .bind(&actor.user)
    .bind(input.workspace.encode())
    .bind(input.profile_revision)
    .bind(&input.model)
    .bind(&selection.effort)
    .fetch_optional(db)
    .await?
    .ok_or(Error::Conflict)?;
    Ok(Some(Source {
        native: row.try_get("native_id")?,
        digest: row.try_get("digest")?,
        revision: origin.revision,
        command: row.try_get("command_id")?,
    }))
}

/// A pending first send is distinct from an ordinary new session, even
/// after its source stops qualifying. Storage failures remain errors.
#[derive(Clone, PartialEq, Eq)]
pub(in crate::infrastructure::login) enum Parent {
    None,
    Stale,
    Pinned { parent: String, digest: String },
}

pub(in crate::infrastructure::login) async fn pending(
    db: &mut SqliteConnection,
    binding: &str,
) -> ProjectResult<Parent> {
    let row = sqlx::query_as::<_, (Option<String>, Option<String>)>(
        "SELECT v.native_id,v.digest FROM bindings b
     JOIN grok_forks f ON f.session_id=b.session_id
     JOIN sessions s ON s.session_id=b.session_id
     LEFT JOIN grok_fork_sources v ON v.command_id=f.command_id
       AND v.revision=f.source_revision AND v.workspace_id=s.workspace_id AND v.owner_id=s.owner_id
     WHERE b.binding_id=? AND b.since_revision=1 AND NOT EXISTS(
       SELECT 1 FROM native_leases n WHERE n.namespace=b.namespace AND n.native_id=b.native_id)",
    )
    .bind(binding)
    .fetch_optional(db)
    .await?;
    Ok(match row {
        None => Parent::None,
        Some((Some(parent), Some(digest))) => Parent::Pinned { parent, digest },
        _ => Parent::Stale,
    })
}

#[tokio::test]
async fn grok_branch_pins_source_and_never_follows_a_later_transfer() {
    use sqlx::{Connection, Executor};
    let mut db = SqliteConnection::connect("sqlite::memory:").await.unwrap();
    db.execute(
        "CREATE TABLE native_leases(namespace TEXT, native_id TEXT);
        CREATE TABLE bindings(session_id TEXT, binding_id TEXT, since_revision INTEGER,namespace TEXT,native_id TEXT);
        CREATE TABLE sessions(session_id TEXT, owner_id TEXT, workspace_id TEXT);
        CREATE TABLE grok_forks(session_id TEXT, command_id TEXT, source_revision INTEGER);
        CREATE TABLE grok_fork_sources(command_id TEXT, revision INTEGER, owner_id TEXT,
            workspace_id TEXT, native_id TEXT, digest TEXT);
        INSERT INTO sessions VALUES('new','owner','here');
        INSERT INTO bindings VALUES('new','initial',1,'grok-native','child'),('new','transfer',8,'other','later');
        INSERT INTO grok_forks VALUES('new','original',4);
        INSERT INTO grok_fork_sources VALUES('original',4,'owner','here','parent','verified');",
    )
    .await
    .unwrap();
    assert!(
        matches!(pending(&mut db,"initial").await, Ok(Parent::Pinned { parent,digest }) if parent=="parent" && digest=="verified")
    );
    assert!(matches!(
        pending(&mut db, "transfer").await,
        Ok(Parent::None)
    ));
    for change in [
        "revision=5",
        "owner_id='other'",
        "workspace_id='other'",
        "command_id='other'",
    ] {
        db.execute("SAVEPOINT change").await.unwrap();
        db.execute(sqlx::AssertSqlSafe(format!(
            "UPDATE grok_fork_sources SET {change}"
        )))
        .await
        .unwrap();
        assert!(matches!(
            pending(&mut db, "initial").await,
            Ok(Parent::Stale)
        ));
        db.execute("ROLLBACK TO change").await.unwrap();
    }
    db.execute("DELETE FROM grok_fork_sources").await.unwrap();
    assert!(matches!(
        pending(&mut db, "initial").await,
        Ok(Parent::Stale)
    ));

    db.execute("INSERT INTO native_leases VALUES('grok-native','child')")
        .await
        .unwrap();
    assert!(matches!(
        pending(&mut db, "initial").await,
        Ok(Parent::None)
    ));
    db.execute("DROP TABLE grok_fork_sources").await.unwrap();
    assert!(pending(&mut db, "initial").await.is_err());
}
