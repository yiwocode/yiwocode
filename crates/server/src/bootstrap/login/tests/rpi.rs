//! Two trusted namespaces, one shared history ID and a competing alias.
use super::*;
use crate::{
    RpiProfile, RpiTarget, WriterError,
    authorization::{ProjectId, SessionId},
};
use serde_json::{Value, json};

const HISTORY: &str = "native-history";
fn profile(
    namespace: &'static str,
    account: &'static str,
    model: &'static str,
) -> RpiProfile<'static> {
    RpiProfile {
        project: ProjectId::from(1),
        revision: 2,
        target: RpiTarget {
            namespace,
            account,
            provider: "node",
            model,
        },
    }
}

async fn bind(db: &mut SqliteConnection, sid: u128, profile: RpiProfile<'_>) -> sqlx::Result<()> {
    let key = profile.binding_key().unwrap();
    let session = format!("{sid:032x}");
    sqlx::query("INSERT INTO sessions(session_id,owner_id,workspace_id,title,profile_id,profile_revision,model,created_at,create_key)
       VALUES(?,'fixture-id',printf('%032x',2),'Fixture',?,?,?,1000,randomblob(32))")
       .bind(&session).bind(&key).bind(profile.revision).bind(profile.target.model).execute(&mut *db).await?;
    sqlx::query("INSERT INTO bindings(binding_id,session_id,profile_id,profile_revision,model,namespace,native_id)
        VALUES(lower(hex(randomblob(16))),?,?,?,?,?,?)")
        .bind(&session).bind(key).bind(profile.revision).bind(profile.target.model)
        .bind(profile.target.namespace).bind(HISTORY).execute(db).await?;
    Ok(())
}

async fn login(service: &mut PasswordService) -> PasswordSession {
    let login = service
        .flow
        .login(NAME, PEER, CLI, |_| async { Ok(true) })
        .await
        .unwrap();
    let tokens = service.issue_credentials(&login, CLI).await.unwrap();
    service.check_access(&tokens.access, CLI).await.unwrap()
}

async fn handshake(
    service: &mut PasswordService,
    actor: &PasswordSession,
    profile: RpiProfile<'_>,
    rpc: &mut crate::RpiResume,
    history: &str,
    model: &str,
) -> Result<Value, crate::RpiError> {
    let generation = rpc.generation();
    let request: Value = serde_json::from_slice(
        &service
            .rpi_read(
                actor,
                rpc,
                profile,
                Some(profile.target),
                crate::RpiQuery::State,
            )
            .await
            .unwrap(),
    )?;
    assert_eq!(request["type"], "get_state");
    let result = json!({"id":request["id"],"type":"response","command":"get_state","success":true,
        "data":{"model":{"provider":"node","id":model},"sessionId":history,"isStreaming":false,
        "pendingMessageCount":0,"isCompacting":false}});
    rpc.feed(generation, format!("{result}\n").as_bytes())?;
    assert!(rpc.ready());
    let request: Value = serde_json::from_slice(
        &service
            .rpi_read(
                actor,
                rpc,
                profile,
                Some(profile.target),
                crate::RpiQuery::History,
            )
            .await
            .unwrap(),
    )?;
    assert_eq!(request["type"], "get_messages");
    let result = json!({"id":request["id"],"type":"response","command":"get_messages","success":true,
        "data":{"messages":[{"role":"user"}]}});
    rpc.feed(generation, format!("{result}\n").as_bytes())?;
    assert_eq!(rpc.history_count(), Some(1));
    Ok(request["id"].clone())
}

#[tokio::test(flavor = "current_thread")]
async fn rpi_profile_resume_is_exact_and_fenced() -> sqlx::Result<()> {
    let root = Root::new("rpi-profile");
    let mut service = root.open().await;
    service.seed("$argon2id$fixture").await?;
    service
        .db()
        .execute("UPDATE users SET role='Admin'")
        .await?;
    projects::seed_session(service.db()).await?;
    let initializer = include_str!("../../../infrastructure/database/045_claude.sql")
        .split("\n\n")
        .find(|sql| sql.starts_with("CREATE TRIGGER session_initial_binding "))
        .unwrap();
    // Substitute pre-existing history bindings only in this disposable DB.
    service
        .db()
        .execute("DROP TRIGGER session_initial_binding")
        .await?;
    let a = profile("cfg-a", "account-a", "model-a");
    let b = profile("cfg-b", "account-b", "model-b");
    let alias = profile("cfg-a", "account-a", "model-b");
    bind(service.db(), 4, a).await?;
    bind(service.db(), 5, b).await?;
    bind(service.db(), 6, alias).await?;
    service.db().execute(initializer).await?;
    let actor = login(&mut service).await;
    let first = SessionId::from(4);
    let second = SessionId::from(5);
    let third = SessionId::from(6);
    for (profile, verified, history) in [
        (a, None, HISTORY),
        (a, Some(b.target), HISTORY),
        (b, Some(b.target), HISTORY),
        (a, Some(a.target), "native"),
        (alias, Some(alias.target), HISTORY),
        (RpiProfile { revision: 3, ..a }, Some(a.target), HISTORY),
    ] {
        assert!(matches!(
            service
                .resume_rpi(&actor, first, profile, verified, history)
                .await,
            Err(WriterError::Denied)
        ));
    }
    let mut left = service
        .resume_rpi(&actor, first, a, Some(a.target), HISTORY)
        .await
        .unwrap();
    let mut right = service
        .resume_rpi(&actor, second, b, Some(b.target), HISTORY)
        .await
        .unwrap();
    assert!(matches!(
        service
            .resume_rpi(&actor, third, alias, Some(alias.target), HISTORY)
            .await,
        Err(WriterError::Conflict)
    ));
    let req_a = handshake(&mut service, &actor, a, &mut left, HISTORY, "model-a")
        .await
        .unwrap();
    let req_b = handshake(&mut service, &actor, b, &mut right, HISTORY, "model-b")
        .await
        .unwrap();
    assert!(matches!(
        service
            .rpi_read(&actor, &mut left, a, None, crate::RpiQuery::History)
            .await,
        Err(WriterError::Denied)
    ));
    assert!(matches!(
        service
            .rpi_read(
                &actor,
                &mut left,
                b,
                Some(b.target),
                crate::RpiQuery::History
            )
            .await,
        Err(WriterError::Denied)
    ));
    assert_eq!(left.generation(), right.generation());
    assert_ne!(req_a, req_b);
    let generation = left.generation();
    service.release_writer(&left.stopped()).await.unwrap();
    service.release_writer(&right.stopped()).await.unwrap();
    assert!(matches!(
        service.resume_rpi(&actor, first, a, None, HISTORY).await,
        Err(WriterError::Denied)
    ));
    let mut changed = service
        .resume_rpi(&actor, third, alias, Some(alias.target), HISTORY)
        .await
        .unwrap();
    assert!(changed.generation() > generation);
    assert!(matches!(
        handshake(
            &mut service,
            &actor,
            alias,
            &mut changed,
            HISTORY,
            "model-a"
        )
        .await,
        Err(crate::RpiError::Model)
    ));
    service.release_writer(&changed.stopped()).await.unwrap();
    let mut wrong = service
        .resume_rpi(&actor, first, a, Some(a.target), HISTORY)
        .await
        .unwrap();
    assert!(matches!(
        handshake(&mut service, &actor, a, &mut wrong, "other", "model-a").await,
        Err(crate::RpiError::Protocol)
    ));
    service.release_writer(&wrong.stopped()).await.unwrap();
    let mut revoked = service
        .resume_rpi(&actor, first, a, Some(a.target), HISTORY)
        .await
        .unwrap();
    service
        .db()
        .execute("UPDATE users SET role='Member'")
        .await?;
    assert!(matches!(
        service
            .resume_rpi(&actor, first, a, Some(a.target), HISTORY)
            .await,
        Err(WriterError::Denied)
    ));
    assert!(matches!(
        service
            .rpi_read(
                &actor,
                &mut revoked,
                a,
                Some(a.target),
                crate::RpiQuery::State
            )
            .await,
        Err(WriterError::Denied)
    ));
    service.release_writer(&revoked.stopped()).await.unwrap();
    assert_eq!(
        sqlx::query_scalar::<_, i64>("SELECT count(*) FROM native_leases WHERE holder IS NOT NULL")
            .fetch_one(service.db())
            .await?,
        0
    );
    service
        .db()
        .execute("UPDATE users SET role='Admin'")
        .await?;
    let actor = login(&mut service).await;
    let lost = service
        .resume_rpi(&actor, first, a, Some(a.target), HISTORY)
        .await
        .unwrap();
    drop(lost);
    service.close().await.unwrap();
    let mut reopened = root.open().await;
    let actor = login(&mut reopened).await;
    assert!(matches!(
        reopened
            .resume_rpi(&actor, third, alias, Some(alias.target), HISTORY)
            .await,
        Err(WriterError::Conflict)
    ));
    reopened.close().await.unwrap();
    Ok(())
}
