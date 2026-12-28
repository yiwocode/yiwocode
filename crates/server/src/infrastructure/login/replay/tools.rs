//! Replay distinguishes an omitted exit code from a real zero.
use super::*;
use sqlx::Connection;

#[tokio::test]
async fn tool_timeline_distinguishes_missing_exit_from_zero_and_rechecks_access() -> sqlx::Result<()>
{
    let mut db = SqliteConnection::connect("sqlite::memory:").await?;
    for (code, notice) in [
        (None, false),
        (Some(0), false),
        (Some(12), false),
        (None, true),
    ] {
        let row = sqlx::query(
            "SELECT 'tool.completed' AS kind, 'turn-tool-1' AS item_id, ? AS exit_code, ? AS model_retry,
            'request' AS request_id, 'turn' AS turn_id, 1 AS revision, 'web' AS client,
            'owner' AS user_id, 'binding' AS binding_id, 'claude' AS profile_id, 1 AS profile_revision,
            '0123456789abcdef0123456789abcdef' AS session_id, '0123456789abcdef0123456789abcdef' AS workspace_id,
            'Test' AS title, 1 AS last_seq, 0 AS archived, NULL AS shared_revision, 'model' AS model",
        )
        .bind(code)
        .bind(notice)
        .fetch_one(&mut db)
        .await?;
        let mut session = super::super::sessions::project_row(&row, true).unwrap();
        let result = body(&session, &row, None, false).unwrap().unwrap();
        assert_eq!(result.item.as_deref(), Some("turn-tool-1"));
        assert_eq!(result.kind, "tool.completed");
        assert_eq!(result.activity.is_some(), code.is_some() || notice);
        match result.activity {
            Some(Activity::ModelRetry) => assert!(notice),
            Some(Activity::Exit(value)) => assert_eq!(Some(value), code),
            None => assert_eq!(code, None),
            _ => panic!("unexpected activity"),
        }
        session.shared_revision = Some(1);
        assert!(body(&session, &row, None, false).unwrap().is_none());
        session.shared_revision = None;
        session.execution = None;
        assert!(body(&session, &row, None, false).unwrap().is_none());
    }
    db.close().await
}

#[tokio::test]
async fn unattempted_interruption_recovers_only_the_original_owner_request() -> sqlx::Result<()> {
    let mut db = SqliteConnection::connect("sqlite::memory:").await?;
    for start in [Some("submit"), None] {
        let row = sqlx::query(
            "SELECT 'turn.interrupted' AS kind, ? AS undispatched_request, NULL AS attempt_id,
             'stop' AS request_id, 'turn' AS turn_id, 2 AS revision, 'web' AS client,
             'owner' AS user_id, 'binding' AS binding_id, 'codex' AS profile_id, 1 AS profile_revision, NULL AS turn_model,
             '0123456789abcdef0123456789abcdef' AS session_id, '0123456789abcdef0123456789abcdef' AS workspace_id,
             'Test' AS title, 2 AS last_seq, 0 AS archived, NULL AS shared_revision, 'model' AS model",
        ).bind(start).fetch_one(&mut db).await?;
        let mut session = super::super::sessions::project_row(&row, true).unwrap();
        let result = body(&session, &row, None, false).unwrap().unwrap();
        assert_eq!(result.request, "stop");
        match result.activity {
            Some(Activity::NotDispatched { start_request }) => {
                assert_eq!(Some(start_request.as_str()), start)
            }
            None => assert!(start.is_none()),
            _ => panic!("unexpected activity"),
        }
        session.shared_revision = Some(1);
        assert!(
            body(&session, &row, None, false)
                .unwrap()
                .unwrap()
                .activity
                .is_none()
        );
        session.shared_revision = None;
        session.execution = None;
        assert!(
            body(&session, &row, None, false)
                .unwrap()
                .unwrap()
                .activity
                .is_none()
        );
    }
    db.close().await
}

#[tokio::test]
async fn unsupported_questions_disclose_no_prompt_or_shared_details() -> sqlx::Result<()> {
    let mut db = SqliteConnection::connect("sqlite::memory:").await?;
    let row = sqlx::query(
        "SELECT 'turn.cancelling' AS kind, 1 AS unsupported_question,
        'request' AS request_id, 'turn' AS turn_id, 1 AS revision, 'web' AS client,
        'owner' AS user_id, 'binding' AS binding_id, 'codex' AS profile_id, 1 AS profile_revision, NULL AS turn_model,
        '0123456789abcdef0123456789abcdef' AS session_id, '0123456789abcdef0123456789abcdef' AS workspace_id,
        'Test' AS title, 1 AS last_seq, 0 AS archived, NULL AS shared_revision, 'model' AS model"
    ).fetch_one(&mut db).await?;
    let mut session = super::super::sessions::project_row(&row, true).unwrap();
    let event = body(&session, &row, Some(true), false).unwrap().unwrap();
    assert!(event.activity.is_some() && event.text.is_none());
    session.shared_revision = Some(1);
    let limited = body(&session, &row, None, false).unwrap().unwrap();
    assert!(limited.activity.is_none() && limited.text.is_none());
    db.close().await
}
