//! Exercise the same locked, file-backed startup path as the service.

use super::migrations::Migration;
use super::{DatabaseError, DatabaseResult, data};
use super::{NAME, close, open_with, options, prepare, recovery};
use sqlx::{ConnectOptions, Connection, Executor, SqliteConnection};
use std::error::Error;
use std::fs;
use std::path::PathBuf;

const FIRST: Migration = Migration {
    version: 1,
    sql: "CREATE TABLE fixture (id INTEGER PRIMARY KEY);
          INSERT INTO fixture VALUES (42);",
};
const SECOND: Migration = Migration {
    version: 2,
    sql: "ALTER TABLE fixture ADD COLUMN label TEXT NOT NULL DEFAULT 'kept';",
};

struct Fixture(PathBuf);

impl Fixture {
    fn new(name: &str) -> Self {
        let root = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("../../build/tmp")
            .join(format!("migrations-{name}-{}", std::process::id()));
        fs::create_dir(&root).unwrap();
        Self(root)
    }

    fn file(&self) -> PathBuf {
        self.0.join("data").join(NAME)
    }

    async fn run(&self, plan: &[Migration]) -> DatabaseResult<()> {
        self.run_with(plan, recovery::LOCAL).await
    }

    async fn run_with(&self, plan: &[Migration], storage: recovery::Storage) -> DatabaseResult<()> {
        let root = self.0.join("data");
        let _lock = data::lock(&root).unwrap();
        let db = open_with(prepare(&root)?, plan, storage).await?;
        close(db).await
    }

    async fn inspect(&self) -> sqlx::Result<SqliteConnection> {
        options(&self.file())
            .read_only(true)
            .immutable(true)
            .connect()
            .await
    }

    async fn reject_unchanged(&self, plan: &[Migration]) {
        let bytes = fs::read(self.file()).unwrap();
        assert!(self.run(plan).await.is_err());
        assert!(fs::read(self.file()).unwrap() == bytes);
        assert_eq!(fs::read_dir(self.0.join("data")).unwrap().count(), 2);
    }
}

impl Drop for Fixture {
    fn drop(&mut self) {
        fs::remove_dir_all(&self.0).unwrap();
    }
}

#[tokio::test(flavor = "current_thread")]
async fn orders_and_applies_once_across_restarts() -> sqlx::Result<()> {
    let fixture = Fixture::new("ordered");
    fixture.run(&[]).await.unwrap();
    let mut initial = fixture.inspect().await?;
    let original: String = sqlx::query_scalar("SELECT server_id FROM server_meta")
        .fetch_one(&mut initial)
        .await?;
    initial.close().await?;
    for plan in [[SECOND, FIRST], [FIRST, SECOND]] {
        fixture.run(&plan).await.unwrap();
        let mut db = fixture.inspect().await?;
        let rows: Vec<(i64, String)> = sqlx::query_as("SELECT id, label FROM fixture")
            .fetch_all(&mut db)
            .await?;
        assert_eq!(rows, [(42, "kept".into())]);
        let meta: (String, i64) =
            sqlx::query_as("SELECT server_id, schema_version FROM server_meta")
                .fetch_one(&mut db)
                .await?;
        assert_eq!(meta, (original.clone(), 2));
        let header: i64 = sqlx::query_scalar("PRAGMA user_version")
            .fetch_one(&mut db)
            .await?;
        assert_eq!(header, 2);
        let history: Vec<(i32, Vec<u8>)> =
            sqlx::query_as("SELECT version, checksum FROM schema_migrations ORDER BY version")
                .fetch_all(&mut db)
                .await?;
        assert_eq!(
            history,
            [
                (1, FIRST.checksum().to_vec()),
                (2, SECOND.checksum().to_vec())
            ]
        );
        db.close().await?;
    }
    Ok(())
}

#[tokio::test(flavor = "current_thread")]
async fn rejects_inconsistent_copies_before_writing() -> sqlx::Result<()> {
    let source = Fixture::new("source");
    source.run(&[FIRST]).await.unwrap();
    let copy = Fixture::new("copy");
    copy.run(&[]).await.unwrap();
    for tamper in [
        "UPDATE schema_migrations SET checksum = zeroblob(32)",
        "UPDATE server_meta SET schema_version = 3; PRAGMA user_version = 3",
        "PRAGMA user_version = 2",
        "DELETE FROM schema_migrations",
        "DROP TABLE schema_migrations",
        "INSERT INTO schema_migrations VALUES (3, zeroblob(32))",
        "CREATE TRIGGER corrupt AFTER UPDATE ON server_meta BEGIN DELETE FROM fixture; END",
    ] {
        fs::copy(source.file(), copy.file()).unwrap();
        let mut db = options(&copy.file()).connect().await?;
        db.execute(tamper).await?;
        db.close().await?;
        copy.reject_unchanged(&[FIRST, SECOND]).await;
    }
    source
        .reject_unchanged(&[
            Migration {
                sql: "SELECT 1",
                ..FIRST
            },
            SECOND,
        ])
        .await;
    source.reject_unchanged(&[]).await;
    source.run(&[FIRST, SECOND]).await.unwrap();
    fs::copy(source.file(), copy.file()).unwrap();
    copy.reject_unchanged(&[FIRST]).await;
    let mut db = options(&copy.file()).connect().await?;
    db.execute("UPDATE schema_migrations SET checksum = zeroblob(32) WHERE version = 2")
        .await?;
    db.close().await?;
    copy.reject_unchanged(&[FIRST, SECOND]).await;
    Ok(())
}

#[tokio::test(flavor = "current_thread")]
async fn invalid_plan_and_failed_step_do_not_advance_history() -> sqlx::Result<()> {
    let fixture = Fixture::new("rollback");
    fixture.run(&[]).await.unwrap();
    fixture.reject_unchanged(&[FIRST, FIRST]).await;
    fixture
        .reject_unchanged(&[Migration {
            version: 0,
            ..FIRST
        }])
        .await;
    let broken = Migration {
        version: 2,
        sql: "INSERT INTO fixture VALUES (43); INSERT INTO fixture VALUES (42);",
    };
    let error = fixture.run(&[FIRST, broken]).await.unwrap_err();
    assert_eq!(error.version(), Some(2));
    let copy = Fixture::new("restore");
    copy.run(&[]).await.unwrap();
    fs::copy(fixture.file(), copy.file()).unwrap();
    let mut db = copy.inspect().await?;
    let state: (i64, i64, i64) = sqlx::query_as(
        "SELECT schema_version, (SELECT count(*) FROM schema_migrations),
         (SELECT count(*) FROM fixture) FROM server_meta",
    )
    .fetch_one(&mut db)
    .await?;
    assert_eq!(state, (1, 1, 1));
    db.close().await?;
    // Fail verification after all the second step's writes, before commit.
    let corrupt = Migration {
        version: 2,
        sql: "DELETE FROM fixture; UPDATE schema_migrations SET checksum = zeroblob(32);",
    };
    let before = fs::read(copy.file()).unwrap();
    assert!(copy.run(&[FIRST, corrupt]).await.is_err());
    assert!(fs::read(copy.file()).unwrap() == before);
    assert_eq!(fs::read_dir(copy.0.join("data")).unwrap().count(), 3);
    assert!(copy.file().with_file_name("yiwocode.v1.recovery").is_file());
    copy.run(&[FIRST, SECOND]).await.unwrap();
    Ok(())
}

#[tokio::test(flavor = "current_thread")]
async fn upgrade_preserves_a_private_versioned_copy() -> sqlx::Result<()> {
    let fixture = Fixture::new("recovery");
    fixture.run(&[FIRST]).await.unwrap();
    let point = fixture.file().with_file_name("yiwocode.v1.recovery");
    let before = fs::read(fixture.file()).unwrap();
    fixture.run(&[FIRST]).await.unwrap();
    assert!(!point.exists());
    let falling_space = recovery::Storage {
        available: |root| {
            Ok(if root.join("yiwocode.v1.recovery").exists() {
                0
            } else {
                u64::MAX
            })
        },
        ..recovery::LOCAL
    };
    let error = fixture
        .run_with(&[FIRST, SECOND], falling_space)
        .await
        .unwrap_err();
    assert!(
        matches!(error, DatabaseError::Migration { source, .. } if matches!(*source, DatabaseError::InsufficientSpace))
    );
    assert!(fs::read(fixture.file()).unwrap() == before);
    assert!(fs::read(&point).unwrap() == before);
    fixture.run(&[FIRST, SECOND]).await.unwrap();
    assert!(point.is_file());
    assert!(fs::read(&point).unwrap() == before);
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        assert_eq!(
            fs::metadata(&point).unwrap().permissions().mode() & 0o077,
            0
        );
    }
    let mut db = options(&point)
        .read_only(true)
        .immutable(true)
        .connect()
        .await?;
    let old: (i64, i64) = sqlx::query_as("SELECT schema_version, id FROM server_meta, fixture")
        .fetch_one(&mut db)
        .await?;
    assert_eq!(old, (1, 42));
    db.close().await?;
    Ok(())
}

#[tokio::test(flavor = "current_thread")]
async fn unsafe_upgrade_never_reaches_the_writer() {
    use std::io::{ErrorKind, Write};

    let fixture = Fixture::new("no-space");
    fixture.run(&[FIRST]).await.unwrap();
    let before = fs::read(fixture.file()).unwrap();
    for (storage, reason) in [
        (
            recovery::Storage {
                available: |_| Ok(0),
                ..recovery::LOCAL
            },
            "insufficient space",
        ),
        (
            recovery::Storage {
                available: |_| Err(ErrorKind::PermissionDenied.into()),
                ..recovery::LOCAL
            },
            "cannot check",
        ),
        (
            recovery::Storage {
                copy: |_, output| {
                    output.write_all(b"partial")?;
                    Err(ErrorKind::StorageFull.into())
                },
                ..recovery::LOCAL
            },
            "cannot establish",
        ),
        (
            recovery::Storage {
                copy: |_, _| Ok(0),
                ..recovery::LOCAL
            },
            "cannot establish",
        ),
    ] {
        let error = fixture
            .run_with(&[FIRST, SECOND], storage)
            .await
            .unwrap_err();
        assert!(error.to_string().contains(reason));
        assert_eq!(error.version(), Some(2));
        assert!(fs::read(fixture.file()).unwrap() == before);
        assert_eq!(fs::read_dir(fixture.0.join("data")).unwrap().count(), 2);
    }
    let point = fixture.file().with_file_name("yiwocode.v1.recovery");
    for reserved in [point.with_extension("partial"), point] {
        fs::copy(fixture.file(), &reserved).unwrap();
        fs::write(&reserved, b"preserve").unwrap();
        assert!(fixture.run(&[FIRST, SECOND]).await.is_err());
        assert_eq!(fs::read(&reserved).unwrap(), b"preserve");
        assert!(fs::read(fixture.file()).unwrap() == before);
        fs::remove_file(reserved).unwrap();
    }
    fixture.run(&[FIRST, SECOND]).await.unwrap();
}

