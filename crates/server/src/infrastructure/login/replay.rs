//! Read only within the transaction that authorized the session and pinned
//! its revision and high sequence. Project origin groups independently.

pub(super) mod display;
#[cfg(test)]
mod tools;
use crate::application::login::{
    Failure,
    projects::{Error, ProjectResult},
    replay::{
        Active, Activity, Data, EPOCH, Event, EventBody, Execution, Item, Origin, Page, Queued,
        Recovery,
    },
    sessions::Session,
};
use crate::domain::display::Kind;
use sha2::{Digest, Sha256};
use sqlx::{Row, SqliteConnection, sqlite::SqliteRow};

async fn responder(
    db: &mut SqliteConnection,
    session: &Session,
    user: &str,
) -> ProjectResult<Option<bool>> {
    Ok(sqlx::query_scalar(
        "SELECT approve FROM current_responders WHERE session_id=? AND target_id=?",
    )
    .bind(session.id.encode())
    .bind(user)
    .fetch_optional(db)
    .await?)
}

pub(crate) async fn read(
    db: &mut sqlx::Transaction<'_, sqlx::Sqlite>,
    server: String,
    session: Session,
    page: Option<Page>,
    user: &str,
    mut kinds: Vec<Kind>,
    now: i64,
) -> ProjectResult<Recovery> {
    match session
        .execution
        .as_ref()
        .map(|(profile, _, _)| profile.as_str())
    {
        Some(id) if id == "mock" || id.starts_with("mock-") => kinds.retain(|k| {
            matches!(
                k,
                Kind::Metric | Kind::Status | Kind::Progress | Kind::Widget
            )
        }),
        Some("pi" | "rpi") if session.shared_revision.is_none() => kinds.retain(|k| {
            matches!(
                k,
                Kind::Metric
                    | Kind::Thinking
                    | Kind::Status
                    | Kind::Widget
                    | Kind::Notification
                    | Kind::Badge
            )
        }),
        Some(id) if super::coding::namespace(id).is_some() => {
            kinds.retain(|k| matches!(k, Kind::Metric | Kind::Thinking))
        }
        _ => kinds.clear(),
    }
    if session.shared_revision.is_some() {
        kinds.retain(|kind| *kind == Kind::Status);
    }
    let high = session.last_seq;
    let control = if page.is_some() && !session.archived {
        responder(db, &session, user).await?
    } else {
        None
    };
    let data = if let Some(page) = page {
        if page.epoch != EPOCH
            || !(0..=high).contains(&page.after)
            || !(1..=100).contains(&page.limit)
        {
            return Err(Error::Cursor);
        }
        let rows=sqlx::query(
            "SELECT e.seq,e.recorded_at,e.kind,e.revision,coalesce(e.turn_id,c.turn_id) AS turn_id,e.item_id,
             CASE WHEN e.kind='turn.completed' THEN EXISTS(
                 SELECT 1 FROM active_bindings current WHERE current.session_id=e.session_id
                 AND current.binding_id=c.binding_id) END AS current_binding,
             coalesce(json_extract(e.payload,'$.unsupportedQuestion')=1,0) AS unsupported_question,
             coalesce(json_type(e.payload,'$.permissionDenied')='true',0) AS permission_denied,
             coalesce(json_type(e.payload,'$.rateLimited')='true',0) AS rate_limited,
             coalesce(json_type(e.payload,'$.contextOverflow')='true',0) AS context_overflow,
             json_extract(e.payload,'$.nativeUsage') AS native_usage,
             json_extract(e.payload,'$.mockOutput') AS output,json_extract(e.payload,'$.mockCumulative') AS cumulative,
             json_extract(e.payload,'$.text') AS content,json_extract(e.payload,'$.role') AS role,
             json_extract(e.payload,'$.name') AS name,json_extract(e.payload,'$.exitCode') AS exit_code,
             CASE WHEN e.kind='tool.completed' AND b.profile_id='claude'
                AND json_extract(e.payload,'$.notice')='modelRetry'
                AND json_remove(e.payload,'$.notice','$.revision')='{}' THEN 1 ELSE 0 END AS model_retry,
             json_extract(e.payload,'$.promptId') AS prompt_id,coalesce(json_extract(e.payload,'$.allowOnce'),1) AS allow_once,
             json_extract(e.payload,'$.agentId') AS agent_id,json_extract(e.payload,'$.state') AS agent_state,
             CASE WHEN e.kind IN ('turn.failed','turn.interrupted') THEN (
                SELECT start.request_id FROM turns t
                JOIN commands start ON start.command_id=t.command_id AND start.session_id=t.session_id
                WHERE t.session_id=e.session_id AND t.turn_id=e.turn_id AND start.turn_id=t.turn_id
                  AND t.state IN ('failed','interrupted') AND start.binding_id=c.binding_id
                  AND start.operation='turn.start' AND NOT EXISTS (
                      SELECT 1 FROM dispatch_attempts sent WHERE sent.command_id=t.command_id)
             ) END AS undispatched_request,
             c.request_id,c.client,c.user_id,b.binding_id,b.profile_id,b.profile_revision,original.operation,a.attempt_id,
             (SELECT m.turn_model FROM coding_command_models m WHERE m.command_id=c.command_id) AS turn_model
             FROM (
                SELECT session_id,seq,command_id,recorded_at,kind,revision,turn_id,item_id,payload FROM retained_events
                WHERE session_id=?1 AND seq>?2 AND seq<=?3
                UNION ALL
                SELECT session_id,seq,command_id,recorded_at,kind,revision,NULL,NULL,'{}' FROM queue_events
                WHERE session_id=?1 AND seq>?2 AND seq<=?3
             ) e JOIN commands c ON c.command_id=e.command_id AND c.session_id=e.session_id
             JOIN bindings b ON b.binding_id=c.binding_id AND b.session_id=e.session_id
             LEFT JOIN dispatch_resolutions r ON r.command_id=c.command_id
             LEFT JOIN dispatch_attempts a ON a.command_id=c.command_id OR a.attempt_id=r.attempt_id
             LEFT JOIN commands original ON original.command_id=a.command_id AND original.session_id=c.session_id
             ORDER BY e.seq LIMIT ?4")
            .bind(session.id.encode()).bind(page.after).bind(high).bind(page.limit)
            .fetch_all(&mut **db).await?;
        if rows.len() as i64 != (high - page.after).min(i64::from(page.limit)) {
            return Err(Error::Cursor);
        }
        let mut items = Vec::with_capacity(rows.len());
        for row in &rows {
            let seq = row.try_get("seq")?;
            if seq != page.after + items.len() as i64 + 1 {
                return Err(Error::Cursor);
            }
            items.push(Event {
                seq,
                timestamp: row.try_get("recorded_at")?,
                body: body(&session, row, control, kinds.contains(&Kind::Metric))?,
            });
        }
        Data::Events {
            after: page.after,
            items,
        }
    } else {
        snapshot(db, &session, user, now).await?
    };
    // A quick revoke followed by a regrant must not revive an old socket.
    // Display also expires across archive/reopen, native resume and loss
    // of execution scope. Keep the durable replay cursor rules separate.
    let (revoked_at, owner_access_loss, last_transition): (i64, i64, i64) = sqlx::query_as(
        "SELECT coalesce(max(a.acl_revision) FILTER (WHERE a.action='project.revoke'),0),
         coalesce(max(a.acl_revision),0),
         (SELECT coalesce(max(revision),0) FROM session_transitions WHERE session_id=?1)
         FROM sessions s
         JOIN workspaces w ON w.workspace_id=s.workspace_id
         JOIN membership_audit a ON a.project_id=w.project_id AND a.target_id=s.owner_id
         WHERE s.session_id=?1 AND (a.action='project.revoke' OR a.scope IN ('view','gitWrite') OR (w.is_default=0 AND a.scope='execute'))",
    )
    .bind(session.id.encode())
    .fetch_one(&mut **db)
    .await?;
    let mut result = Recovery {
        controller: control.is_some(),
        revision: session.revision,
        kinds,
        display: None,
        last_transition,
        owner_access_loss,
        // A new session grant has a different revision even if both
        // project memberships stayed in place during revoke and regrant.
        revoked_at: session.shared_revision.unwrap_or(revoked_at),
        server,
        session: session.id,
        high,
        data,
    };
    if !result.kinds.is_empty() {
        display::prepare(db, &mut result, user, now).await?;
    }
    Ok(result)
}

pub(super) fn execution(session: &Session, row: &SqliteRow) -> ProjectResult<Option<Execution>> {
    if session.shared_revision.is_some() {
        return Ok(None);
    }
    // These rows join the original command to its immutable binding in
    // this same session. Preserve the historical provider after a switch.
    if let Some((current, _, _)) = &session.execution
        && matches!(current.as_str(), "rpi" | "claude")
    {
        let profile: &str = row.try_get("profile_id")?;
        if matches!(profile, "rpi" | "claude") {
            return Ok(Some(Execution {
                binding: row.try_get("binding_id")?,
                provider: if profile == "rpi" { "rpi" } else { "claude" },
                profile: profile.into(),
                revision: row.try_get("profile_revision")?,
            }));
        }
    }
    if let Some((current, _, _)) = &session.execution
        && (current == "mock" || current.starts_with("mock-"))
    {
        let profile: &str = row.try_get("profile_id")?;
        if profile == "mock" || profile.starts_with("mock-") {
            return Ok(Some(Execution {
                binding: row.try_get("binding_id")?,
                provider: "mock",
                profile: profile.into(),
                revision: row.try_get("profile_revision")?,
            }));
        }
    }
    binding_summary(session, row)
}

// Shared timelines can identify their current binding without exposing
// execution attribution, tool output or dispatch attempts.
fn binding_summary(session: &Session, row: &SqliteRow) -> ProjectResult<Option<Execution>> {
    let Some((profile, revision, _)) = &session.execution else {
        return Ok(None);
    };
    if profile != row.try_get::<&str, _>("profile_id")?
        || *revision != row.try_get::<i64, _>("profile_revision")?
    {
        return Ok(None);
    }
    let provider = match profile.as_str() {
        "acp" => "acp",
        "pi" => "pi",
        "agy" => "agy",
        "grok" => "grok",
        "claude" => "claude",
        "codex" | "codex-1" | "codex-2" => "codex",
        "mock" => "mock",
        id if id.starts_with("mock-") => "mock",
        "rpi" | "rpi-test" | "rpi-probe" | "rpi-history" => "rpi",
        _ => return Ok(None),
    };
    Ok(Some(Execution {
        binding: row.try_get("binding_id")?,
        provider,
        profile: profile.clone(),
        revision: *revision,
    }))
}

fn origin(session: &Session, row: &SqliteRow) -> ProjectResult<Origin> {
    let user: &str = row.try_get("user_id")?;
    let actor = Sha256::new()
        .chain_update(session.id.encode())
        .chain_update(user)
        .finalize();
    let execution = execution(session, row)?;
    // Only expose the accepted target alongside authorized execution details.
    // The active binding names the usual model, not a per-turn selection.
    let turn_model: Option<String> = if execution
        .as_ref()
        .is_some_and(|e| matches!(e.provider, "pi" | "rpi" | "codex"))
    {
        row.try_get("turn_model")?
    } else {
        None
    };
    if turn_model.as_deref().is_some_and(|id| {
        if execution.as_ref().is_some_and(|e| e.provider == "codex") {
            !yiwocode_protocol::native::model_id(id)
        } else {
            yiwocode_protocol::native::provider_model(id).is_none()
        }
    }) {
        return Err(Failure::InvalidState.into());
    }
    Ok(Origin {
        turn_model,
        actor: format!(
            "{:032x}",
            u128::from_be_bytes(actor[..16].try_into().map_err(|_| Failure::InvalidState)?)
        ),
        client: row.try_get("client")?,
        execution,
    })
}

fn body(
    session: &Session,
    row: &SqliteRow,
    control: Option<bool>,
    metrics: bool,
) -> ProjectResult<Option<EventBody>> {
    let kind: &str = row.try_get("kind")?;
    let mut activity = None;
    let mut dispatch = None;
    let mut item = None;
    let mut text = None;
    let mut role = None;
    match kind {
        "approval.requested"
        | "input.requested"
        | "approval.resolved"
        | "input.resolved"
        | "approval.expired"
        | "input.expired"
        | "approval.invalidated"
        | "input.invalidated" => {
            if control.is_none() || (kind.starts_with("approval.") && control != Some(true)) {
                return Ok(None);
            }
            activity = Some(Activity::Interaction(
                row.try_get("prompt_id")?,
                row.try_get("allow_once")?,
            ));
        }
        "session.updated" | "queue.added" | "queue.updated" | "queue.claimed"
        | "queue.cancelled" | "queue.blocked" | "queue.dispatched" => {
            if execution(session, row)?.is_none() {
                return Ok(None);
            }
        }
        "dispatch.unknown" | "dispatch.resolved" => {
            if execution(session, row)?.is_none() {
                return Ok(None);
            }
            if kind == "dispatch.unknown"
                && row.try_get::<bool, _>("rate_limited")?
                && execution(session, row)?.is_some_and(|e| e.provider == "grok")
            {
                activity = Some(Activity::RateLimited);
            }
            dispatch = Some((row.try_get("attempt_id")?, row.try_get("operation")?));
        }
        // The interrupt can have its own command. Only the original start's
        // immutable attempt record determines whether it reached dispatch.
        "turn.failed" | "turn.interrupted" => {
            if execution(session, row)?
                .is_some_and(|e| super::coding::namespace(&e.profile).is_some())
                && let Some(start_request) =
                    row.try_get::<Option<String>, _>("undispatched_request")?
                && (kind == "turn.interrupted"
                    || start_request == row.try_get::<&str, _>("request_id")?)
            {
                activity = Some(Activity::NotDispatched { start_request });
            }
        }
        "turn.cancelling" => {
            if control.is_some()
                && row.try_get::<bool, _>("unsupported_question")?
                && execution(session, row)?
                    .is_some_and(|e| matches!(e.provider, "codex" | "claude" | "pi"))
            {
                activity = Some(Activity::UnsupportedQuestion);
            }
        }
        "turn.accepted" | "turn.started" | "turn.completed" => {}
        "tool.started" | "tool.delta" | "tool.completed" | "tool.failed" | "agent.spawned"
        | "agent.completed" => {
            if execution(session, row)?.is_none() {
                return Ok(None);
            }
            if kind.starts_with("tool.") {
                item = Some(row.try_get("item_id")?);
            }
            match kind {
                "tool.started" => activity = Some(Activity::ToolName(row.try_get("name")?)),
                "tool.delta" => text = Some(row.try_get("content")?),
                "tool.completed" if row.try_get::<bool, _>("model_retry")? => {
                    activity = Some(Activity::ModelRetry)
                }
                "tool.completed" => {
                    activity = row
                        .try_get::<Option<i32>, _>("exit_code")?
                        .map(Activity::Exit)
                }
                "tool.failed" => {}
                _ => {
                    activity = Some(Activity::Child {
                        id: row.try_get("agent_id")?,
                        state: row.try_get("agent_state")?,
                    })
                }
            }
        }
        "message.started" | "message.delta" | "message.completed" => {
            item = Some(row.try_get("item_id")?);
            if kind == "message.delta" {
                text = Some(row.try_get("content")?);
            }
            if kind == "message.started" {
                let value: &str = row.try_get("role")?;
                if !matches!(value, "assistant" | "user") {
                    return Err(Failure::InvalidState.into());
                }
                role = Some(value.into());
            }
        }
        _ => return Ok(None),
    }
    if kind == "turn.failed"
        && activity.is_none()
        && execution(session, row)?.is_some_and(|e| matches!(e.provider, "pi" | "rpi" | "codex"))
    {
        if row.try_get::<bool, _>("rate_limited")? {
            activity = Some(Activity::RateLimited);
        } else if row.try_get::<bool, _>("context_overflow")? {
            activity = Some(Activity::ContextOverflow);
        }
    }
    if matches!(kind, "turn.completed" | "turn.failed" | "turn.interrupted")
        && activity.is_none()
        && execution(session, row)?.is_some_and(|e| {
            matches!(e.provider, "acp" | "agy" | "grok")
                || (matches!(e.provider, "pi" | "rpi" | "codex") && kind == "turn.failed")
        })
        && row.try_get::<bool, _>("permission_denied")?
    {
        activity = Some(Activity::PermissionDenied);
    }
    Ok(Some(EventBody {
        usage: if metrics
            && kind == "turn.completed"
            && let Some(execution) = execution(session, row)?
            && (execution.provider == "mock"
                || (super::coding::namespace(&execution.profile).is_some()
                    && row.try_get::<bool, _>("current_binding")?))
        {
            display::totals(row, execution.provider)?
        } else {
            None
        },
        activity,
        dispatch,
        kind: kind.into(),
        request: row.try_get("request_id")?,
        turn: row.try_get("turn_id")?,
        revision: row.try_get("revision")?,
        origin: origin(session, row)?,
        item,
        text,
        role,
    }))
}

async fn snapshot(
    db: &mut SqliteConnection,
    session: &Session,
    user: &str,
    now: i64,
) -> ProjectResult<Data> {
    let row = sqlx::query(
        "SELECT b.binding_id,b.profile_id,b.profile_revision,t.turn_id,t.state,c.client,c.user_id,c.operation,a.attempt_id,o.state AS dispatch_state,
        EXISTS(SELECT 1 FROM native_queue_turns q WHERE q.session_id=b.session_id AND q.binding_id=b.binding_id AND q.turn_id=t.turn_id) AS queue_allowed,
        (SELECT m.turn_model FROM coding_command_models m WHERE m.command_id=c.command_id) AS turn_model,
        CASE WHEN t.state='running' AND o.state='attempting' AND (
           SELECT count(*) FROM commands child WHERE child.session_id=c.session_id AND child.turn_id=c.turn_id
           AND child.operation IN ('turn.follow_up','turn.steer')) < CASE WHEN b.namespace IN ('pi-native','rpi-native') THEN 64 ELSE 1 END
        THEN (SELECT coalesce(json_extract(e.payload,'$.steer')=1,0) FROM events e
              WHERE e.session_id=c.session_id AND e.turn_id=c.turn_id AND e.command_id=c.command_id
              AND e.kind='turn.started' AND json_extract(e.payload,'$.correlated')=1 ORDER BY e.seq DESC LIMIT 1)
        END AS live
         FROM active_bindings b LEFT JOIN turns t ON t.session_id=b.session_id
         AND t.state NOT IN ('completed','interrupted','failed','closed')
         LEFT JOIN commands c ON c.command_id=t.command_id AND c.binding_id=b.binding_id
         LEFT JOIN dispatch_attempts a ON a.command_id=c.command_id
         LEFT JOIN outbox o ON o.command_id=c.command_id
         WHERE b.session_id=?",
    )
    .bind(session.id.encode())
    .fetch_one(&mut *db)
    .await?;
    let active = if let Some(turn) = row.try_get::<Option<String>, _>("turn_id")? {
        let live = row.try_get::<Option<bool>, _>("live")?;
        Some(Box::new(Active {
            queue_allowed: session.shared_revision.is_none() && row.try_get("queue_allowed")?,
            follow_up: session.shared_revision.is_none() && live.is_some(),
            steer: session.shared_revision.is_none() && live == Some(true),
            attempt: if session.shared_revision.is_none() {
                super::dispatch::projection(&row)?
            } else {
                None
            },
            turn,
            state: row.try_get("state")?,
            origin: origin(session, &row)?,
        }))
    } else {
        None
    };
    let binding = binding_summary(session, &row)?.ok_or(Error::Forbidden)?;
    let mut open = Vec::new();
    let mut recent = Vec::new();
    for complete in [false, true] {
        let rows=sqlx::query("SELECT i.item_id,i.turn_id,i.role,i.body,c.client,c.user_id,
            b.binding_id,b.profile_id,b.profile_revision,
            (SELECT m.turn_model FROM coding_command_models m WHERE m.command_id=c.command_id) AS turn_model
            FROM items i JOIN commands c ON c.command_id=i.command_id AND c.session_id=i.session_id
            JOIN bindings b ON b.binding_id=c.binding_id AND b.session_id=i.session_id
            WHERE i.session_id=? AND i.complete=? AND i.position<=? ORDER BY i.position DESC LIMIT ?")
            .bind(session.id.encode()).bind(complete).bind(session.last_seq).bind(if complete{20}else{17})
            .fetch_all(&mut *db).await?;
        if !complete && rows.len() > 16 {
            return Err(Failure::Busy.into());
        }
        let target = if complete { &mut recent } else { &mut open };
        for row in rows.iter().rev() {
            target.push(Item {
                turn: row.try_get("turn_id")?,
                id: row.try_get("item_id")?,
                role: row.try_get("role")?,
                text: row.try_get("body")?,
                origin: Some(origin(session, row)?),
            });
        }
    }
    if binding.profile == "rpi-history"
        || (matches!(binding.profile.as_str(), "rpi" | "claude")
            && sqlx::query_scalar::<_, bool>(
                "SELECT EXISTS(SELECT 1 FROM history_imports WHERE session_id=?)",
            )
            .bind(session.id.encode())
            .fetch_one(&mut *db)
            .await?)
    {
        let mut older = super::imports::recent(db, session.id).await?;
        older.append(&mut recent);
        older.drain(..older.len().saturating_sub(20));
        recent = older;
    }
    let mut queue = Vec::new();
    if session.shared_revision.is_none() {
        let entries=sqlx::query("SELECT q.entry_id,c.binding_id,c.user_id,c.client,c.revision,b.profile_id,b.profile_revision,o.state,
             (SELECT m.turn_model FROM coding_command_models m WHERE m.command_id=c.command_id) AS turn_model,
             CASE WHEN b.namespace IN ('rpi-native','codex-native','claude-native','pi-native','grok-native','agy-native','acp-native') AND c.binding_id=? AND c.user_id=? THEN c.canonical END AS message
             FROM queue_entries q JOIN commands c USING(session_id,command_id)
             JOIN bindings b ON b.session_id=q.session_id AND b.binding_id=c.binding_id
             JOIN outbox o USING(command_id)
             WHERE q.session_id=? AND (o.state IN ('queued','claimed','blocked','attempting')
                OR (o.state='unknown' AND EXISTS(SELECT 1 FROM turns t WHERE t.command_id=c.command_id AND t.state='unknown')))
             ORDER BY q.position LIMIT 65")
            .bind(&binding.binding).bind(user).bind(session.id.encode()).fetch_all(&mut *db).await?;
        if entries.len() > 64 {
            return Err(Failure::Busy.into());
        }
        for row in entries {
            queue.push(Queued {
                text: row
                    .try_get::<Option<&[u8]>, _>("message")?
                    .map(super::dispatch::command_text)
                    .transpose()?,
                entry: row.try_get("entry_id")?,
                binding: row.try_get("binding_id")?,
                revision: row.try_get("revision")?,
                state: row.try_get("state")?,
                origin: origin(session, &row)?,
            });
        }
    }
    let mut prompts = Vec::new();
    if active
        .as_ref()
        .is_some_and(|t| matches!(t.state.as_str(), "waiting_approval" | "waiting_input"))
        && let Some(approve) = responder(db, session, user).await?
    {
        for row in sqlx::query("SELECT request_id,turn_id,kind,coalesce(ca.detail,ci.detail) AS detail,ci.question_count, i.format,
            coalesce(allow_once,1) AS allow_once FROM live_requests l
            LEFT JOIN coding_approvals ca USING(request_id) LEFT JOIN coding_inputs ci USING(request_id) LEFT JOIN input_formats i USING(request_id)
            WHERE session_id=? AND (kind='input' OR ?) AND (ca.expires_at IS NULL OR ca.expires_at>?)
            AND (ci.expires_at IS NULL OR ci.expires_at>?)
            AND NOT EXISTS(SELECT 1 FROM approval_deadlines d JOIN interaction_requests a USING(command_id)
            WHERE d.command_id=l.command_id AND a.kind='approval' AND a.state IN ('pending','accepted')
            AND d.expires_at<=?)").bind(session.id.encode()).bind(approve).bind(now).bind(now).bind(now).fetch_all(&mut *db).await?{
            let reply_format = row.try_get::<Option<&str>,_>("format")?.map(serde_json::from_str).transpose().map_err(|_|crate::application::login::Failure::InvalidState)?;
            prompts.push(crate::application::login::replay::Prompt{reply_format,question_count:row.try_get("question_count")?,detail:row.try_get("detail")?,allow:row.try_get("allow_once")?,id:row.try_get("request_id")?,turn:row.try_get("turn_id")?,approval:row.try_get::<&str,_>("kind")?=="approval"});
        }
    }
    let mut follow_ups = Vec::new();
    if let Some(turn) = active.as_ref()
        && session.shared_revision.is_none()
    {
        let rows=sqlx::query("SELECT c.operation,c.turn_id,c.binding_id,a.attempt_id,o.state AS dispatch_state
            FROM commands c JOIN dispatch_attempts a USING(command_id) JOIN outbox o USING(command_id)
            LEFT JOIN dispatch_resolutions r ON r.attempt_id=a.attempt_id
            WHERE c.session_id=? AND c.turn_id=? AND c.operation IN ('turn.follow_up','turn.steer') AND r.command_id IS NULL
            ORDER BY c.revision")
            .bind(session.id.encode()).bind(&turn.turn).fetch_all(&mut *db).await?;
        for row in rows {
            if let Some(attempt) = super::dispatch::projection(&row)? {
                follow_ups.push(attempt);
            }
        }
    }
    use crate::application::login::replay::{Handoff, HoldState};
    let handoff = if session.shared_revision.is_some() {
        None
    } else if let Some((target, mode, expiry)) = sqlx::query_as(
        "SELECT target_profile,mode,expires_at FROM handoff_holds WHERE session_id=?",
    )
    .bind(session.id.encode())
    .fetch_optional(&mut *db)
    .await?
    {
        Some(Handoff {
            target,
            mode,
            state: HoldState::Previewed(expiry),
        })
    } else {
        sqlx::query_as(
            "SELECT target_profile,mode,attempt_id FROM unresolved_handoffs WHERE session_id=?",
        )
        .bind(session.id.encode())
        .fetch_optional(&mut *db)
        .await?
        .map(|(target, mode, id)| Handoff {
            target,
            mode,
            state: HoldState::Unknown(id),
        })
    };
    let coding = if super::coding::namespace(&binding.profile).is_some()
        && session.shared_revision.is_none()
    {
        let (root,model,effort)=sqlx::query_as("SELECT CASE WHEN w.is_default=1 THEN p.root ELSE 'yiwo-'||w.workspace_id END,coalesce(cs.selected_model,o.model),coalesce(cs.selected_effort,o.effort) FROM active_coding o JOIN coding_services cs USING(session_id) JOIN workspaces w USING(workspace_id)
            JOIN projects p USING(project_id) WHERE o.session_id=? AND o.owner_id=?")
            .bind(session.id.encode()).bind(user).fetch_one(&mut *db).await?;
        Some(Box::new(crate::application::login::replay::CodingTarget {
            host: crate::infrastructure::roots::inputs::setup::hostname()
                .map_err(Error::Worktree)?,
            root,
            model,
            effort,
        }))
    } else {
        None
    };
    Ok(Data::Snapshot {
        coding,
        handoff: handoff.map(Box::new),
        follow_ups,
        prompts,
        queue,
        archived: session.archived,
        shared: session.shared_revision.is_some(),
        revision: session.revision,
        binding,
        active,
        open,
        recent,
    })
}
