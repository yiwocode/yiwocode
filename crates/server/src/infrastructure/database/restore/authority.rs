//! The operator supplies a separate trusted final checkpoint only after fencing
//! all writers. It can narrow decisions, never authenticate a restored login.
use super::{Error, Result};
use sqlx::{Executor, SqliteConnection};

pub(super) async fn reconcile(db: &mut SqliteConnection, evidence: Option<&str>) -> Result<()> {
    db.execute("CREATE TABLE restore_decisions(
        command_id TEXT PRIMARY KEY, session_id TEXT NOT NULL,
        decision TEXT NOT NULL CHECK(decision IN ('quarantined','history','revoked','blocked','unknown')),
        verified_attempt TEXT, final_state TEXT, newer_login INTEGER NOT NULL,
        fence_digest TEXT, recorded_at INTEGER NOT NULL
    ) STRICT").await?;
    if let Some(digest) = evidence {
        // The later checkpoint must extend the immutable command, event and
        // delivery records. A missing or contradictory prefix is not evidence.
        let valid:bool=sqlx::query_scalar(
            "SELECT (SELECT server_id FROM main.server_meta)=(SELECT server_id FROM fence.server_meta)
             AND (SELECT id FROM main.backup_manifest)<>(SELECT id FROM fence.backup_manifest)
             AND (SELECT recorded_at FROM main.backup_manifest)<=(SELECT recorded_at FROM fence.backup_manifest)
             AND NOT EXISTS(SELECT * FROM main.attachment_tombstones EXCEPT SELECT * FROM fence.attachment_tombstones)
             AND NOT EXISTS(SELECT attachment_id,session_id,server_id,user_id,upload_key FROM main.attachments
                EXCEPT SELECT * FROM (SELECT attachment_id,session_id,server_id,user_id,upload_key FROM fence.attachments
                UNION ALL SELECT * FROM fence.attachment_tombstones))
             AND NOT EXISTS(SELECT * FROM main.commands EXCEPT SELECT * FROM fence.commands)
             AND NOT EXISTS(SELECT * FROM main.retained_events EXCEPT SELECT * FROM fence.retained_events)
             AND NOT EXISTS(SELECT * FROM main.queue_events EXCEPT SELECT * FROM fence.queue_events)
             AND NOT EXISTS(SELECT * FROM main.dispatch_claims EXCEPT SELECT * FROM fence.dispatch_claims)
             AND NOT EXISTS(SELECT * FROM main.dispatch_audit EXCEPT SELECT * FROM fence.dispatch_audit)
             AND NOT EXISTS(SELECT * FROM main.dispatch_attempts EXCEPT SELECT * FROM fence.dispatch_attempts)
             AND NOT EXISTS(SELECT * FROM main.dispatch_grants EXCEPT SELECT * FROM fence.dispatch_grants)
             AND NOT EXISTS(SELECT * FROM main.dispatch_resolutions EXCEPT SELECT * FROM fence.dispatch_resolutions)
             AND NOT EXISTS(SELECT * FROM main.handoff_attempts EXCEPT SELECT * FROM fence.handoff_attempts)
             AND NOT EXISTS(SELECT * FROM main.membership_audit EXCEPT SELECT * FROM fence.membership_audit)
             AND NOT EXISTS(SELECT * FROM main.session_shares EXCEPT SELECT * FROM fence.session_shares)
             AND NOT EXISTS(SELECT * FROM main.session_controls EXCEPT SELECT * FROM fence.session_controls)
             AND NOT EXISTS(SELECT * FROM main.bindings EXCEPT SELECT * FROM fence.bindings)
             AND NOT EXISTS(SELECT 1 FROM main.outbox o JOIN fence.outbox f USING(command_id)
                WHERE o.state IN ('completed','cancelled','closed','failed') AND o.state<>f.state)
             AND NOT EXISTS(SELECT 1 FROM main.device_families d JOIN fence.device_families f USING(login_id)
                WHERE d.revoked_at IS NOT NULL AND f.revoked_at IS NULL)
             AND NOT EXISTS(SELECT command_id FROM main.outbox EXCEPT SELECT command_id FROM fence.outbox)
             AND NOT EXISTS(SELECT session_id,owner_id,workspace_id FROM main.sessions
                EXCEPT SELECT session_id,owner_id,workspace_id FROM fence.sessions)")
            .fetch_one(&mut *db).await?;
        if !valid {
            return Err(Error::Snapshot);
        }
        db.execute(
            "DELETE FROM main.attachments WHERE attachment_id IN (SELECT attachment_id FROM fence.attachment_tombstones);
            INSERT INTO main.attachment_tombstones SELECT * FROM fence.attachment_tombstones
            EXCEPT SELECT * FROM main.attachment_tombstones;
            CREATE TEMP TABLE latest AS
            SELECT s.session_id, s.revision, v.revision AS acl FROM fence.sessions s
            LEFT JOIN fence.session_access_versions v USING(session_id);
            CREATE UNIQUE INDEX latest_session ON latest(session_id)",
        )
        .await?;
        sqlx::query(include_str!("decisions.sql"))
            .bind(digest)
            .execute(&mut *db)
            .await?;
    } else {
        db.execute(
            "CREATE TEMP TABLE latest(session_id TEXT,revision INTEGER,acl INTEGER);
            INSERT INTO restore_decisions
            SELECT c.command_id,c.session_id,'quarantined',NULL,NULL,0,NULL,unixepoch()
            FROM commands c JOIN outbox o USING(command_id)",
        )
        .await?;
    }
    db.execute(include_str!("isolate.sql")).await?;
    Ok(())
}
