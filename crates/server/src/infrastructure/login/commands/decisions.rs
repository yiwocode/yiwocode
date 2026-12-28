//! The response grant never authorizes a writer lease or a new turn.
//! Bind the original grant to both retries and the later adapter attempt.
use super::*;
use crate::infrastructure::login::step_up::one;
use sqlx::SqliteConnection;

pub(super) async fn exists(
    db: &mut SqliteConnection,
    actor: &PasswordSession,
    session: SessionId,
    request: &str,
) -> ProjectResult<bool> {
    Ok(sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM commands WHERE server_id=(SELECT server_id FROM server_meta WHERE singleton=1)
        AND user_id=? AND session_id=? AND request_id=? AND operation IN ('approval.respond','input.respond'))")
        .bind(&actor.user).bind(session.encode()).bind(request).fetch_one(db).await?)
}

pub(in crate::infrastructure::login) async fn respond(
    db: &mut SqliteConnection,
    actor: &PasswordSession,
    server: &str,
    session: SessionId,
    request: &str,
    submission: Option<&Submission>,
    now: i64,
) -> ProjectResult<Receipt> {
    let id = session.encode();
    let (grant, approve): (i64, bool) = sqlx::query_as(
        "SELECT acl_revision,approve FROM current_responders WHERE session_id=? AND target_id=?",
    )
    .bind(&id)
    .bind(&actor.user)
    .fetch_optional(&mut *db)
    .await?
    .ok_or(Error::Forbidden)?;
    if matches!(
        submission.map(|s| &s.intent),
        Some(Intent::Respond { approval: true, .. })
    ) && !approve
    {
        return Err(Error::Forbidden);
    }
    if let Some(row) = sqlx::query(
        "SELECT c.operation,c.digest,c.revision,c.turn_id,r.grant_revision,r.state FROM commands c
         LEFT JOIN interaction_requests r ON r.response_id=c.command_id
         WHERE c.server_id=? AND c.user_id=? AND c.session_id=? AND c.request_id=?",
    )
    .bind(server)
    .bind(&actor.user)
    .bind(&id)
    .bind(request)
    .fetch_optional(&mut *db)
    .await?
    {
        let operation: String = row.try_get("operation")?;
        if !matches!(operation.as_str(), "approval.respond" | "input.respond") {
            return Err(Error::Key);
        }
        if (operation == "approval.respond" && !approve)
            || row.try_get::<i64, _>("grant_revision")? != grant
        {
            return Err(Error::Forbidden);
        }
        if let Some(input) = submission
            && Sha256::digest(input.canonical.as_slice()).as_slice()
                != row.try_get::<&[u8], _>("digest")?
        {
            return Err(Error::Key);
        }
        return Ok(Receipt {
            request_id: request.into(),
            operation,
            revision: row.try_get("revision")?,
            turn_id: row.try_get("turn_id")?,
            attempt: None,
            state: row.try_get("state")?,
        });
    }
    let input = submission.ok_or(Error::Missing)?;
    let Intent::Respond {
        id: prompt,
        approval,
    } = &input.intent
    else {
        return Err(Error::Invalid);
    };
    let kind = if *approval { "approval" } else { "input" };
    let operation = format!("{kind}.respond");
    let (turn,binding):(String,String)=sqlx::query_as(
        "SELECT turn_id,binding_id FROM live_requests l WHERE session_id=? AND request_id=? AND kind=?
        AND NOT EXISTS(SELECT 1 FROM approval_deadlines d JOIN interaction_requests a USING(command_id)
            WHERE d.command_id=l.command_id AND a.kind='approval' AND a.state IN ('pending','accepted')
            AND d.expires_at<=?)")
        .bind(&id).bind(prompt).bind(kind).bind(now).fetch_optional(&mut *db).await?.ok_or(Error::Conflict)?;
    if !*approval
        && let Some((count, deadline, format)) = sqlx::query_as::<_, (u8, i64,Option<String>)>(
            "SELECT question_count,expires_at,format FROM coding_inputs LEFT JOIN input_formats USING(request_id) WHERE request_id=?",
        )
        .bind(prompt)
        .fetch_optional(&mut *db)
        .await?
    {
        if now >= deadline {
            return Err(Error::Conflict);
        }
        let payload: serde_json::Value =
            serde_json::from_slice(input.canonical.as_slice()).map_err(|_| Error::Invalid)?;
        let format = format.as_deref().map(serde_json::from_str::<yiwocode_protocol::events::snapshot::ReplyFormat>).transpose().map_err(|_|crate::application::login::Failure::InvalidState)?;
        if !payload["payload"]["value"]
            .as_str()
            .is_some_and(|value| match &format {
                Some(format) => count==1 && format.accepts(value),
                None => crate::infrastructure::coding::valid_answers(value,count)
            })
        {
            return Err(Error::Invalid);
        }
    }
    if *approval
        && let Some(row) =
            sqlx::query("SELECT allow_once,expires_at FROM coding_approvals WHERE request_id=?")
                .bind(prompt)
                .fetch_optional(&mut *db)
                .await?
    {
        let decision: serde_json::Value =
            serde_json::from_slice(input.canonical.as_slice()).map_err(|_| Error::Invalid)?;
        if row
            .try_get::<Option<i64>, _>("expires_at")?
            .is_some_and(|end| now >= end)
        {
            return Err(Error::Conflict);
        }
        if !row.try_get::<bool, _>("allow_once")? && decision["payload"]["decision"] != "deny" {
            return Err(Error::Forbidden);
        }
    }
    let (revision,seq):(i64,i64)=sqlx::query_as(
        "UPDATE sessions SET revision=revision+1,last_seq=last_seq+1
         WHERE session_id=? AND revision=? AND revision<9007199254740991 AND last_seq<9007199254740991
         RETURNING revision,last_seq").bind(&id).bind(input.expected_revision).fetch_optional(&mut *db).await?.ok_or(Error::Conflict)?;
    let digest = Sha256::digest(input.canonical.as_slice());
    let command:String=sqlx::query_scalar("INSERT INTO commands(command_id,server_id,user_id,session_id,request_id,
        device_id,device_bound,client,login_id,binding_id,operation,digest,canonical,revision,turn_id,recorded_at)
        VALUES(lower(hex(randomblob(16))),?,?,?,?,?,0,?,?,?,?,?,?,?,?,?) RETURNING command_id")
        .bind(server).bind(&actor.user).bind(&id).bind(request).bind(actor.binding.device.as_slice())
        .bind(client(actor.binding)).bind(&actor.login_id).bind(binding).bind(&operation).bind(digest.as_slice())
        .bind(input.canonical.as_slice()).bind(revision).bind(&turn).bind(now).fetch_one(&mut *db).await?;
    one(sqlx::query(
        "UPDATE interaction_requests SET state='accepted',response_id=?,grant_revision=?
                     WHERE request_id=? AND state='pending'",
    )
    .bind(&command)
    .bind(grant)
    .bind(prompt)
    .execute(&mut *db)
    .await?
    .rows_affected())?;
    sqlx::query(
        "INSERT INTO events(session_id,seq,command_id,turn_id,recorded_at,kind,revision,payload)
        VALUES(?,?,?,?,?,?,?,json_object('revision',?,'promptId',?))",
    )
    .bind(id)
    .bind(seq)
    .bind(command)
    .bind(&turn)
    .bind(now)
    .bind(format!("{kind}.resolved"))
    .bind(revision)
    .bind(revision)
    .bind(prompt)
    .execute(db)
    .await?;
    Ok(Receipt {
        request_id: request.into(),
        operation,
        revision,
        turn_id: turn,
        state: "accepted".into(),
        attempt: None,
    })
}
