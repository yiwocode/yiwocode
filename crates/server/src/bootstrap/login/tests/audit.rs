use super::*;
use crate::{AuditDecision, AuditResource, DeviceCredentials, DeviceOwner};

const WEB: Binding = Binding {
    client: Client::Web,
    device: [2; 16],
};
const MEMBER: &str = "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";
const ADMIN: &str = "bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb";
const MARKER: &str = "secret-input-marker";

async fn seed(service: &mut PasswordService) -> sqlx::Result<()> {
    for (id, name, role) in [(MEMBER, NAME, "Member"), (ADMIN, "operator", "Admin")] {
        sqlx::query("INSERT INTO users VALUES (?,?,?,'$argon2id$fixture',1)")
            .bind(id)
            .bind(name)
            .bind(role)
            .execute(service.db())
            .await?;
        sqlx::query("INSERT INTO password_policy(user_id) VALUES (?)")
            .bind(id)
            .execute(service.db())
            .await?;
    }
    Ok(())
}

async fn issue(
    service: &mut PasswordService,
    name: &str,
    binding: Binding,
) -> (DeviceCredentials, PasswordSession) {
    let login = service
        .flow
        .login(name, PEER, binding, |_| async { Ok(true) })
        .await
        .unwrap();
    let pair = service.issue_credentials(&login, binding).await.unwrap();
    let session = service.check_access(&pair.access, binding).await.unwrap();
    (pair, session)
}

#[tokio::test(flavor = "current_thread")]
async fn audit_attributes_actions_and_audits_its_own_access() -> sqlx::Result<()> {
    let root = Root::new("audit-access");
    let mut service = root.open().await;
    seed(&mut service).await?;
    let (_, member) = issue(&mut service, NAME, WEB).await;
    let (pair, admin) = issue(&mut service, "operator", CLI).await;
    assert!(matches!(
        service
            .list_devices(&member, WEB, DeviceOwner::Account(MARKER), None)
            .await,
        Err(LoginError::Denied)
    ));
    service
        .list_devices(&admin, CLI, DeviceOwner::Account(MEMBER), None)
        .await
        .unwrap();
    assert!(matches!(
        service.audit_records(&member, WEB, None).await,
        Err(LoginError::Denied)
    ));
    let events = service.audit_records(&admin, CLI, None).await.unwrap();
    assert_eq!(events.len(), 7);
    let allowed = events
        .iter()
        .find(|e| e.action == "device.list" && e.decision == AuditDecision::Allowed)
        .unwrap();
    let denied = events
        .iter()
        .find(|e| e.action == "device.list" && e.decision == AuditDecision::Denied)
        .unwrap();
    assert!(allowed.actor_id.as_deref() == Some(ADMIN) && allowed.binding == Some(CLI));
    assert!(denied.actor_id.as_deref() == Some(MEMBER) && denied.binding == Some(WEB));
    assert!(allowed.resource == AuditResource::DeviceList(Some(MEMBER.into())));
    assert!(denied.resource == AuditResource::DeviceList(None));
    assert!(allowed.outcome == "success" && allowed.reason == "listed");
    assert!(denied.outcome == "denied" && denied.reason == "denied");
    assert!(allowed.event_id != denied.event_id && allowed.request_id != denied.request_id);
    assert!(allowed.server_id == denied.server_id && allowed.recorded_at == 1000);
    assert!(events.iter().any(|e| e.action == "audit.query"
        && e.actor_id.as_deref() == Some(MEMBER)
        && e.decision == AuditDecision::Denied));
    service.close().await.unwrap();
    let bytes = fs::read(root.0.join("yiwocode.sqlite3")).unwrap();
    assert!(!bytes.windows(MARKER.len()).any(|s| s == MARKER.as_bytes()));
    let mut service = root.open().await;
    let admin = service.check_access(&pair.access, CLI).await.unwrap();
    let again = service.audit_records(&admin, CLI, None).await.unwrap();
    assert!(again.iter().any(|e| e.action == "audit.query"
        && e.actor_id.as_deref() == Some(ADMIN)
        && e.decision == AuditDecision::Allowed));
    assert!(
        again
            .iter()
            .any(|e| e.event_id == allowed.event_id && e.request_id == allowed.request_id)
    );
    service.close().await.unwrap();
    Ok(())
}