#[tokio::test(flavor = "current_thread")]
async fn hard_link_to_main_file_is_not_a_recovery_point() {
    let fixture = Fixture::new("alias");
    fixture.run(&[FIRST]).await.unwrap();
    let before = fs::read(fixture.file()).unwrap();
    let point = fixture.file().with_file_name("yiwocode.v1.recovery");
    fs::hard_link(fixture.file(), &point).unwrap();
    assert!(fixture.run(&[FIRST, SECOND]).await.is_err());
    assert!(fs::read(fixture.file()).unwrap() == before);
    assert!(fs::read(&point).unwrap() == before);
}

#[tokio::test(flavor = "current_thread")]
async fn interrupt_before_version_write_and_retry_from_verified_state() -> sqlx::Result<()> {
    let fixture = Fixture::new("interrupted");
    fixture.run(&[FIRST]).await.unwrap();
    let before = fs::read(fixture.file()).unwrap();
    let point = fixture.file().with_file_name("yiwocode.v1.recovery");
    // Inject a SQLite rollback precisely when the runner attempts to record
    // the new version. The trigger only fires if the data change was visible.
    let interrupted = Migration {
        version: 2,
        sql: "UPDATE fixture SET id = 43;
              CREATE TEMP TRIGGER interrupt BEFORE INSERT ON schema_migrations
              WHEN NEW.version = 2 AND EXISTS (SELECT 1 FROM fixture WHERE id = 43)
              BEGIN SELECT RAISE(ROLLBACK, 'fixture interruption'); END;",
    };
    let error = fixture.run(&[FIRST, interrupted]).await.unwrap_err();
    assert_eq!(error.version(), Some(2));
    assert!(
        error
            .source()
            .unwrap()
            .source()
            .unwrap()
            .downcast_ref::<sqlx::Error>()
            .unwrap()
            .to_string()
            .contains("fixture interruption")
    );
    assert!(fs::read(fixture.file()).unwrap() == before);
    assert!(fs::read(&point).unwrap() == before);

    let clean = Fixture::new("clean");
    clean.run(&[]).await.unwrap();
    fs::copy(&point, clean.file()).unwrap();
    for db in [&fixture, &clean] {
        let root = db.0.join("data");
        let _lock = data::lock(&root).unwrap();
        let path = prepare(&root).unwrap();
        let mut check = open_with(path, &[FIRST], recovery::LOCAL).await.unwrap();
        let state: (i64, i64, i64, i64) = sqlx::query_as(
            "SELECT schema_version, (SELECT user_version FROM pragma_user_version),
             (SELECT max(version) FROM schema_migrations), id FROM server_meta, fixture",
        )
        .fetch_one(&mut check)
        .await?;
        assert_eq!(state, (1, 1, 1, 42));
        check.close().await?;
    }
    let upgrade = Migration {
        version: 2,
        sql: "UPDATE fixture SET id = 43;",
    };
    clean.run(&[FIRST, upgrade]).await.unwrap();
    // An identical recovery point is reusable, even if a new copy cannot be made.
    fixture
        .run_with(
            &[FIRST, upgrade],
            recovery::Storage {
                copy: |_, _| Err(std::io::ErrorKind::StorageFull.into()),
                ..recovery::LOCAL
            },
        )
        .await
        .unwrap();
    assert!(fs::read(fixture.file()).unwrap() == fs::read(clean.file()).unwrap());
    assert!(fs::read(point).unwrap() == before);
    let mut check = fixture.inspect().await?;
    let result: (i64, i64) = sqlx::query_as("SELECT schema_version, id FROM server_meta, fixture")
        .fetch_one(&mut check)
        .await?;
    assert_eq!(result, (2, 43));
    check.close().await?;
    Ok(())
}

const REFERENCES: Migration = Migration {
    version: 2,
    sql: "CREATE TABLE secret_child (
              parent INTEGER REFERENCES fixture(id), value INTEGER CHECK (value > 0)
          );
          INSERT INTO secret_child VALUES (42, 1);",
};

#[tokio::test(flavor = "current_thread")]
async fn integrity_guard_accepts_only_healthy_upgraded_copies() -> sqlx::Result<()> {
    let source = Fixture::new("integrity-source");
    source.run(&[FIRST]).await.unwrap();
    let plan = [FIRST, REFERENCES];
    source.run(&plan).await.unwrap();
    let next = Migration {
        version: 3,
        sql: "DELETE FROM secret_child;",
    };

    for (name, damage, reason) in [
        ("healthy", None, None),
        (
            "orphan",
            Some("PRAGMA foreign_keys = OFF; DELETE FROM fixture;"),
            Some("database: foreign key check failed"),
        ),
        (
            "corrupt",
            Some("PRAGMA ignore_check_constraints = ON; UPDATE secret_child SET value = 0;"),
            Some("database: integrity check failed"),
        ),
    ] {
        let copy = Fixture::new(name);
        let root = copy.0.join("data");
        {
            let _lock = data::lock(&root).unwrap();
            fs::copy(source.file(), copy.file()).unwrap();
            if let Some(sql) = damage {
                let mut db = options(&copy.file()).connect().await?;
                db.execute(sql).await?;
                db.close().await?;
            }
        }
        let before = fs::read(copy.file()).unwrap();
        if let Some(reason) = reason {
            // A pending step must never get a chance to erase the violation.
            for steps in [plan.as_slice(), &[FIRST, REFERENCES, next]] {
                let error = copy.run(steps).await.expect_err(name);
                assert_eq!(error.to_string(), reason);
                let _lock = data::lock(&root).unwrap();
                assert!(fs::read(copy.file()).unwrap() == before);
                if steps.len() > plan.len() {
                    // Preflight preserves the input before the service connection opens.
                    assert!(fs::read(root.join("yiwocode.v2.recovery")).unwrap() == before);
                    assert_eq!(fs::read_dir(&root).unwrap().count(), 3);
                } else {
                    assert_eq!(fs::read_dir(&root).unwrap().count(), 2);
                }
            }
        } else {
            let lock = data::lock(&root).unwrap();
            let mut db = open_with(prepare(&root).unwrap(), &plan, recovery::LOCAL)
                .await
                .unwrap();
            assert!(data::lock(&root).is_err());
            let mut tx = db.begin().await?;
            tx.execute("INSERT INTO secret_child VALUES (42, 2)")
                .await?;
            tx.rollback().await?;
            db.close().await?;
            drop(lock);
            let _lock = data::lock(&root).unwrap();
        }
    }
    Ok(())
}

#[tokio::test(flavor = "current_thread")]
async fn integrity_guard_rolls_back_invalid_upgrade() {
    let fixture = Fixture::new("integrity-step");
    fixture.run(&[FIRST, REFERENCES]).await.unwrap();
    let before = fs::read(fixture.file()).unwrap();
    for (sql, reason) in [
        (
            "PRAGMA ignore_check_constraints = ON; UPDATE secret_child SET value = 0;",
            "database: integrity check failed",
        ),
        (
            "PRAGMA defer_foreign_keys = ON; DELETE FROM fixture;",
            "database: foreign key check failed",
        ),
        (
            "CREATE TABLE secret_broken (id INTEGER REFERENCES fixture(missing));",
            "database: SQLite operation failed",
        ),
        (
            "PRAGMA application_id = 0;",
            "database: invalid identity or unsupported format",
        ),
    ] {
        let step = Migration { version: 3, sql };
        let error = fixture.run(&[FIRST, REFERENCES, step]).await.unwrap_err();
        assert_eq!(error.version(), Some(3));
        assert_eq!(error.to_string(), reason);
        let _lock = data::lock(&fixture.0.join("data")).unwrap();
        assert!(fs::read(fixture.file()).unwrap() == before);
        assert!(fs::read(fixture.file().with_file_name("yiwocode.v2.recovery")).unwrap() == before);
    }
}

