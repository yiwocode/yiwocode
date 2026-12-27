//! Persist the attempt before calling the in-memory adapter. Only the same
//! live stream can confirm it on its next tick. Recovery never retries it.
use super::{Exposure, Failure, ProjectResult, device_role, one};
use crate::application::login::playback::Reply;
use sqlx::{Row, SqliteConnection};

pub(super) enum Action {
    Check,
    Obsolete,
    Wait,
    Resume,
    Cancel,
    Send(Reply),
}

async fn event(
    db: &mut SqliteConnection,
    command: &str,
    id: &str,
    kind: &str,
    now: i64,
) -> ProjectResult<()> {
    let (seq,revision):(i64,i64)=sqlx::query_as(
        "UPDATE sessions SET last_seq=last_seq+1 WHERE session_id=(SELECT session_id FROM turns WHERE command_id=?)
        AND last_seq<9007199254740991 RETURNING last_seq,revision").bind(command).fetch_one(&mut *db).await?;
    one(sqlx::query("INSERT INTO events(session_id,seq,command_id,turn_id,recorded_at,kind,revision,payload)
        SELECT session_id,?,command_id,turn_id,?,?,?,json_object('revision',?,'promptId',?) FROM turns WHERE command_id=?")
        .bind(seq).bind(now).bind(kind).bind(revision).bind(revision).bind(id).bind(command).execute(db).await?.rows_affected())?;
    Ok(())
}

pub(super) async fn issue(
    db: &mut SqliteConnection,
    command: &str,
    generation: i64,
    now: i64,
) -> ProjectResult<()> {
    for kind in ["approval", "input"] {
        let id: String = sqlx::query_scalar(
            "INSERT INTO interaction_requests(request_id,command_id,generation,kind,state)
            VALUES(lower(hex(randomblob(16))),?,?,?,'pending') RETURNING request_id",
        )
        .bind(command)
        .bind(generation)
        .bind(kind)
        .fetch_one(&mut *db)
        .await?;
        event(db, command, &id, &format!("{kind}.requested"), now).await?;
    }
    if let Some(deadline) = super::super::settings::current(db)
        .await?
        .approval_deadline(now)
    {
        one(sqlx::query(
            "INSERT INTO approval_deadlines(command_id,issued_at,expires_at) VALUES(?,?,?)",
        )
        .bind(command)
        .bind(now)
        .bind(deadline)
        .execute(&mut *db)
        .await?
        .rows_affected())?;
    }
    one(sqlx::query(
        "UPDATE turns SET state='waiting_approval' WHERE command_id=? AND state='running'",
    )
    .bind(command)
    .execute(db)
    .await?
    .rows_affected())?;
    Ok(())
}

pub(in crate::infrastructure::login) async fn invalidate(
    db: &mut SqliteConnection,
    command: &str,
    now: i64,
) -> ProjectResult<()> {
    // Acceptance only reserves the reply. If the ticket disappears before
    // the attempt, both devices need the invalidation after that receipt.
    let pending:Vec<(String,String)>=sqlx::query_as(
        "UPDATE interaction_requests SET state='cancelled' WHERE command_id=? AND state IN ('pending','accepted') RETURNING request_id,kind")
        .bind(command).fetch_all(&mut *db).await?;
    for (id, kind) in pending {
        event(db, command, &id, &format!("{kind}.invalidated"), now).await?;
    }
    sqlx::query(
        "UPDATE interaction_requests SET state='unknown' WHERE command_id=? AND state='attempting'",
    )
    .bind(command)
    .execute(db)
    .await?;
    Ok(())
}

pub(super) async fn confirm(db: &mut SqliteConnection, command: &str) -> ProjectResult<()> {
    sqlx::query("UPDATE interaction_requests SET state='completed' WHERE command_id=? AND state='attempting'")
        .bind(command).execute(db).await?;
    Ok(())
}

pub(super) async fn prepare(
    db: &mut SqliteConnection,
    command: &str,
    now: i64,
    exposure: Exposure,
    verified: Option<bool>,
) -> ProjectResult<Action> {
    // Recheck immediately before any adapter attempt, including a prior
    // accepted reply still waiting for its turn. Never synthesize consent.
    let expired:Option<(String,String)> = sqlx::query_as(
        "UPDATE interaction_requests SET state='cancelled'
         WHERE command_id=? AND state IN ('pending','accepted')
         AND ((kind='approval' AND (EXISTS(SELECT 1 FROM approval_deadlines d WHERE d.command_id=interaction_requests.command_id
                    AND d.expires_at<=?) OR EXISTS(SELECT 1 FROM coding_approvals ca WHERE ca.request_id=interaction_requests.request_id
                    AND ca.expires_at<=?)))
           OR (kind='input' AND EXISTS(SELECT 1 FROM coding_inputs ci WHERE ci.request_id=interaction_requests.request_id
                    AND ci.expires_at<=?))) RETURNING request_id,kind")
        .bind(command).bind(now).bind(now).bind(now).fetch_optional(&mut *db).await?;
    if let Some((id, kind)) = expired {
        event(db, command, &id, &format!("{kind}.expired"), now).await?;
        return Ok(Action::Cancel);
    }
    let response:Option<String>=sqlx::query_scalar(
        "SELECT response_id FROM interaction_requests r JOIN commands c ON c.command_id=r.response_id
         WHERE r.command_id=? AND r.state='accepted' ORDER BY c.revision LIMIT 1")
        .bind(command).fetch_optional(&mut *db).await?;
    let Some(response) = response else {
        let kind:Option<String>=sqlx::query_scalar(
            "SELECT kind FROM interaction_requests WHERE command_id=? AND state='pending' ORDER BY kind LIMIT 1")
            .bind(command).fetch_optional(&mut *db).await?;
        let state = match kind.as_deref() {
            Some("approval") => "waiting_approval",
            Some("input") => "waiting_input",
            _ => "running",
        };
        sqlx::query("UPDATE turns SET state=? WHERE command_id=? AND state<>?")
            .bind(state)
            .bind(command)
            .bind(state)
            .execute(db)
            .await?;
        return Ok(if kind.is_some() {
            Action::Wait
        } else {
            Action::Resume
        });
    };
    let Some(row)=sqlx::query("SELECT c.user_id,f.credential_version,f.admin,f.has_factor,r.kind,
            json_extract(CAST(c.canonical AS TEXT),'$.payload.decision') AS decision,
            json_extract(CAST(c.canonical AS TEXT),'$.payload.value') AS answer
        FROM interaction_requests r JOIN commands c ON c.command_id=r.response_id
        JOIN current_responders g ON g.session_id=c.session_id AND g.target_id=c.user_id AND g.acl_revision=r.grant_revision
        JOIN device_families f ON f.login_id=c.login_id AND f.user_id=c.user_id AND f.server_id=c.server_id
            AND f.device_id=c.device_id AND f.client=c.client
        WHERE c.command_id=? AND (r.kind='input' OR g.approve=1) AND c.operation=r.kind||'.respond'
        AND c.server_id=(SELECT server_id FROM server_meta WHERE singleton=1)
        AND f.revoked_at IS NULL AND f.created_at<=? AND f.expires_at>? AND c.recorded_at<=?")
        .bind(&response).bind(now).bind(now).bind(now).fetch_optional(&mut *db).await?
        else{return Ok(Action::Cancel)};
    if device_role(db, &row, now, exposure).await?.is_none() {
        return Ok(Action::Cancel);
    }
    let reply = match row.try_get::<&str, _>("kind")? {
        "input" => Reply::Input(zeroize::Zeroizing::new(row.try_get("answer")?)),
        "approval" => match row.try_get::<&str, _>("decision")? {
            "allow" => Reply::Approval(true),
            "deny" => Reply::Approval(false),
            _ => return Err(Failure::InvalidState.into()),
        },
        _ => return Err(Failure::InvalidState.into()),
    };
    // Leave the response accepted until both authorization and the
    // receiver-specific precondition have been checked on a fresh poll.
    if matches!(reply, Reply::Approval(true)) {
        match verified {
            None => return Ok(Action::Check),
            Some(false) => return Ok(Action::Obsolete),
            Some(true) => (),
        }
    }
    if matches!(reply, Reply::Approval(false)) && !sqlx::query_scalar::<_, bool>(
        "SELECT EXISTS(SELECT 1 FROM interaction_requests r JOIN coding_approvals ca USING(request_id) WHERE r.response_id=?)")
        .bind(&response).fetch_one(&mut *db).await? {
        // Fence new replies until the next tick drains the interrupted stream.
        sqlx::query("UPDATE turns SET state='cancelling' WHERE command_id=?")
            .bind(command)
            .execute(&mut *db)
            .await?;
    }
    one(sqlx::query(
        "UPDATE interaction_requests SET state='attempting',attempted_at=?
        WHERE response_id=? AND state='accepted'",
    )
    .bind(now)
    .bind(response)
    .execute(db)
    .await?
    .rows_affected())?;
    Ok(Action::Send(reply))
}

#[cfg(test)]
impl super::Store {
    pub(crate) async fn assert_expiry_during_inspection(
        &mut self,
        request: &str,
        deadline: i64,
    ) -> sqlx::Result<()> {
        use sqlx::Connection;

        let command: String = sqlx::query_scalar(
            "SELECT command_id FROM interaction_requests WHERE request_id=? AND state='accepted'",
        )
        .bind(request)
        .fetch_one(&mut self.0)
        .await?;
        let mut tx = self.0.begin().await?;
        assert!(matches!(
            prepare(&mut tx, &command, deadline - 1, Exposure::Local, None)
                .await
                .unwrap(),
            Action::Check
        ));
        tx.rollback().await?;

        // A matching file returned on the next tick cannot revive an expired grant.
        let mut tx = self.0.begin().await?;
        assert!(matches!(
            prepare(&mut tx, &command, deadline, Exposure::Local, Some(true))
                .await
                .unwrap(),
            Action::Cancel
        ));
        let state: (String, Option<i64>) = sqlx::query_as(
            "SELECT state,attempted_at FROM interaction_requests WHERE request_id=?",
        )
        .bind(request)
        .fetch_one(&mut *tx)
        .await?;
        assert_eq!(state, ("cancelled".into(), None));
        // Leave the original deadline intact for the coordinator regression.
        tx.rollback().await
    }
}

#[tokio::test]
async fn terminal_cleanup_distinguishes_reserved_attempted_and_resolved_replies() -> sqlx::Result<()>
{
    use sqlx::{Connection, Executor};
    let mut db = SqliteConnection::connect("sqlite::memory:").await?;
    db.execute("CREATE TABLE sessions(session_id,last_seq,revision);
    CREATE TABLE turns(session_id,command_id,turn_id);
    CREATE TABLE interaction_requests(command_id,request_id,kind,state);
    CREATE TABLE events(session_id,seq,command_id,turn_id,recorded_at,kind,revision,payload);
    INSERT INTO sessions VALUES('s',0,1);
    INSERT INTO turns VALUES('s','c','t');
    INSERT INTO interaction_requests VALUES('c','a','input','pending'),('c','b','approval','accepted'),('c','d','approval','attempting'),('c','e','input','completed');").await?;
    let mut tx = db.begin().await?;
    invalidate(&mut tx, "c", 10).await.unwrap();
    invalidate(&mut tx, "c", 11).await.unwrap();
    tx.commit().await?;
    let states: Vec<String> =
        sqlx::query_scalar("SELECT state FROM interaction_requests ORDER BY request_id")
            .fetch_all(&mut db)
            .await?;
    assert_eq!(states, ["cancelled", "cancelled", "unknown", "completed"]);
    let events: Vec<String> = sqlx::query_scalar("SELECT kind FROM events ORDER BY kind")
        .fetch_all(&mut db)
        .await?;
    assert_eq!(events, ["approval.invalidated", "input.invalidated"]);
    Ok(())
}