#[tokio::test(flavor = "current_thread")]
async fn audit_rejects_rewriting_attribution() -> sqlx::Result<()> {
    let root = Root::new("audit-rewrite");
    let mut service = root.open().await;
    seed(&mut service).await?;
    issue(&mut service, NAME, WEB).await;
    for statement in [
        "UPDATE password_audit SET user_id=NULL",
        "DELETE FROM password_audit",
        "INSERT OR REPLACE INTO password_audit SELECT * FROM password_audit",
        "INSERT OR REPLACE INTO password_audit(rowid,event_id,recorded_at,server_id,user_id,device_id,client,action,request_id,outcome,reason) SELECT rowid,randomblob(16),recorded_at,server_id,NULL,device_id,client,action,request_id,outcome,reason FROM password_audit",
    ] {
        assert!(service.db().execute(statement).await.is_err());
        let users: Vec<String> = sqlx::query_scalar("SELECT user_id FROM password_audit")
            .fetch_all(service.db())
            .await?;
        assert!(users == [MEMBER]);
    }
    service.close().await.unwrap();
    Ok(())
}

#[tokio::test(flavor = "current_thread")]
async fn audit_rechecks_every_page_and_never_discloses_on_a_failed_write() -> sqlx::Result<()> {
    let root = Root::new("audit-role");
    let mut service = root.open().await;
    seed(&mut service).await?;
    service
        .db()
        .execute("UPDATE users SET role='Viewer' WHERE role='Member'")
        .await?;
    let (_, viewer) = issue(&mut service, NAME, WEB).await;
    let (pair, admin) = issue(&mut service, "operator", CLI).await;
    assert!(matches!(
        service.audit_records(&admin, WEB, None).await,
        Err(LoginError::Denied)
    ));
    let events = service.audit_records(&admin, CLI, None).await.unwrap();
    let cursor = Some(events[0].cursor);
    assert!(matches!(
        service.audit_records(&viewer, WEB, cursor).await,
        Err(LoginError::Denied)
    ));
    service
        .db()
        .execute(
            "CREATE TEMP TRIGGER reject_query BEFORE INSERT ON audit_queries
        BEGIN SELECT RAISE(ABORT,'secret-storage-marker'); END",
        )
        .await?;
    for (actor, binding) in [(&admin, CLI), (&viewer, WEB)] {
        let err = service
            .audit_records(actor, binding, cursor)
            .await
            .err()
            .unwrap();
        assert_eq!(err, LoginError::Unavailable);
        assert!(!format!("{err:?} {err}").contains("secret-storage-marker"));
    }
    service.db().execute("DROP TRIGGER reject_query").await?;
    let rotated = service.refresh(&pair.refresh, CLI).await.unwrap();
    assert!(matches!(
        service.audit_records(&admin, CLI, cursor).await,
        Err(LoginError::Denied)
    ));
    let current = service.check_access(&rotated.access, CLI).await.unwrap();
    service
        .db()
        .execute("UPDATE users SET role='Member' WHERE role='Admin'")
        .await?;
    assert!(matches!(
        service.audit_records(&current, CLI, cursor).await,
        Err(LoginError::Denied)
    ));
    let counts: (i64, i64) =
        sqlx::query_as("SELECT count(*),sum(outcome='denied') FROM audit_queries")
            .fetch_one(service.db())
            .await?;
    assert_eq!(counts, (2, 1));
    service.close().await.unwrap();
    Ok(())
}