#[tokio::test(flavor = "current_thread")]
async fn admin_upgrade_audit_failure_rollback_and_retry() -> sqlx::Result<()> {
    use crate::application::{AdminError, AdminStore, Verifier};
    use crate::domain::IdentityError;
    use crate::infrastructure::admin::LocalStore;
    use zeroize::Zeroizing;

    let fixture = Fixture::new("admin");
    fixture.run(&[]).await.unwrap();
    let original = fs::read(fixture.file()).unwrap();
    let root = fixture.0.join("data");
    let _lock = data::lock(&root).unwrap();
    let mut db = super::open(prepare(&root).unwrap()).await.unwrap();
    assert!(fs::read(root.join("yiwocode.v0.recovery")).unwrap() == original);
    let verifier = || Verifier(Zeroizing::new("$argon2id$synthetic-test-only".to_owned()));
    let mut store = LocalStore {
        db: &mut db,
        root: &root,
    };
    store.check().await.unwrap();
    // A temporary fault injector leaves the persistent schema unchanged.
    store
        .db
        .execute(
            "CREATE TEMP TRIGGER fail_audit BEFORE INSERT ON bootstrap_audit
        WHEN EXISTS (SELECT 1 FROM users) BEGIN SELECT RAISE(ABORT, 'private-marker'); END;",
        )
        .await?;
    let error = store.create_once(verifier()).await.unwrap_err();
    assert!(matches!(error, AdminError::Storage(_)));
    assert!(!format!("{error:?}").contains("private-marker"));
    let rows: i64 = sqlx::query_scalar(
        "SELECT (SELECT count(*) FROM users)+(SELECT count(*) FROM bootstrap_audit)",
    )
    .fetch_one(&mut *store.db)
    .await?;
    assert_eq!(rows, 0);
    store.db.execute("DROP TRIGGER fail_audit").await?;
    store.create_once(verifier()).await.unwrap();
    // Bypass the advisory precheck. The transaction must enforce the rule itself.
    assert!(matches!(
        store.create_once(verifier()).await,
        Err(AdminError::Identity(IdentityError::Initialized))
    ));
    close(db).await.unwrap();
    let mut db = super::open(prepare(&root).unwrap()).await.unwrap();
    let rows: (i64, i64, i64) = sqlx::query_as(
        "SELECT (SELECT count(*) FROM users),
        (SELECT count(*) FROM bootstrap_audit WHERE result='created'),
        (SELECT count(*) FROM bootstrap_audit WHERE result='denied')",
    )
    .fetch_one(&mut db)
    .await?;
    assert_eq!(rows, (1, 1, 1));
    close(db).await.unwrap();
    Ok(())
}

#[tokio::test(flavor = "current_thread")]
async fn projects_upgrade_preserves_v9_and_prevents_downgrade() -> sqlx::Result<()> {
    let fixture = Fixture::new("projects");
    let v9 = &super::PLAN[..9];
    fixture.run(v9).await.unwrap();
    let before = fs::read(fixture.file()).unwrap();
    let data = fixture.0.join("data");
    {
        let _lock = data::lock(&data).unwrap();
        let mut db = super::open(prepare(&data).unwrap()).await.unwrap();
        let count: i64 = sqlx::query_scalar("SELECT count(*) FROM projects")
            .fetch_one(&mut db)
            .await?;
        assert_eq!(count, 0);
        close(db).await.unwrap();
    }
    assert!(before == fs::read(data.join("yiwocode.v9.recovery")).unwrap());
    let after = fs::read(fixture.file()).unwrap();
    assert!(fixture.run(v9).await.is_err());
    assert!(after == fs::read(fixture.file()).unwrap());
    Ok(())
}

#[tokio::test]
async fn probe_upgrade_replaces_only_the_binding_initializer() -> sqlx::Result<()> {
    let fixture = Fixture::new("probe");
    let previous = &super::PLAN[..18];
    fixture.run(previous).await.unwrap();
    let before = fs::read(fixture.file()).unwrap();
    let data = fixture.0.join("data");
    {
        let _lock = data::lock(&data).unwrap();
        let mut db = super::open(prepare(&data).unwrap()).await.unwrap();
        let ddl: String = sqlx::query_scalar(
            "SELECT sql FROM sqlite_schema WHERE name='session_initial_binding'",
        )
        .fetch_one(&mut db)
        .await?;
        assert!(
            ddl.contains("rpi-isolated")
                && ddl.contains("rpi-offline")
                && ddl.contains("mock-local")
        );
        close(db).await.unwrap();
    }
    assert!(before == fs::read(data.join("yiwocode.v18.recovery")).unwrap());
    let after = fs::read(fixture.file()).unwrap();
    assert!(fixture.run(previous).await.is_err());
    assert!(after == fs::read(fixture.file()).unwrap());
    Ok(())
}

#[tokio::test]
async fn versioned_profiles_preserve_existing_bindings_and_recovery_point() -> sqlx::Result<()> {
    assert_preserved_bindings("profiles", 19).await
}

#[tokio::test]
async fn history_import_preserves_existing_bindings_and_recovery_point() -> sqlx::Result<()> {
    assert_preserved_bindings("history-import", 21).await
}

#[tokio::test]
async fn archive_preserves_bindings_and_recovery_point() -> sqlx::Result<()> {
    assert_preserved_bindings("archive", 22).await
}

#[tokio::test]
async fn git_previews_preserve_bindings_and_recovery_point() -> sqlx::Result<()> {
    assert_preserved_bindings("git-previews", 30).await
}

#[tokio::test]
async fn worktrees_preserve_bindings_and_recovery_point() -> sqlx::Result<()> {
    assert_preserved_bindings("worktrees", 29).await
}

#[tokio::test]
async fn delivery_preserves_bindings_and_recovery_point() -> sqlx::Result<()> {
    assert_preserved_bindings("delivery", 28).await
}

#[tokio::test]
async fn handoff_preserves_bindings_and_recovery_point() -> sqlx::Result<()> {
    assert_preserved_bindings("handoff", 27).await
}

#[tokio::test]
async fn share_preserves_bindings_and_recovery_point() -> sqlx::Result<()> {
    assert_preserved_bindings("share", 23).await
}

