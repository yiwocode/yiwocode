//! One owner-only consistent read. A second read must agree after any
//! project file inspection. Do not join native events, tools or credentials.
use super::{Clock, Error, Failure, PasswordSession, ProjectResult, Store, preflight};
use crate::{
    application::login::handoff::{Coverage, Destination, History, Plan, Query},
    domain::{
        handoff::{Message, Mode},
        profiles::{Launch, Profile},
    },
    infrastructure::login::profiles,
};
use sqlx::{Connection, Row, SqliteConnection};

pub(super) async fn plan(
    store: &mut Store,
    actor: &PasswordSession,
    q: &Query,
    clock: &Clock,
) -> ProjectResult<Plan> {
    let context = preflight::Context::new(store);
    let mut tx = store.0.begin().await?;
    let plan = load(&mut tx, actor, q, clock, &context).await?;
    tx.commit()
        .await
        .map_err(|e| Failure::Commit(Box::new(e)))?;
    Ok(plan)
}

pub(in crate::infrastructure::login) async fn load(
    db: &mut SqliteConnection,
    actor: &PasswordSession,
    q: &Query,
    clock: &Clock,
    context: &preflight::Context,
) -> ProjectResult<Plan> {
    let (inputs, project) =
        preflight::load(db, actor, &q.inputs, clock, context, q.native.is_some()).await?;
    let session = q.inputs.session.encode();
    let row=sqlx::query("SELECT s.last_seq,b.model,b.namespace,
        (SELECT revision FROM session_access_versions WHERE session_id=s.session_id) AS shares,
        EXISTS(SELECT 1 FROM unresolved_handoffs u WHERE u.session_id=s.session_id)
        OR EXISTS(SELECT 1 FROM turns WHERE session_id=s.session_id AND state NOT IN ('completed','interrupted','failed','closed'))
        OR EXISTS(SELECT 1 FROM native_leases n WHERE n.namespace=b.namespace AND n.native_id=b.native_id AND n.holder IS NOT NULL)
        OR EXISTS(SELECT 1 FROM interaction_requests r JOIN commands c USING(command_id) WHERE c.session_id=s.session_id
        AND (r.state IN ('pending','accepted','attempting') OR (r.state='unknown' AND NOT EXISTS(
            SELECT 1 FROM dispatch_attempts a JOIN dispatch_resolutions d USING(attempt_id)
            WHERE a.command_id=r.command_id))))
        OR EXISTS(SELECT 1 FROM outbox o JOIN commands c USING(command_id) WHERE c.session_id=s.session_id
        AND (o.state IN ('claimed','attempting','dispatched') OR (o.state='unknown' AND NOT EXISTS(
            SELECT 1 FROM dispatch_attempts a JOIN dispatch_resolutions d USING(attempt_id)
            WHERE a.command_id=o.command_id)))) AS busy
        FROM sessions s JOIN active_bindings b USING(session_id) WHERE s.session_id=?")
        .bind(&session).fetch_optional(&mut *db).await?.ok_or(Error::Unsupported)?;
    if row.try_get::<bool, _>("busy")? {
        return Err(Error::Busy);
    }
    let through = row.try_get("last_seq")?;
    let source_model = row.try_get("model")?;
    let namespace: &str = row.try_get("namespace")?;
    let destination = if let Some(native) = &q.native {
        let (source, expected) =
            super::super::coding::binding(&inputs.target.profile).ok_or(Error::Unsupported)?;
        if namespace != expected || !source.handoff_targets().contains(&q.target.as_str()) {
            return Err(Error::Unsupported);
        }
        Destination {
            native: Some(native.clone()),
            source_model,
            profile: q.target.clone(),
            revision: native.revision,
            launch: Launch::default(),
        }
    } else if namespace != "mock-local" {
        return Err(Error::Unsupported);
    } else if q.target == "mock" {
        Destination {
            native: None,
            source_model,
            profile: q.target.clone(),
            revision: Profile::REVISION,
            launch: Launch::default(),
        }
    } else {
        let profile = profiles::list(db, project)
            .await?
            .into_iter()
            .find(|p| p.alias.id() == q.target)
            .ok_or(Error::Missing)?;
        Destination {
            native: None,
            source_model,
            profile: q.target.clone(),
            revision: profile.revision,
            launch: profile.launch,
        }
    };
    if destination.profile == inputs.target.profile
        && destination.revision == inputs.target.profile_revision
    {
        return Err(Error::Conflict);
    }
    let queue: Vec<String> = sqlx::query_scalar(
        "SELECT q.entry_id FROM queue_entries q JOIN outbox o USING(command_id)
        WHERE q.session_id=? AND o.state IN ('queued','blocked') ORDER BY q.position LIMIT 65",
    )
    .bind(&session)
    .fetch_all(&mut *db)
    .await?;
    if queue.len() > 64 {
        return Err(Error::Busy);
    }
    // Newest twenty for extraction. Full reads exactly the named items,
    // including older ones. Bound total text retained per request.
    let mut messages = Vec::new();
    let mut bytes = 0usize;
    let filters = match &q.mode {
        Mode::Empty | Mode::Summary(Some(_)) => Vec::new(),
        Mode::Summary(None) => vec![None],
        Mode::Full(ids) => ids.iter().map(Some).collect(),
    };
    for id in filters {
        let sql = if id.is_some() {
            "SELECT i.item_id,i.role,i.body FROM items i
            JOIN turns t ON t.session_id=i.session_id AND t.turn_id=i.turn_id AND t.command_id=i.command_id
            JOIN commands c ON c.command_id=i.command_id AND c.session_id=i.session_id
            WHERE i.session_id=? AND c.user_id=? AND i.complete=1 AND i.position<=? AND t.state='completed'
            AND i.item_id=? AND i.item_id=i.turn_id||'-'||i.role LIMIT 1"
        } else {
            "SELECT i.item_id,i.role,i.body FROM items i
            JOIN turns t ON t.session_id=i.session_id AND t.turn_id=i.turn_id AND t.command_id=i.command_id
            JOIN commands c ON c.command_id=i.command_id AND c.session_id=i.session_id
            WHERE i.session_id=? AND c.user_id=? AND i.complete=1 AND i.position<=? AND t.state='completed'
            AND i.item_id=i.turn_id||'-'||i.role ORDER BY i.position DESC LIMIT 20"
        };
        let query = sqlx::query(sql)
            .bind(&session)
            .bind(&actor.user)
            .bind(through);
        let query = if let Some(id) = id {
            query.bind(id)
        } else {
            query
        };
        let rows = query.fetch_all(&mut *db).await?;
        if id.is_some() && rows.len() != 1 {
            return Err(Error::Unsupported);
        }
        for row in rows {
            let text: String = row.try_get("body")?;
            bytes += text.len();
            if id.is_some() && bytes > destination.capacity() {
                return Err(Error::TransferTooLarge);
            }
            messages.push(Message {
                id: row.try_get("item_id")?,
                role: row.try_get("role")?,
                text,
            });
        }
    }
    Ok(Plan {
        inputs,
        history: History {
            destination,
            coverage: coverage(db, &session, &q.target, through).await?,
            share_revision: row.try_get("shares")?,
            through,
            queue,
            messages,
        },
    })
}

// A departure is a timeline coordinate, never permission to resume its
// native context. Match the profile across edits, within this session only.
async fn coverage(
    db: &mut SqliteConnection,
    session: &str,
    profile: &str,
    through: i64,
) -> ProjectResult<Coverage> {
    let previous: Option<i64> = sqlx::query_scalar(
        "SELECT a.through_seq FROM handoff_attempts a
        JOIN handoff_outcomes o USING(attempt_id)
        JOIN bindings b ON b.session_id=a.session_id AND b.binding_id=a.source_binding
        WHERE a.session_id=? AND b.profile_id=? AND o.state='completed'
        ORDER BY o.revision DESC LIMIT 1",
    )
    .bind(session)
    .bind(profile)
    .fetch_optional(&mut *db)
    .await?;
    let missing = if let Some(start) = previous {
        // turn.accepted covers direct and promoted queue entries exactly once.
        // Bound the manifest without silently shortening the interval.
        let ids: Vec<String> = sqlx::query_scalar(
            "SELECT turn_id FROM events
            WHERE session_id=? AND seq>? AND seq<=? AND kind='turn.accepted'
            ORDER BY seq LIMIT 4097",
        )
        .bind(session)
        .bind(start)
        .bind(through)
        .fetch_all(db)
        .await?;
        if ids.len() > 4096 {
            return Err(Error::TransferTooLarge);
        }
        ids
    } else {
        Vec::new()
    };
    Ok(Coverage { previous, missing })
}