#[tokio::test(flavor = "current_thread")]
async fn audit_paginates_tied_events_without_reading_its_own_scan() -> sqlx::Result<()> {
    let root = Root::new("audit-pages");
    let mut service = root.open().await;
    seed(&mut service).await?;
    let (_, admin) = issue(&mut service, "operator", CLI).await;
    // The same event ID can occur in two different source tables.
    service
        .db()
        .execute(
            "WITH RECURSIVE n(i) AS (VALUES(1) UNION ALL SELECT i+1 FROM n WHERE i<70)
        INSERT INTO step_up_audit SELECT randomblob(16),recorded_at,server_id,user_id,device_id,
        client,'password.reauth',randomblob(16),'success','verified' FROM password_audit,n;
        INSERT INTO mfa_audit SELECT event_id,recorded_at,server_id,user_id,device_id,client,
        'mfa.login',randomblob(16),'denied','invalid_or_stale' FROM step_up_audit",
        )
        .await?;
    let mut cursor = None;
    let mut seen = std::collections::HashSet::new();
    for count in [64, 64, 14, 0] {
        let rows = service.audit_records(&admin, CLI, cursor).await.unwrap();
        assert_eq!(rows.len(), count);
        for row in rows {
            assert!(seen.insert((row.action, row.event_id)));
            assert!(row.action != "audit.query");
            if row.action == "mfa.login" {
                assert!(row.actor_id.is_none());
                assert!(row.resource == AuditResource::Account(Some(ADMIN.into())));
            }
            cursor = Some(row.cursor);
        }
    }
    assert_eq!(seen.len(), 142);
    service.close().await.unwrap();
    Ok(())
}

#[tokio::test(flavor = "current_thread")]
async fn audit_does_not_attribute_a_guessed_account_or_expose_unrecognized_text() -> sqlx::Result<()>
{
    let root = Root::new("audit-unverified");
    let mut service = root.open().await;
    seed(&mut service).await?;
    let (_, admin) = issue(&mut service, "operator", CLI).await;
    assert!(matches!(
        service
            .flow
            .login(NAME, PEER, WEB, |_| async { Ok(false) })
            .await,
        Err(Failure::Denied(_))
    ));
    let rows = service.audit_records(&admin, CLI, None).await.unwrap();
    let failed = rows
        .iter()
        .find(|e| e.reason == "invalid_credential")
        .unwrap();
    assert!(failed.actor_id.is_none() && failed.binding == Some(WEB));
    assert!(failed.resource == AuditResource::Account(Some(MEMBER.into())));
    service.db().execute("INSERT INTO password_audit SELECT randomblob(16),1001,server_id,NULL,
        randomblob(16),'web','password.login',randomblob(16),'denied','secret-legacy-marker' FROM server_meta").await?;
    let err = service
        .audit_records(&admin, CLI, None)
        .await
        .err()
        .unwrap();
    assert_eq!(err, LoginError::Unavailable);
    assert!(!format!("{err:?} {err}").contains("secret-legacy-marker"));
    service.close().await.unwrap();
    Ok(())
}

#[tokio::test(flavor = "current_thread")]
async fn audit_preserves_the_first_admin_across_distinct_event_ids() -> sqlx::Result<()> {
    let root = Root::new("audit-first-admin");
    let mut service = root.open().await;
    seed(&mut service).await?;
    // A separate partial unique index constrains successful bootstrap events.
    // Exercise the connection mode in which REPLACE skips delete triggers.
    service
        .db()
        .execute("PRAGMA recursive_triggers=OFF")
        .await?;
    let insert = "INSERT OR REPLACE INTO bootstrap_audit(event_id,server_id,action,resource_type,
        request_id,result,reason,created_user_id)
        SELECT lower(hex(randomblob(16))),server_id,'admin.init','server',lower(hex(randomblob(16))),
               'created','first_admin',? FROM server_meta";
    sqlx::query(insert)
        .bind(ADMIN)
        .execute(service.db())
        .await?;
    let replaced = sqlx::query(insert).bind(MEMBER).execute(service.db()).await;
    let original: Vec<String> = sqlx::query_scalar("SELECT created_user_id FROM bootstrap_audit")
        .fetch_all(service.db())
        .await?;
    assert!(replaced.is_err() && original == [ADMIN]);
    service.close().await.unwrap();
    Ok(())
}