async fn assert_preserved_bindings(label: &str, version: usize) -> sqlx::Result<()> {
    let fixture = Fixture::new(label);
    let previous = &super::PLAN[..version];
    fixture.run(previous).await.unwrap();
    let data = fixture.0.join("data");
    {
        let _lock = data::lock(&data).unwrap();
        let mut db = options(&fixture.file()).connect().await?;
        db.execute("INSERT INTO users VALUES ('owner','owner','Admin','$argon2id$fixture',1);
          INSERT INTO projects(project_id,owner_id,name,parent_identity,root,root_identity,create_key)
            VALUES(printf('%032d',1),'owner','test','parent','demo','root','request');
          INSERT INTO workspaces VALUES(printf('%032d',2),printf('%032d',1),1);
          INSERT INTO sessions(session_id,owner_id,workspace_id,title,profile_id,profile_revision,model,created_at,create_key)
            VALUES(printf('%032d',3),'owner',printf('%032d',2),'test','mock',1,'deterministic',0,zeroblob(32))").await?;
        close(db).await.unwrap();
    }
    let before = fs::read(fixture.file()).unwrap();
    {
        let _lock = data::lock(&data).unwrap();
        let mut db = super::open(prepare(&data).unwrap()).await.unwrap();
        let n: i64 = sqlx::query_scalar(
            "SELECT count(*) FROM bindings WHERE namespace='mock-local'
            AND profile_id='mock' AND profile_revision=1 AND native_id=printf('%032d',3)",
        )
        .fetch_one(&mut db)
        .await?;
        assert_eq!(n, 1);
        assert!(db.execute("INSERT INTO sessions(session_id,owner_id,workspace_id,title,profile_id,profile_revision,model,created_at,create_key)
            VALUES(printf('%032d',4),'owner',printf('%032d',2),'test','mock-missing',1,'deterministic',0,randomblob(32))").await.is_err());
        close(db).await.unwrap();
    }
    assert!(before == fs::read(data.join(format!("yiwocode.v{version}.recovery"))).unwrap());
    let after = fs::read(fixture.file()).unwrap();
    assert!(fixture.run(previous).await.is_err());
    assert!(after == fs::read(fixture.file()).unwrap());
    Ok(())
}

#[tokio::test]
async fn parameters_migrate_prior_commands_without_changing_the_binding() -> sqlx::Result<()> {
    let fixture = Fixture::new("parameters");
    let previous = &super::PLAN[..20];
    fixture.run(previous).await.unwrap();
    let data = fixture.0.join("data");
    {
        let _lock = data::lock(&data).unwrap();
        let mut db = options(&fixture.file()).connect().await?;
        db.execute("INSERT INTO users VALUES ('owner','owner','Admin','$argon2id$fixture',1);
          INSERT INTO projects(project_id,owner_id,name,parent_identity,root,root_identity,create_key)
            VALUES(printf('%032d',1),'owner','test','parent','demo','root','request');
          INSERT INTO workspaces VALUES(printf('%032d',2),printf('%032d',1),1);
          INSERT INTO sessions(session_id,owner_id,workspace_id,title,profile_id,profile_revision,model,created_at,create_key)
            VALUES(printf('%032d',3),'owner',printf('%032d',2),'test','mock',1,'deterministic',0,zeroblob(32));
          INSERT INTO commands SELECT printf('%032d',4),'server','owner',session_id,'start',zeroblob(16),0,'cli',zeroblob(16),
            binding_id,'turn.start',zeroblob(32),zeroblob(8),2,printf('%032d',5),1 FROM bindings").await?;
        close(db).await.unwrap();
    }
    let before = fs::read(fixture.file()).unwrap();
    {
        let _lock = data::lock(&data).unwrap();
        let mut db = super::open(prepare(&data).unwrap()).await.unwrap();
        let n: i64 = sqlx::query_scalar(
            "SELECT count(*) FROM turn_parameters p JOIN commands c USING(command_id)
             JOIN bindings b USING(binding_id) WHERE b.model=p.model AND p.model='deterministic' AND p.reasoning='low'",
        )
        .fetch_one(&mut db)
        .await?;
        assert_eq!(n, 1);
        assert!(db.execute("DELETE FROM turn_parameters").await.is_err());
        close(db).await.unwrap();
    }
    assert!(before == fs::read(data.join("yiwocode.v20.recovery")).unwrap());
    let after = fs::read(fixture.file()).unwrap();
    assert!(fixture.run(previous).await.is_err());
    assert!(after == fs::read(fixture.file()).unwrap());
    Ok(())
}

#[tokio::test]
async fn administration_preserves_prior_proof_and_immutable_audit() -> sqlx::Result<()> {
    let fixture = Fixture::new("administration");
    let previous = &super::PLAN[..35];
    fixture.run(previous).await.unwrap();
    let data = fixture.0.join("data");
    {
        let _lock = data::lock(&data).unwrap();
        let mut db = options(&fixture.file()).connect().await?;
        db.execute(
            "INSERT INTO users VALUES ('owner','owner','Admin','$argon2id$fixture',1);
            INSERT INTO recent_auth SELECT zeroblob(32),server_id,'owner',1,zeroblob(16),
                zeroblob(16),'cli','settings',1,301 FROM server_meta;
            INSERT INTO step_up_audit SELECT zeroblob(16),1,server_id,'owner',zeroblob(16),
                'cli','settings.reauth',zeroblob(16),'success','verified' FROM server_meta",
        )
        .await?;
        close(db).await.unwrap();
    }
    let before = fs::read(fixture.file()).unwrap();
    {
        let _lock = data::lock(&data).unwrap();
        let mut db = super::open(prepare(&data).unwrap()).await.unwrap();
        let prior: (String, String) =
            sqlx::query_as("SELECT purpose,action FROM recent_auth,step_up_audit")
                .fetch_one(&mut db)
                .await?;
        assert_eq!(prior, ("settings".into(), "settings.reauth".into()));
        assert!(db.execute("DELETE FROM step_up_audit").await.is_err());
        close(db).await.unwrap();
    }
    assert!(before == fs::read(data.join("yiwocode.v35.recovery")).unwrap());
    assert!(fixture.run(previous).await.is_err());
    Ok(())
}

#[tokio::test]
async fn retention_migration_and_interrupted_collection() -> sqlx::Result<()> {
    use super::retention::batch;
    let fixture = Fixture::new("retention");
    let previous = &super::PLAN[..36];
    fixture.run(previous).await.unwrap();
    let data = fixture.0.join("data");
    {
        let _lock = data::lock(&data).unwrap();
        let mut db = options(&fixture.file()).connect().await?;
        db.execute("INSERT INTO users VALUES('owner','owner','Admin','$argon2id$fixture',1);
            INSERT INTO projects(project_id,owner_id,name,parent_identity,root,root_identity,create_key)
                VALUES(printf('%032x',1),'owner','test','parent','root','root','seed');
            INSERT INTO workspaces VALUES(printf('%032x',2),printf('%032x',1),1);
            INSERT INTO sessions(session_id,owner_id,workspace_id,title,profile_id,profile_revision,model,created_at,create_key)
                VALUES(printf('%032x',3),'owner',printf('%032x',2),'test','mock',1,'deterministic',1,randomblob(32))").await?;
        for id in 1..=3 {
            use sha2::{Digest, Sha256};
            sqlx::query("INSERT INTO attachments SELECT printf('%032x',?),session_id,server_id,
                owner_id,zeroblob(16),randomblob(32),1,'file.bin','application/octet-stream',1,?,X'01'
                FROM sessions CROSS JOIN server_meta")
                .bind(id).bind(Sha256::digest([1]).as_slice()).execute(&mut db).await?;
        }
        close(db).await.unwrap();
    }
    let before = fs::read(fixture.file()).unwrap();
    let _lock = data::lock(&data).unwrap();
    let mut db = super::open(prepare(&data).unwrap()).await.unwrap();
    assert!(before == fs::read(data.join("yiwocode.v36.recovery")).unwrap());
    let plan = batch(&mut db, 30, None).await.unwrap();
    assert_eq!(plan["objects"], 3);
    db.execute(
        "CREATE TEMP TRIGGER stop_collection AFTER DELETE ON attachments
        WHEN (SELECT count(*) FROM attachments)=1 BEGIN SELECT RAISE(ABORT,'controlled stop'); END",
    )
    .await?;
    let key = plan["sha256"].as_str().unwrap();
    assert!(matches!(
        batch(&mut db, 30, Some(key)).await,
        Err(DatabaseError::Sqlite(_))
    ));
    let counts =
        "SELECT (SELECT count(*) FROM attachments),(SELECT count(*) FROM attachment_tombstones),
        (SELECT count(*) FROM retention_batches)";
    assert_eq!(
        sqlx::query_as::<_, (i64, i64, i64)>(counts)
            .fetch_one(&mut db)
            .await?,
        (3, 0, 0)
    );
    close(db).await.unwrap();
    let mut db = super::open(prepare(&data).unwrap()).await.unwrap();
    assert_eq!(batch(&mut db, 30, None).await.unwrap(), plan);
    batch(&mut db, 30, Some(key)).await.unwrap();
    assert_eq!(
        sqlx::query_as::<_, (i64, i64, i64)>(counts)
            .fetch_one(&mut db)
            .await?,
        (0, 3, 1)
    );
    close(db).await.unwrap();
    Ok(())
}

#[tokio::test]
async fn renewal_keeps_legacy_deadlines_revocations_and_rollback_copy() -> sqlx::Result<()> {
    let fixture = Fixture::new("renewal");
    let previous = &super::PLAN[..37];
    fixture.run(previous).await.unwrap();
    let data = fixture.0.join("data");
    {
        let _lock = data::lock(&data).unwrap();
        let mut db = options(&fixture.file()).connect().await?;
        db.execute("INSERT INTO users VALUES ('owner','owner','Admin','$argon2id$fixture',1);
            INSERT INTO device_families SELECT zeroblob(16),server_id,'owner',1,zeroblob(16),'web',0,1,100,1000,200 FROM server_meta;
            INSERT INTO device_tokens VALUES (zeroblob(32),zeroblob(32),zeroblob(16),100,500,NULL)").await?;
        close(db).await.unwrap();
    }
    let before = fs::read(fixture.file()).unwrap();
    {
        let _lock = data::lock(&data).unwrap();
        let mut db = super::open(prepare(&data).unwrap()).await.unwrap();
        let row:(i64,i64,i64)=sqlx::query_as("SELECT expires_at,revoked_at,access_until FROM device_families JOIN device_tokens USING(login_id)").fetch_one(&mut db).await?;
        assert_eq!(row, (1000, 200, 500));
        close(db).await.unwrap();
    }
    assert!(fixture.run(previous).await.is_err());
    let saved = data.join("yiwocode.v37.recovery");
    assert!(before == fs::read(&saved).unwrap());
    let rollback = Fixture::new("renewal-rollback");
    rollback.run(previous).await.unwrap();
    fs::copy(saved, rollback.file()).unwrap();
    rollback.run(previous).await.unwrap();
    Ok(())
}

#[tokio::test]
async fn renewal_rejects_legacy_schema_drift() -> sqlx::Result<()> {
    let fixture = Fixture::new("renewal-drift");
    fixture.run(&super::PLAN[..37]).await.unwrap();
    {
        let _lock = data::lock(&fixture.0.join("data")).unwrap();
        let mut db = options(&fixture.file()).connect().await?;
        db.execute("ALTER TABLE device_families RENAME COLUMN admin TO other_role")
            .await?;
        close(db).await.unwrap();
    }
    assert!(fixture.run(super::PLAN).await.is_err());
    let mut db = fixture.inspect().await?;
    assert_eq!(
        sqlx::query_scalar::<_, i64>("PRAGMA user_version")
            .fetch_one(&mut db)
            .await?,
        37
    );
    close(db).await.unwrap();
    Ok(())
}

#[tokio::test(flavor = "current_thread")]
async fn native_profiles_upgrade_without_fabricating_bindings() -> sqlx::Result<()> {
    let fixture = Fixture::new("native-profiles");
    fixture.run(&super::PLAN[..38]).await.unwrap();
    fixture.run(super::PLAN).await.unwrap();
    fixture.run(super::PLAN).await.unwrap();
    let mut db = fixture.inspect().await?;
    let count: i64 = sqlx::query_scalar(
        "SELECT (SELECT count(*) FROM native_profile_edits) + (SELECT count(*) FROM bindings)",
    )
    .fetch_one(&mut db)
    .await?;
    assert_eq!(count, 0);
    super::check_identity_schema(&mut db).await.unwrap();
    db.close().await
}

#[tokio::test(flavor = "current_thread")]
async fn coding_upgrade_never_creates_or_dispatches_native_work() -> sqlx::Result<()> {
    let fixture = Fixture::new("coding-upgrade");
    fixture.run(&super::PLAN[..39]).await.unwrap();
    fixture.run(super::PLAN).await.unwrap();
    fixture.run(super::PLAN).await.unwrap();
    let mut db = fixture.inspect().await?;
    let count: i64 = sqlx::query_scalar(
        "SELECT (SELECT count(*) FROM coding_opens) + (SELECT count(*) FROM coding_turns)
         + (SELECT count(*) FROM coding_approvals) + (SELECT count(*) FROM dispatch_attempts)",
    )
    .fetch_one(&mut db)
    .await?;
    assert_eq!(count, 0);
    super::check_identity_schema(&mut db).await.unwrap();
    db.close().await
}

#[tokio::test(flavor = "current_thread")]
async fn rpi_upgrade_preserves_codex_attempts_and_bindings() -> sqlx::Result<()> {
    let fixture = Fixture::new("rpi-upgrade");
    fixture.run(&super::PLAN[..40]).await.unwrap();
    let data = fixture.0.join("data");
    {
        let _lock = data::lock(&data).unwrap();
        let mut db = options(&fixture.file()).connect().await?;
        db.execute("INSERT INTO users VALUES ('owner','owner','Admin','$argon2id$fixture',1);
          INSERT INTO projects(project_id,owner_id,name,parent_identity,root,root_identity,create_key)
            VALUES(printf('%032d',1),'owner','test','parent','demo','root','request');
          INSERT INTO workspaces VALUES(printf('%032d',2),printf('%032d',1),1);
          INSERT INTO coding_opens VALUES(printf('%032d',3),'owner',zeroblob(16),zeroblob(32),printf('%032d',2),'codex',1,'example','low',1,0);
          INSERT INTO coding_opens VALUES(printf('%032d',4),'owner',zeroblob(16),randomblob(32),printf('%032d',2),'codex-1',2,'other','high',1,0);
          INSERT INTO sessions(session_id,owner_id,workspace_id,title,profile_id,profile_revision,model,created_at,create_key)
            VALUES(printf('%032d',3),'owner',printf('%032d',2),'test','codex',1,'example',0,zeroblob(32));
          INSERT INTO bindings(binding_id,session_id,profile_id,profile_revision,model,namespace,native_id)
            VALUES(printf('%032d',5),printf('%032d',3),'codex',1,'example','codex-native','original')").await?;
        close(db).await.unwrap();
    }
    let before = fs::read(fixture.file()).unwrap();
    {
        let _lock = data::lock(&data).unwrap();
        let mut db = super::open(prepare(&data).unwrap()).await.unwrap();
        let counts:(i64,i64,i64)=sqlx::query_as("SELECT
            (SELECT count(*) FROM coding_opens o JOIN bindings b USING(session_id,profile_id,profile_revision,model) WHERE o.effort='low' AND b.native_id='original' AND b.namespace='codex-native'),
            (SELECT count(*) FROM coding_opens o LEFT JOIN bindings b USING(session_id) WHERE b.binding_id IS NULL AND o.profile_id='codex-1' AND o.effort='high'),
            (SELECT count(*) FROM dispatch_attempts)").fetch_one(&mut db).await?;
        assert_eq!(counts, (1, 1, 0));
        assert!(db.execute("DELETE FROM coding_opens").await.is_err());
        assert!(
            db.execute("UPDATE coding_opens SET profile_id='rpi'")
                .await
                .is_err()
        );
        close(db).await.unwrap();
    }
    assert!(before == fs::read(data.join("yiwocode.v40.recovery")).unwrap());
    Ok(())
}

#[tokio::test]
async fn composer_upgrade_does_not_grant_or_dispatch_and_keeps_recovery() -> sqlx::Result<()> {
    let fixture = Fixture::new("composer-upgrade");
    fixture.run(&super::PLAN[..41]).await.unwrap();
    let before = fs::read(fixture.file()).unwrap();
    fixture.run(super::PLAN).await.unwrap();
    fixture.run(super::PLAN).await.unwrap();
    let mut db = fixture.inspect().await?;
    super::check_identity_schema(&mut db).await.unwrap();
    let count: i64 = sqlx::query_scalar(
        "SELECT (SELECT count(*) FROM current_session_views)
        + (SELECT count(*) FROM dispatch_attempts) + (SELECT count(*) FROM attachments)",
    )
    .fetch_one(&mut db)
    .await?;
    assert_eq!(count, 0);
    assert!(before == fs::read(fixture.0.join("data/yiwocode.v41.recovery")).unwrap());
    db.close().await
}

#[tokio::test]
async fn input_upgrade_preserves_recovery_without_granting_access() -> sqlx::Result<()> {
    let fixture = Fixture::new("input-upgrade");
    fixture.run(&super::PLAN[..42]).await.unwrap();
    let before = fs::read(fixture.file()).unwrap();
    fixture.run(super::PLAN).await.unwrap();
    fixture.run(super::PLAN).await.unwrap();
    let mut db = fixture.inspect().await?;
    super::check_identity_schema(&mut db).await.unwrap();
    let count: i64 = sqlx::query_scalar(
        "SELECT (SELECT count(*) FROM current_session_views)
        + (SELECT count(*) FROM dispatch_attempts) + (SELECT count(*) FROM coding_inputs)
        + (SELECT count(*) FROM live_requests)",
    )
    .fetch_one(&mut db)
    .await?;
    assert_eq!(count, 0);
    assert!(before == fs::read(fixture.0.join("data/yiwocode.v42.recovery")).unwrap());
    db.close().await
}

#[tokio::test]
async fn managed_upgrade_preserves_recovery_without_granting_access() -> sqlx::Result<()> {
    let fixture = Fixture::new("managed-upgrade");
    fixture.run(&super::PLAN[..43]).await.unwrap();
    let before = fs::read(fixture.file()).unwrap();
    fixture.run(super::PLAN).await.unwrap();
    fixture.run(super::PLAN).await.unwrap();
    let mut db = fixture.inspect().await?;
    super::check_identity_schema(&mut db).await.unwrap();
    let count: i64 = sqlx::query_scalar(
        "SELECT (SELECT count(*) FROM current_session_views)
        + (SELECT count(*) FROM dispatch_attempts) + (SELECT count(*) FROM current_responders)
        + (SELECT count(*) FROM managed_worktrees)",
    )
    .fetch_one(&mut db)
    .await?;
    assert_eq!(count, 0);
    assert!(before == fs::read(fixture.0.join("data/yiwocode.v43.recovery")).unwrap());
    db.close().await
}

#[tokio::test]
async fn claude_upgrade_preserves_rpi_and_grants_no_new_lease() -> sqlx::Result<()> {
    let fixture = Fixture::new("claude-upgrade");
    fixture.run(&super::PLAN[..44]).await.unwrap();
    let data = fixture.0.join("data");
    {
        let _lock = data::lock(&data).unwrap();
        let mut db = options(&fixture.file()).connect().await?;
        db.execute("INSERT INTO users VALUES ('owner','owner','Admin','$argon2id$fixture',1);
          INSERT INTO projects(project_id,owner_id,name,parent_identity,root,root_identity,create_key)
            VALUES(printf('%032d',1),'owner','test','parent','demo','root','request');
          INSERT INTO workspaces VALUES(printf('%032d',2),printf('%032d',1),1);
          INSERT INTO coding_opens VALUES(printf('%032d',3),'owner',zeroblob(16),zeroblob(32),printf('%032d',2),'rpi',1,'local/test','off',1,0)").await?;
        close(db).await.unwrap();
    }
    let before = fs::read(fixture.file()).unwrap();
    fixture.run(super::PLAN).await.unwrap();
    fixture.run(super::PLAN).await.unwrap();
    let _lock = data::lock(&data).unwrap();
    let mut db = options(&fixture.file()).connect().await?;
    super::check_identity_schema(&mut db).await.unwrap();
    let counts: (i64, i64, i64) = sqlx::query_as(
        "SELECT
        (SELECT count(*) FROM coding_opens WHERE profile_id='rpi' AND model='local/test'),
        (SELECT count(*) FROM native_leases), (SELECT count(*) FROM current_responders)",
    )
    .fetch_one(&mut db)
    .await?;
    assert_eq!(counts, (1, 0, 0));
    db.execute("INSERT INTO coding_opens VALUES(printf('%032d',4),'owner',zeroblob(16),randomblob(32),printf('%032d',2),'claude',1,'claude-sonnet-4-6','default',1,1)").await?;
    assert!(db.execute("DELETE FROM coding_opens").await.is_err());
    assert!(before == fs::read(data.join("yiwocode.v44.recovery")).unwrap());
    db.close().await
}

#[tokio::test]
async fn agy_upgrade_preserves_rpi_and_grants_no_new_lease() -> sqlx::Result<()> {
    let fixture = Fixture::new("agy-upgrade");
    fixture.run(&super::PLAN[..45]).await.unwrap();
    let data = fixture.0.join("data");
    {
        let _lock = data::lock(&data).unwrap();
        let mut db = options(&fixture.file()).connect().await?;
        db.execute("INSERT INTO users VALUES ('owner','owner','Admin','$argon2id$fixture',1);
          INSERT INTO projects(project_id,owner_id,name,parent_identity,root,root_identity,create_key)
            VALUES(printf('%032d',1),'owner','test','parent','demo','root','request');
          INSERT INTO workspaces VALUES(printf('%032d',2),printf('%032d',1),1);
          INSERT INTO coding_opens VALUES(printf('%032d',3),'owner',zeroblob(16),zeroblob(32),printf('%032d',2),'rpi',1,'local/test','off',1,0)").await?;
        close(db).await.unwrap();
    }
    let before = fs::read(fixture.file()).unwrap();
    fixture.run(super::PLAN).await.unwrap();
    fixture.run(super::PLAN).await.unwrap();
    let _lock = data::lock(&data).unwrap();
    let mut db = options(&fixture.file()).connect().await?;
    super::check_identity_schema(&mut db).await.unwrap();
    let counts: (i64, i64, i64) = sqlx::query_as(
        "SELECT
        (SELECT count(*) FROM coding_opens WHERE profile_id='rpi' AND model='local/test'),
        (SELECT count(*) FROM native_leases), (SELECT count(*) FROM current_responders)",
    )
    .fetch_one(&mut db)
    .await?;
    assert_eq!(counts, (1, 0, 0));
    db.execute("INSERT INTO coding_opens VALUES(printf('%032d',4),'owner',zeroblob(16),randomblob(32),printf('%032d',2),'agy',1,'gemini-4-neon-low','default',1,1)").await?;
    assert!(db.execute("DELETE FROM coding_opens").await.is_err());
    assert!(before == fs::read(data.join("yiwocode.v45.recovery")).unwrap());
    db.close().await
}

#[tokio::test]
async fn acp_upgrade_preserves_rpi_and_grants_no_new_lease() -> sqlx::Result<()> {
    let fixture = Fixture::new("acp-upgrade");
    fixture.run(&super::PLAN[..46]).await.unwrap();
    let data = fixture.0.join("data");
    {
        let _lock = data::lock(&data).unwrap();
        let mut db = options(&fixture.file()).connect().await?;
        db.execute("INSERT INTO users VALUES ('owner','owner','Admin','$argon2id$fixture',1);
          INSERT INTO projects(project_id,owner_id,name,parent_identity,root,root_identity,create_key)
            VALUES(printf('%032d',1),'owner','test','parent','demo','root','request');
          INSERT INTO workspaces VALUES(printf('%032d',2),printf('%032d',1),1);
          INSERT INTO coding_opens VALUES(printf('%032d',3),'owner',zeroblob(16),zeroblob(32),printf('%032d',2),'rpi',1,'local/test','off',1,0)").await?;
        close(db).await.unwrap();
    }
    let before = fs::read(fixture.file()).unwrap();
    fixture.run(super::PLAN).await.unwrap();
    fixture.run(super::PLAN).await.unwrap();
    let _lock = data::lock(&data).unwrap();
    let mut db = options(&fixture.file()).connect().await?;
    super::check_identity_schema(&mut db).await.unwrap();
    let counts: (i64, i64, i64) = sqlx::query_as(
        "SELECT
        (SELECT count(*) FROM coding_opens WHERE profile_id='rpi' AND model='local/test'),
        (SELECT count(*) FROM native_leases), (SELECT count(*) FROM current_responders)",
    )
    .fetch_one(&mut db)
    .await?;
    assert_eq!(counts, (1, 0, 0));
    db.execute("INSERT INTO coding_opens VALUES(printf('%032d',4),'owner',zeroblob(16),randomblob(32),printf('%032d',2),'acp',1,'local/test','default',1,1)").await?;
    assert!(db.execute("DELETE FROM coding_opens").await.is_err());
    assert!(before == fs::read(data.join("yiwocode.v46.recovery")).unwrap());
    db.close().await
}

#[tokio::test]
async fn native_history_upgrade_replaces_only_the_guard_and_view() -> sqlx::Result<()> {
    let fixture = Fixture::new("history-upgrade");
    fixture.run(&super::PLAN[..47]).await.unwrap();
    let data = fixture.0.join("data");
    let original = fs::read(fixture.file()).unwrap();
    fixture.run(super::PLAN).await.unwrap();
    fixture.run(super::PLAN).await.unwrap();
    let _lock = data::lock(&data).unwrap();
    let mut db = options(&fixture.file()).connect().await?;
    super::check_identity_schema(&mut db).await.unwrap();
    assert!(original == fs::read(data.join("yiwocode.v47.recovery")).unwrap());
    let counts:(i64,i64,i64)=sqlx::query_as("SELECT (SELECT count(*) FROM history_imports),(SELECT count(*) FROM current_session_views),(SELECT count(*) FROM native_leases)").fetch_one(&mut db).await?;
    assert_eq!(counts, (0, 0, 0));
    db.execute("DROP TRIGGER history_import_no_replace").await?;
    assert!(super::check_identity_schema(&mut db).await.is_err());
    db.close().await
}

#[tokio::test]
async fn native_transfer_upgrade_preserves_recovery_and_checks_binding_guard() -> sqlx::Result<()> {
    let fixture = Fixture::new("transfer-upgrade");
    fixture.run(&super::PLAN[..48]).await.unwrap();
    let original = fs::read(fixture.file()).unwrap();
    fixture.run(super::PLAN).await.unwrap();
    fixture.run(super::PLAN).await.unwrap();
    let data = fixture.0.join("data");
    let _lock = data::lock(&data).unwrap();
    let mut db = options(&fixture.file()).connect().await?;
    super::check_identity_schema(&mut db).await.unwrap();
    assert!(original == fs::read(data.join("yiwocode.v48.recovery")).unwrap());
    let count: i64 = sqlx::query_scalar("SELECT count(*) FROM active_coding")
        .fetch_one(&mut db)
        .await?;
    assert_eq!(count, 0);
    assert!(db.execute("INSERT INTO native_transfers VALUES('fake','fake',printf('%032d',1),'low',zeroblob(32))").await.is_err());
    db.execute("DROP TRIGGER binding_matches_session").await?;
    assert!(super::check_identity_schema(&mut db).await.is_err());
    db.close().await
}

#[tokio::test]
async fn native_inbox_upgrade_checks_visibility_and_preserves_recovery() -> sqlx::Result<()> {
    let fixture = Fixture::new("native-inbox");
    fixture.run(&super::PLAN[..49]).await.unwrap();
    let original = fs::read(fixture.file()).unwrap();
    fixture.run(super::PLAN).await.unwrap();
    fixture.run(super::PLAN).await.unwrap();
    let data = fixture.0.join("data");
    let _lock = data::lock(&data).unwrap();
    let mut db = options(&fixture.file()).connect().await?;
    super::check_identity_schema(&mut db).await.unwrap();
    assert!(original == fs::read(data.join("yiwocode.v49.recovery")).unwrap());
    let count: i64 = sqlx::query_scalar("SELECT count(*) FROM visible_notifications")
        .fetch_one(&mut db)
        .await?;
    assert_eq!(count, 0);
    db.execute("DROP VIEW notification_access").await?;
    assert!(super::check_identity_schema(&mut db).await.is_err());
    db.close().await
}

#[tokio::test]
async fn history_upgrade_indexes_only_completed_turns_and_preserves_recovery() -> sqlx::Result<()> {
    let fixture = Fixture::new("history-reads");
    fixture.run(&super::PLAN[..50]).await.unwrap();
    let original = fs::read(fixture.file()).unwrap();
    fixture.run(super::PLAN).await.unwrap();
    fixture.run(super::PLAN).await.unwrap();
    let data = fixture.0.join("data");
    let _lock = data::lock(&data).unwrap();
    let mut db = options(&fixture.file()).connect().await?;
    super::check_identity_schema(&mut db).await.unwrap();
    assert!(original == fs::read(data.join("yiwocode.v50.recovery")).unwrap());
    let plan: Vec<(i64, i64, i64, String)> = sqlx::query_as(
        "EXPLAIN QUERY PLAN SELECT e.turn_id FROM events e JOIN commands c
         ON c.command_id=e.command_id AND c.session_id=e.session_id
         WHERE e.session_id=? AND e.kind='turn.completed' ORDER BY e.seq DESC LIMIT 1",
    )
    .bind("history")
    .fetch_all(&mut db)
    .await?;
    assert!(
        plan.iter()
            .any(|row| row.3.contains("completed_turns_by_session"))
    );
    db.execute("DROP INDEX completed_turns_by_session").await?;
    assert!(super::check_identity_schema(&mut db).await.is_err());
    db.close().await
}

#[tokio::test]
async fn pi_upgrade_preserves_rpi_and_grants_no_new_lease() -> sqlx::Result<()> {
    let fixture = Fixture::new("pi-upgrade");
    fixture.run(&super::PLAN[..51]).await.unwrap();
    let data = fixture.0.join("data");
    {
        let _lock = data::lock(&data).unwrap();
        let mut db = options(&fixture.file()).connect().await?;
        db.execute("INSERT INTO users VALUES ('owner','owner','Admin','$argon2id$fixture',1);
          INSERT INTO projects(project_id,owner_id,name,parent_identity,root,root_identity,create_key)
            VALUES(printf('%032d',1),'owner','test','parent','demo','root','request');
          INSERT INTO workspaces VALUES(printf('%032d',2),printf('%032d',1),1);
          INSERT INTO coding_opens VALUES(printf('%032d',3),'owner',zeroblob(16),zeroblob(32),printf('%032d',2),'rpi',1,'local/test','off',1,0)").await?;
        close(db).await.unwrap();
    }
    let before = fs::read(fixture.file()).unwrap();
    fixture.run(super::PLAN).await.unwrap();
    fixture.run(super::PLAN).await.unwrap();
    let _lock = data::lock(&data).unwrap();
    let mut db = options(&fixture.file()).connect().await?;
    super::check_identity_schema(&mut db).await.unwrap();
    let counts: (i64, i64, i64) = sqlx::query_as(
        "SELECT
        (SELECT count(*) FROM coding_opens WHERE profile_id='rpi' AND model='local/test'),
        (SELECT count(*) FROM native_leases), (SELECT count(*) FROM current_responders)",
    )
    .fetch_one(&mut db)
    .await?;
    assert_eq!(counts, (1, 0, 0));
    db.execute("INSERT INTO coding_opens VALUES(printf('%032d',4),'owner',zeroblob(16),randomblob(32),printf('%032d',2),'pi',1,'local/test','default',1,1)").await?;
    assert!(db.execute("DELETE FROM coding_opens").await.is_err());
    db.execute("DROP TRIGGER pi_history_no_replace").await?;
    assert!(super::check_identity_schema(&mut db).await.is_err());
    assert!(before == fs::read(data.join("yiwocode.v51.recovery")).unwrap());
    db.close().await
}

#[tokio::test]
async fn grok_upgrade_preserves_pi_and_grants_no_new_lease() -> sqlx::Result<()> {
    let fixture = Fixture::new("grok-upgrade");
    fixture.run(&super::PLAN[..52]).await.unwrap();
    let data = fixture.0.join("data");
    {
        let _lock = data::lock(&data).unwrap();
        let mut db = options(&fixture.file()).connect().await?;
        db.execute("INSERT INTO users VALUES ('owner','owner','Admin','$argon2id$fixture',1);
          INSERT INTO projects(project_id,owner_id,name,parent_identity,root,root_identity,create_key)
            VALUES(printf('%032d',1),'owner','test','parent','demo','root','request');
          INSERT INTO workspaces VALUES(printf('%032d',2),printf('%032d',1),1);
          INSERT INTO coding_opens VALUES(printf('%032d',3),'owner',zeroblob(16),zeroblob(32),printf('%032d',2),'pi',1,'local/test','off',1,0)").await?;
        close(db).await.unwrap();
    }
    let before = fs::read(fixture.file()).unwrap();
    fixture.run(super::PLAN).await.unwrap();
    fixture.run(super::PLAN).await.unwrap();
    let _lock = data::lock(&data).unwrap();
    let mut db = options(&fixture.file()).connect().await?;
    super::check_identity_schema(&mut db).await.unwrap();
    let counts: (i64, i64, i64) = sqlx::query_as(
        "SELECT
        (SELECT count(*) FROM coding_opens WHERE profile_id='pi' AND model='local/test'),
        (SELECT count(*) FROM native_leases), (SELECT count(*) FROM current_responders)",
    )
    .fetch_one(&mut db)
    .await?;
    assert_eq!(counts, (1, 0, 0));
    db.execute("INSERT INTO coding_opens VALUES(printf('%032d',4),'owner',zeroblob(16),randomblob(32),printf('%032d',2),'grok',1,'grok-4.7','default',1,1)").await?;
    assert!(db.execute("DELETE FROM coding_opens").await.is_err());
    db.execute("DROP TRIGGER grok_history_no_replace").await?;
    assert!(super::check_identity_schema(&mut db).await.is_err());
    assert!(before == fs::read(data.join("yiwocode.v52.recovery")).unwrap());
    db.close().await
}

#[tokio::test]
async fn rename_upgrade_preserves_worktree_receipts_and_unfinished_removals() -> sqlx::Result<()> {
    let fixture = Fixture::new("managed-rename");
    fixture.run(&super::PLAN[..53]).await.unwrap();
    let data = fixture.0.join("data");
    {
        let _lock = data::lock(&data).unwrap();
        let mut db = options(&fixture.file()).connect().await?;
        db.execute("INSERT INTO users VALUES ('owner','owner','Admin','$argon2id$fixture',1);
          INSERT INTO projects(project_id,owner_id,name,parent_identity,root,root_identity,create_key)
            VALUES(printf('%032d',1),'owner','test','parent','demo','root','request');
          INSERT INTO workspaces VALUES(printf('%032d',2),printf('%032d',1),1);
          INSERT INTO workspaces VALUES(printf('%032d',3),printf('%032d',1),0);
          INSERT INTO worktree_attempts VALUES(zeroblob(16),1,'server','owner',zeroblob(16),zeroblob(32),
            printf('%032d',1),printf('%032d',3),'create','original',printf('%040d',1),'repo','tree','admin',zeroblob(32));
          INSERT INTO worktree_results VALUES(zeroblob(16),2,'success');
          INSERT INTO worktree_attempts VALUES(randomblob(16),3,'server','owner',zeroblob(16),randomblob(32),
            printf('%032d',1),printf('%032d',3),'remove','original',printf('%040d',1),'repo','tree','admin',zeroblob(32));").await?;
        close(db).await.unwrap();
    }
    let before = fs::read(fixture.file()).unwrap();
    fixture.run(super::PLAN).await.unwrap();
    fixture.run(super::PLAN).await.unwrap();
    let _lock = data::lock(&data).unwrap();
    let mut db = options(&fixture.file()).connect().await?;
    super::check_identity_schema(&mut db).await.unwrap();
    let counts:(i64,i64,i64)=sqlx::query_as("SELECT
        (SELECT count(*) FROM worktree_attempts WHERE new_branch IS NULL),
        (SELECT count(*) FROM worktree_results WHERE attempt_id=zeroblob(16) AND outcome='success'),
        (SELECT count(*) FROM managed_worktrees WHERE user_id='owner' AND branch='original' AND manifest=zeroblob(32))")
        .fetch_one(&mut db).await?;
    assert_eq!(counts, (2, 1, 1));
    assert!(db.execute("DELETE FROM worktree_results").await.is_err());
    assert!(
        db.execute("UPDATE worktree_attempts SET branch='other'")
            .await
            .is_err()
    );
    assert!(
        db.execute("INSERT OR REPLACE INTO worktree_attempts SELECT * FROM worktree_attempts")
            .await
            .is_err()
    );
    assert!(before == fs::read(data.join("yiwocode.v53.recovery")).unwrap());
    db.close().await
}

#[tokio::test]
async fn rename_rejects_legacy_schema_drift() -> sqlx::Result<()> {
    let fixture = Fixture::new("rename-drift");
    fixture.run(&super::PLAN[..53]).await.unwrap();
    {
        let _lock = data::lock(&fixture.0.join("data")).unwrap();
        let mut db = options(&fixture.file()).connect().await?;
        db.execute("DROP TRIGGER worktree_attempts_no_update")
            .await?;
        close(db).await.unwrap();
    }
    assert!(fixture.run(super::PLAN).await.is_err());
    let mut db = fixture.inspect().await?;
    assert_eq!(
        sqlx::query_scalar::<_, i64>("PRAGMA user_version")
            .fetch_one(&mut db)
            .await?,
        53
    );
    assert_eq!(
        sqlx::query_scalar::<_, i64>(
            "SELECT count(*) FROM sqlite_schema WHERE name='worktree_attempts_no_update'"
        )
        .fetch_one(&mut db)
        .await?,
        0
    );
    close(db).await.unwrap();
    Ok(())
}

#[tokio::test]
async fn pi_tools_upgrade_preserves_prior_database_and_rejects_altered_views() -> sqlx::Result<()> {
    for drift in [false, true] {
        let fixture = Fixture::new(if drift { "pi-tools-drift" } else { "pi-tools" });
        fixture.run(&super::PLAN[..54]).await.unwrap();
        let data = fixture.0.join("data");
        if drift {
            let _lock = data::lock(&data).unwrap();
            let mut db = options(&fixture.file()).connect().await?;
            db.execute("DROP VIEW live_requests; CREATE VIEW live_requests AS SELECT 1")
                .await?;
            db.close().await?;
            drop(_lock);
            assert!(fixture.run(super::PLAN).await.is_err());
            continue;
        }
        let before = fs::read(fixture.file()).unwrap();
        fixture.run(super::PLAN).await.unwrap();
        let _lock = data::lock(&data).unwrap();
        let mut db = options(&fixture.file()).connect().await?;
        super::check_identity_schema(&mut db).await.unwrap();
        let sql: String =
            sqlx::query_scalar("SELECT sql FROM sqlite_schema WHERE name='live_requests'")
                .fetch_one(&mut db)
                .await?;
        assert!(sql.contains("'pi-native'") && sql.contains("'rpi-native'"));
        assert!(before == fs::read(data.join("yiwocode.v54.recovery")).unwrap());
        db.close().await?;
    }
    Ok(())
}

#[tokio::test]
async fn rpi_inputs_upgrade_preserves_prior_database_and_rejects_altered_views() -> sqlx::Result<()>
{
    for (prior, drift) in [
        (55, false),
        (55, true),
        (56, false),
        (56, true),
        (57, false),
        (57, true),
        (58, false),
        (58, true),
        (59, false),
        (59, true),
    ] {
        let fixture = Fixture::new(if drift {
            "pi-inputs-drift"
        } else {
            "pi-inputs"
        });
        fixture.run(&super::PLAN[..prior]).await.unwrap();
        let data = fixture.0.join("data");
        if drift {
            let _lock = data::lock(&data).unwrap();
            let mut db = options(&fixture.file()).connect().await?;
            db.execute("DROP VIEW live_requests; CREATE VIEW live_requests AS SELECT 1")
                .await?;
            db.close().await?;
            drop(_lock);
            assert!(fixture.run(super::PLAN).await.is_err());
            continue;
        }
        let before = fs::read(fixture.file()).unwrap();
        fixture.run(super::PLAN).await.unwrap();
        let _lock = data::lock(&data).unwrap();
        let mut db = options(&fixture.file()).connect().await?;
        super::check_identity_schema(&mut db).await.unwrap();
        let sql: String =
            sqlx::query_scalar("SELECT sql FROM sqlite_schema WHERE name='live_requests'")
                .fetch_one(&mut db)
                .await?;
        assert!(
            sql.contains("'claude-native','pi-native','rpi-native') AND r.kind='input'")
                && sql.contains("'rpi-native'")
        );
        assert!(before == fs::read(data.join(format!("yiwocode.v{prior}.recovery"))).unwrap());
        db.close().await?;
    }
    Ok(())
}

#[tokio::test]
async fn claude_fork_upgrade_never_invents_history_and_checks_immutable_objects() -> sqlx::Result<()>
{
    let fixture = Fixture::new("claude-forks");
    fixture.run(&super::PLAN[..59]).await.unwrap();
    let before = fs::read(fixture.file()).unwrap();
    fixture.run(super::PLAN).await.unwrap();
    let data = fixture.0.join("data");
    let _lock = data::lock(&data).unwrap();
    assert!(before == fs::read(data.join("yiwocode.v59.recovery")).unwrap());
    let mut db = options(&fixture.file()).connect().await?;
    super::check_identity_schema(&mut db).await.unwrap();
    let counts: (i64, i64, i64) = sqlx::query_as(
        "SELECT
        (SELECT count(*) FROM claude_checkpoints),
        (SELECT count(*) FROM claude_forks),
        (SELECT count(*) FROM claude_fork_sources)",
    )
    .fetch_one(&mut db)
    .await?;
    assert_eq!(counts, (0, 0, 0));
    db.execute("DROP TRIGGER claude_fork_no_replace").await?;
    assert!(super::check_identity_schema(&mut db).await.is_err());
    db.close().await?;
    Ok(())
}

#[tokio::test]
async fn claude_history_upgrade_requires_the_intact_previous_guard() -> sqlx::Result<()> {
    let prior = &super::PLAN[..60];
    let fixture = Fixture::new("claude-history-upgrade");
    fixture.run(prior).await.unwrap();
    let original = fs::read(fixture.file()).unwrap();
    fixture.run(super::PLAN).await.unwrap();
    fixture.run(super::PLAN).await.unwrap();
    let data = fixture.0.join("data");
    let _lock = data::lock(&data).unwrap();
    let mut db = options(&fixture.file()).connect().await?;
    super::check_identity_schema(&mut db).await.unwrap();
    let ddl: String = sqlx::query_scalar(
        "SELECT sql FROM sqlite_schema WHERE type='trigger' AND name='history_import_no_replace'",
    )
    .fetch_one(&mut db)
    .await?;
    assert!(ddl.contains("claude-native"));
    assert!(original == fs::read(data.join("yiwocode.v60.recovery")).unwrap());
    db.execute("DROP TRIGGER history_import_no_replace").await?;
    assert!(super::check_identity_schema(&mut db).await.is_err());
    db.close().await?;
    let drift = Fixture::new("claude-history-drift");
    drift.run(prior).await.unwrap();
    let mut db = options(&drift.file()).connect().await?;
    db.execute("DROP TRIGGER history_import_no_replace").await?;
    db.close().await?;
    assert!(drift.run(super::PLAN).await.is_err());
    Ok(())
}

#[tokio::test]
async fn pi_branch_upgrade_never_seeds_unverified_native_files() -> sqlx::Result<()> {
    let fixture = Fixture::new("pi-branches");
    fixture.run(&super::PLAN[..61]).await.unwrap();
    let before = fs::read(fixture.file()).unwrap();
    fixture.run(super::PLAN).await.unwrap();
    let data = fixture.0.join("data");
    let _lock = data::lock(&data).unwrap();
    assert!(before == fs::read(data.join("yiwocode.v61.recovery")).unwrap());
    let mut db = options(&fixture.file()).connect().await?;
    super::check_identity_schema(&mut db).await.unwrap();
    let count: i64 = sqlx::query_scalar("SELECT count(*) FROM pi_branches")
        .fetch_one(&mut db)
        .await?;
    assert_eq!(count, 0);
    db.execute("DROP TRIGGER pi_branch_no_replace").await?;
    assert!(super::check_identity_schema(&mut db).await.is_err());
    db.close().await?;
    Ok(())
}

#[tokio::test]
async fn pi_metadata_preserves_the_last_sealed_effect() -> sqlx::Result<()> {
    let mut db = SqliteConnection::connect("sqlite::memory:").await?;
    db.execute("CREATE TABLE sessions(session_id TEXT PRIMARY KEY);
        CREATE TABLE commands(command_id TEXT PRIMARY KEY,session_id TEXT,binding_id TEXT,revision INTEGER,canonical BLOB);
        CREATE TABLE turns(command_id TEXT PRIMARY KEY,state TEXT);
        CREATE TABLE dispatch_attempts(command_id TEXT PRIMARY KEY,generation INTEGER);
        CREATE TABLE pi_history(command_id TEXT PRIMARY KEY,digest TEXT);").await?;
    db.execute(super::PI_BRANCHES_SCHEMA).await?;
    for (i, (kind, state, digest, copy, compact)) in [
        ("rename", "completed", "a", false, false),
        ("text", "completed", "b", true, true),
        ("rename", "completed", "c", true, true),
        ("compact", "interrupted", "c", false, true),
        ("rename", "completed", "d", false, true),
        ("compact", "completed", "e", true, false),
        ("rename", "completed", "f", true, false),
        ("text", "interrupted", "g", false, false),
        ("rename", "completed", "h", false, false),
        ("text", "failed", "i", false, false),
        ("rename", "completed", "j", false, false),
        ("tree", "completed", "k", true, true),
        ("tree", "interrupted", "k", false, true),
        ("tree", "failed", "l", false, false),
        ("rename", "completed", "m", false, false),
    ]
    .into_iter()
    .enumerate()
    {
        let id = i.to_string();
        let part = if kind == "text" {
            serde_json::json!({"type":"text"})
        } else {
            serde_json::json!({"type":"native_command","name":kind})
        };
        let command = serde_json::json!({"payload":{"content":[part]}});
        sqlx::query("INSERT INTO commands VALUES(?,'s','b',?,?)")
            .bind(&id)
            .bind(i as i64)
            .bind(command.to_string().into_bytes())
            .execute(&mut db)
            .await?;
        sqlx::query("INSERT INTO turns VALUES(?,?)")
            .bind(&id)
            .bind(state)
            .execute(&mut db)
            .await?;
        sqlx::query("INSERT INTO pi_history VALUES(?,?)")
            .bind(&id)
            .bind(digest)
            .execute(&mut db)
            .await?;
        sqlx::query("INSERT INTO dispatch_attempts VALUES(?,?)")
            .bind(&id)
            .bind(i as i64)
            .execute(&mut db)
            .await?;
        let actual: (bool, bool) = sqlx::query_as(
            "SELECT copyable,compactable FROM pi_history_effects WHERE command_id=?",
        )
        .bind(&id)
        .fetch_one(&mut db)
        .await?;
        assert_eq!(actual, (copy, compact), "step {i}");
    }
    Ok(())
}

#[tokio::test]
async fn rpi_transfer_upgrade_checks_the_previous_trigger_and_preserves_the_backup()
-> sqlx::Result<()> {
    let fixture = Fixture::new("rpi-transfer");
    let prior = &super::PLAN[..62];
    fixture.run(prior).await.unwrap();
    let before = fs::read(fixture.file()).unwrap();
    fixture.run(super::PLAN).await.unwrap();
    let data = fixture.0.join("data");
    let _lock = data::lock(&data).unwrap();
    let mut db = options(&fixture.file()).connect().await?;
    super::check_identity_schema(&mut db).await.unwrap();
    let trigger: String = sqlx::query_scalar(
        "SELECT sql FROM sqlite_schema WHERE name='native_transfers_no_replace'",
    )
    .fetch_one(&mut db)
    .await?;
    assert!(trigger.contains("a.target_revision BETWEEN 1 AND 9007199254740991"));
    assert!(before == fs::read(data.join("yiwocode.v62.recovery")).unwrap());
    db.close().await?;
    let drift = Fixture::new("rpi-transfer-drift");
    drift.run(prior).await.unwrap();
    let mut db = options(&drift.file()).connect().await?;
    db.execute("DROP TRIGGER native_transfers_no_replace")
        .await?;
    db.close().await?;
    assert!(drift.run(super::PLAN).await.is_err());
    Ok(())
}

#[tokio::test(flavor = "current_thread")]
async fn codex_service_upgrade_binds_existing_profile_edits_and_detects_drift() -> sqlx::Result<()>
{
    let fixture = Fixture::new("codex-services");
    fixture.run(&super::PLAN[..63]).await.unwrap();
    let data = fixture.0.join("data");
    {
        let _lock = data::lock(&data).unwrap();
        let mut db = options(&fixture.file()).connect().await?;
        db.execute("INSERT INTO users VALUES ('owner','owner','Admin','$argon2id$fixture',1);
          INSERT INTO projects(project_id,owner_id,name,parent_identity,root,root_identity,create_key)
            VALUES(printf('%032d',1),'owner','test','parent','demo','root','request');
          INSERT INTO native_profile_edits VALUES(printf('%032d',1),1,4,'codex','test','example','low','owner',zeroblob(16),'server',zeroblob(32),0)").await?;
        db.close().await?;
    }
    let before = fs::read(fixture.file()).unwrap();
    fixture.run(super::PLAN).await.unwrap();
    assert!(before == fs::read(data.join("yiwocode.v63.recovery")).unwrap());
    let _lock = data::lock(&data).unwrap();
    let mut db = options(&fixture.file()).connect().await?;
    let row: (i64, i64) =
        sqlx::query_as("SELECT revision,service_revision FROM codex_profile_services")
            .fetch_one(&mut db)
            .await?;
    assert_eq!(row, (4, 1));
    for statement in [
        "UPDATE codex_profile_services SET service_revision=2",
        "INSERT OR REPLACE INTO codex_profile_services VALUES(printf('%032d',1),1,4,3)",
        "DELETE FROM codex_profile_services",
    ] {
        assert!(db.execute(statement).await.is_err());
    }
    super::check_identity_schema(&mut db).await.unwrap();
    db.execute("SAVEPOINT settings_drift").await?;
    db.execute("DROP TRIGGER codex_settings_no_update").await?;
    assert!(super::check_identity_schema(&mut db).await.is_err());
    db.execute("ROLLBACK TO settings_drift").await?;
    db.execute("DROP TRIGGER codex_profile_services_delete")
        .await?;
    assert!(super::check_identity_schema(&mut db).await.is_err());
    db.close().await
}

#[tokio::test]
async fn read_grants_start_empty_and_preserve_the_previous_database() -> sqlx::Result<()> {
    let fixture = Fixture::new("read-grants");
    fixture.run(&super::PLAN[..64]).await.unwrap();
    let before = fs::read(fixture.file()).unwrap();
    fixture.run(super::PLAN).await.unwrap();
    let data = fixture.0.join("data");
    assert!(before == fs::read(data.join("yiwocode.v64.recovery")).unwrap());
    let _lock = data::lock(&data).unwrap();
    let mut db = options(&fixture.file()).connect().await?;
    super::check_identity_schema(&mut db).await.unwrap();
    let counts:(i64,i64,i64)=sqlx::query_as("SELECT (SELECT count(*) FROM optional_reads),(SELECT count(*) FROM read_grants),(SELECT count(*) FROM read_attempts)").fetch_one(&mut db).await?;
    assert_eq!(counts, (0, 0, 0));
    db.execute("DROP TRIGGER read_grants_update").await?;
    assert!(super::check_identity_schema(&mut db).await.is_err());
    db.close().await
}

#[tokio::test]
async fn grok_forks_preserve_history_and_detect_schema_drift() -> sqlx::Result<()> {
    let fixture = Fixture::new("grok-forks");
    fixture.run(&super::PLAN[..65]).await.unwrap();
    let before = fs::read(fixture.file()).unwrap();
    fixture.run(super::PLAN).await.unwrap();
    let data = fixture.0.join("data");
    assert!(before == fs::read(data.join("yiwocode.v65.recovery")).unwrap());
    let _lock = data::lock(&data).unwrap();
    let mut db = options(&fixture.file()).connect().await?;
    super::check_identity_schema(&mut db).await.unwrap();
    let count: i64 = sqlx::query_scalar("SELECT count(*) FROM grok_forks")
        .fetch_one(&mut db)
        .await?;
    assert_eq!(count, 0);
    let offers: i64 = sqlx::query_scalar("SELECT count(*) FROM grok_compactable")
        .fetch_one(&mut db)
        .await?;
    assert_eq!(offers, 0);
    db.execute("DROP TRIGGER grok_fork_no_update").await?;
    assert!(super::check_identity_schema(&mut db).await.is_err());
    db.close().await
}

#[tokio::test]
async fn action_grants_start_empty_and_preserve_previous_database() -> sqlx::Result<()> {
    let fixture = Fixture::new("action-grants");
    fixture.run(&super::PLAN[..66]).await.unwrap();
    let before = fs::read(fixture.file()).unwrap();
    fixture.run(super::PLAN).await.unwrap();
    let data = fixture.0.join("data");
    assert!(before == fs::read(data.join("yiwocode.v66.recovery")).unwrap());
    let _lock = data::lock(&data).unwrap();
    let mut db = options(&fixture.file()).connect().await?;
    super::check_identity_schema(&mut db).await.unwrap();
    let counts:(i64,i64,i64)=sqlx::query_as("SELECT (SELECT count(*) FROM optional_actions),(SELECT count(*) FROM action_grants),(SELECT count(*) FROM action_attempts)").fetch_one(&mut db).await?;
    assert_eq!(counts, (0, 0, 0));
    db.execute("DROP TRIGGER action_grants_update").await?;
    assert!(super::check_identity_schema(&mut db).await.is_err());
    db.close().await
}
