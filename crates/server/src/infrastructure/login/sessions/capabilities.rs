//! Reauthorize the owner and resolve the actual checkout on both sides of
//! host inspection. Never return raw host or login data to the client.
use super::super::{locations, writers};
use super::{Clock, Error, Failure, PasswordSession, ProjectResult, SessionId, Store};
use crate::{
    application::login::capabilities::{Details, Plan, Scope},
    domain::native::Provider,
    infrastructure::roots::inputs::setup::SetupHost,
};
use sha2::{Digest, Sha256};
use sqlx::{Connection, Row};
use std::sync::Arc;

pub(super) async fn plan(
    store: &mut Store,
    actor: &PasswordSession,
    session: SessionId,
    clock: &Clock,
) -> ProjectResult<Plan> {
    let exposure = store.exposure();
    let parent = store.2.as_ref().ok_or(Error::Missing)?;
    let mut tx = store.0.begin().await?;
    let server = writers::authorize(&mut tx, actor, session, clock, exposure, store.3).await?;
    let row=sqlx::query(
        "SELECT s.workspace_id,s.revision,b.native_id,b.binding_id,
        b.since_revision>1 OR (b.namespace='claude-native' AND EXISTS(SELECT 1 FROM history_imports i WHERE i.session_id=s.session_id)) OR EXISTS(SELECT 1 FROM claude_forks f WHERE f.session_id=s.session_id AND f.cleared=1) OR EXISTS(SELECT 1 FROM commands prior JOIN dispatch_attempts a USING(command_id)
          WHERE prior.binding_id=b.binding_id AND prior.operation IN ('turn.start','queue.add','queue.update')) AS resume,b.profile_id,b.profile_revision,cs.selected_model IS NOT NULL AS session_choice,cs.service_revision AS service_revision,coalesce(cs.selected_model,b.model) AS model,b.namespace,coalesce(cs.selected_effort,x.effort) AS effort,
        b.since_revision=1 AND EXISTS(SELECT 1 FROM history_imports h WHERE h.session_id=s.session_id) AS imported, coalesce(t.state,'idle') AS state,coalesce(n.generation,0) AS lease,
        (EXISTS(SELECT 1 FROM handoff_holds h WHERE h.session_id=s.session_id) OR EXISTS(SELECT 1 FROM unresolved_handoffs h WHERE h.session_id=s.session_id)
         OR (b.namespace='grok-native' AND t.state IS NULL AND n.generation IS NOT NULL AND NOT EXISTS(
             SELECT 1 FROM commands c JOIN dispatch_attempts a ON a.command_id=c.command_id
             JOIN grok_history h ON h.command_id=c.command_id
             WHERE c.binding_id=b.binding_id AND a.generation=n.generation))) AS held,
        coalesce((SELECT max(acl_revision) FROM membership_audit WHERE project_id=w.project_id),1) AS acl,
        CASE WHEN t.state='running' AND o.state='attempting' AND (
              SELECT count(*) FROM commands child WHERE child.session_id=t.session_id AND child.turn_id=t.turn_id
              AND child.operation IN ('turn.follow_up','turn.steer')) < CASE WHEN b.namespace IN ('pi-native','rpi-native') THEN 64 ELSE 1 END
        THEN (SELECT coalesce(json_extract(e.payload,'$.steer')=1,0) FROM events e
              WHERE e.session_id=t.session_id AND e.turn_id=t.turn_id AND e.command_id=t.command_id
              AND e.kind='turn.started' AND json_extract(e.payload,'$.correlated')=1 ORDER BY e.seq DESC LIMIT 1)
        END AS live
        FROM sessions s JOIN active_bindings b USING(session_id) JOIN coding_services cs USING(session_id)
        JOIN workspaces w ON w.workspace_id=s.workspace_id
        JOIN active_coding x ON x.session_id=s.session_id AND x.owner_id=s.owner_id AND x.workspace_id=s.workspace_id
         AND x.profile_id=b.profile_id AND x.profile_revision=b.profile_revision AND x.model=b.model
        LEFT JOIN native_leases n ON n.namespace=b.namespace AND n.native_id=b.native_id
        LEFT JOIN turns t ON t.session_id=s.session_id AND t.state NOT IN ('completed','interrupted','failed','closed')
        LEFT JOIN outbox o ON o.command_id=t.command_id
        WHERE s.session_id=? AND NOT EXISTS(SELECT 1 FROM archived_sessions WHERE session_id=s.session_id)")
        .bind(session.encode()).fetch_optional(&mut *tx).await?.ok_or(Error::Conflict)?;
    let location = locations::resolve(&mut tx, parent, row.try_get("workspace_id")?).await?;
    location.verify_checkout().map_err(Error::Worktree)?;
    let directory = parent
        .coding_path(&location.root, &location.identity)
        .map_err(Error::Worktree)?;
    let provider = match row.try_get::<&str, _>("namespace")? {
        "pi-native" => Provider::Pi,
        "rpi-native" => Provider::Rpi,
        "codex-native" => Provider::Codex,
        "claude-native" => Provider::Claude,
        "grok-native" => Provider::Grok,
        "agy-native" => Provider::Agy,
        "acp-native" => Provider::Acp,
        _ => return Err(Error::Unsupported),
    };
    let mut stamp = Sha256::new();
    for field in [
        server.as_str(),
        actor.user.as_str(),
        location.identity.as_str(),
        row.try_get("profile_id")?,
        row.try_get("model")?,
        row.try_get("effort")?,
        row.try_get("workspace_id")?,
        row.try_get("binding_id")?,
    ] {
        stamp.update((field.len() as u64).to_be_bytes());
        stamp.update(field.as_bytes());
    }
    stamp.update(actor.binding.device);
    stamp.update(&actor.login_id);
    stamp.update([actor.binding.client as u8]);
    stamp.update(row.try_get::<i64, _>("profile_revision")?.to_be_bytes());
    stamp.update(row.try_get::<i64, _>("lease")?.to_be_bytes());
    stamp.update(actor.version.to_be_bytes());
    stamp.update(row.try_get::<i64, _>("acl")?.to_be_bytes());
    stamp.update(row.try_get::<i64, _>("revision")?.to_be_bytes());
    let live = row.try_get::<Option<bool>, _>("live")?;
    // Match replay's live request, current responder, lease and deadline.
    // A deny-only tool must never grant the allow-once action.
    let request: Option<(String, bool, Option<String>)> = if matches!(
        row.try_get::<&str, _>("state")?,
        "waiting_input" | "waiting_approval"
    ) {
        let now = clock()?;
        sqlx::query_as("SELECT l.kind,coalesce(ca.allow_once,1),
              CASE WHEN l.kind='input' THEN coalesce(json_extract(f.format,'$.kind'),'text') END
              FROM live_requests l JOIN current_responders r ON r.session_id=l.session_id AND r.target_id=?
              LEFT JOIN coding_approvals ca ON ca.request_id=l.request_id
              LEFT JOIN coding_inputs ci ON ci.request_id=l.request_id
              LEFT JOIN input_formats f ON f.request_id=l.request_id
              WHERE l.session_id=? AND (l.kind='input' OR r.approve)
              AND (ca.expires_at IS NULL OR ca.expires_at>?) AND (ci.expires_at IS NULL OR ci.expires_at>?)
              AND NOT EXISTS(SELECT 1 FROM approval_deadlines d JOIN interaction_requests a USING(command_id)
              WHERE d.command_id=l.command_id AND a.kind='approval' AND a.state IN ('pending','accepted') AND d.expires_at<=?)")
            .bind(&actor.user).bind(session.encode()).bind(now).bind(now).bind(now).fetch_optional(&mut *tx).await?
    } else {
        None
    };
    let (observed_mcp, pending_mcp) = if provider == Provider::Rpi {
        let native: &str = row.try_get("native_id")?;
        let generation = row.try_get("lease")?;
        store
            .4
            .active
            .iter()
            .find_map(|r| r.observed_mcp(session, native, generation))
            .or_else(|| {
                store
                    .4
                    .recent_mcp
                    .iter()
                    .find(|(id, name, n, _)| *id == session && name == native && *n == generation)
                    .map(|(_, _, _, items)| (items.clone(), false))
            })
            .unwrap_or_default()
    } else {
        Default::default()
    };
    let pending_codex = if provider == Provider::Codex && request.is_some() {
        let native: &str = row.try_get("native_id")?;
        let generation = row.try_get("lease")?;
        store
            .4
            .active
            .iter()
            .find_map(|r| r.pending_codex(session, native, generation))
    } else {
        None
    };
    let agy_tools = if provider == Provider::Agy && cfg!(any(target_os = "linux", windows)) {
        let native: &str = row.try_get("native_id")?;
        let generation = row.try_get("lease")?;
        Some(
            store
                .4
                .active
                .iter()
                .find_map(|r| r.agy_tools(session, native, generation))
                .unwrap_or_default(),
        )
    } else {
        None
    };
    let resume = row.try_get("resume")?;
    let fork = if provider == Provider::Claude {
        super::super::coding::forks::pending(&mut tx, session, resume).await?
    } else {
        None
    };
    let custody = if provider == Provider::Claude {
        super::super::imports::native::custody(
            &mut tx,
            parent,
            &directory,
            row.try_get("native_id")?,
        )
        .await?
    } else {
        None
    };
    let forkable = provider == Provider::Grok
        && sqlx::query_scalar::<_, bool>(
            "SELECT EXISTS(SELECT 1 FROM grok_fork_sources WHERE session_id=?)",
        )
        .bind(session.encode())
        .fetch_one(&mut *tx)
        .await?
        || provider == Provider::Codex
            && sqlx::query_scalar::<_, bool>(
                "SELECT EXISTS(SELECT 1 FROM codex_fork_sources WHERE session_id=?)",
            )
            .bind(session.encode())
            .fetch_one(&mut *tx)
            .await?
        || provider == Provider::Rpi && super::super::composer::rpi_saved(&mut tx, session).await?
        || provider == Provider::Pi
            && sqlx::query_scalar::<_, bool>(
                "SELECT EXISTS(SELECT 1 FROM pi_branch_sources WHERE session_id=?)",
            )
            .bind(session.encode())
            .fetch_one(&mut *tx)
            .await?
        || provider == Provider::Claude
            && sqlx::query_scalar::<_, bool>(
                "SELECT EXISTS(SELECT 1 FROM claude_fork_sources WHERE session_id=?)",
            )
            .bind(session.encode())
            .fetch_one(&mut *tx)
            .await?;
    let read_state = provider == Provider::Claude
        && super::super::coding::forks::verified_read(&mut tx, session)
            .await?
            .is_some();
    let rewind = provider == Provider::Claude
        && super::super::coding::forks::restore(&mut tx, session)
            .await?
            .is_some();
    let source = if matches!(provider, Provider::Pi | Provider::Rpi)
        && !row.try_get::<bool, _>("imported")?
        && row.try_get::<&str, _>("state")? == "idle"
    {
        super::super::composer::pi_branch_source(&mut tx, session, parent, directory.clone())
            .await?
    } else {
        None
    };
    if let Some((branch, _)) = &source {
        stamp.update(branch.history.as_bytes());
    }
    let pi_compactable = source.as_ref().is_some_and(|(_, allowed)| *allowed);
    let mut acp_observed = crate::domain::native::AcpObservations::default();
    let agreement = if provider == Provider::Acp {
        store
            .4
            .acp_connection(
                session,
                row.try_get("native_id")?,
                &directory,
                row.try_get("model")?,
            )
            .map(|(connection, probe, observed)| {
                acp_observed = observed;
                stamp.update(connection);
                stamp.update([
                    observed.tools.into(),
                    observed.thinking.into(),
                    observed.context.into(),
                ] as [u8; 3]);
                probe
            })
    } else {
        None
    };
    use super::super::coding::grok::{Parent, pending};
    let grok_parent = if provider == Provider::Grok && !resume {
        pending(&mut tx, row.try_get("binding_id")?).await?
    } else {
        Parent::None
    };
    stamp.update([u8::from(grok_parent == Parent::Stale)]);
    let last = if provider == Provider::Grok && forkable {
        sqlx::query_as::<_,(String,String,Option<String>)>(
         "SELECT h.request_id,h.digest,json_extract(e.payload,'$.nativeUsage.grok')
          FROM grok_fork_sources s JOIN grok_history h USING(command_id)
          LEFT JOIN events e ON e.session_id=s.session_id AND e.command_id=s.command_id AND e.kind='turn.completed'
          WHERE s.session_id=? AND s.binding_id=?")
            .bind(session.encode()).bind(row.try_get::<&str,_>("binding_id")?).fetch_optional(&mut *tx).await?
    } else {
        None
    };
    let observed_usage = if provider == Provider::Grok {
        counters(
            last.as_ref().and_then(|(_, _, usage)| usage.as_deref()),
            true,
        )
    } else if provider == Provider::Agy {
        let last = sqlx::query_scalar::<_, Option<String>>(
            "SELECT json_extract(e.payload,'$.nativeUsage.agy') FROM events e
             JOIN commands c ON e.command_id=c.command_id AND c.session_id=e.session_id
             WHERE e.session_id=? AND e.kind='turn.completed' AND c.binding_id=?
             ORDER BY e.seq DESC LIMIT 1",
        )
        .bind(session.encode())
        .bind(row.try_get::<&str, _>("binding_id")?)
        .fetch_optional(&mut *tx)
        .await?
        .flatten();
        counters(last.as_deref(), false)
    } else {
        vec![]
    };
    let scope = Scope {
        observed_usage,
        pi_compactable,
        grok_compactable: provider == Provider::Grok
            && forkable
            && super::super::composer::grok_compactable(&mut tx, session).await?,
        read_state,
        rewind,
        forkable,
        acp_observed,
        agy_tools,
        pending_codex,
        imported: row.try_get("imported")?,
        observed_mcp,
        pending_mcp,
        session,
        provider,
        binding: row.try_get("binding_id")?,
        profile: row.try_get("profile_id")?,
        session_choice: row.try_get("session_choice")?,
        profile_revision: row.try_get("profile_revision")?,
        service_revision: row.try_get("service_revision")?,
        generation: data_encoding::HEXLOWER.encode(&stamp.finalize()),
        model: row.try_get("model")?,
        effort: row.try_get("effort")?,
        revision: row.try_get("revision")?,
        state: row.try_get("state")?,
        held: row.try_get("held")?,
        resident: provider != Provider::Acp || agreement.is_some(),
        approval: request
            .as_ref()
            .filter(|(kind, _, _)| kind == "approval")
            .map(|(_, allow, _)| *allow),
        question: request.and_then(|(_, _, format)| format),
        correlated: live.is_some(),
        steer: live == Some(true),
    };
    tx.commit()
        .await
        .map_err(|e| Failure::Commit(Box::new(e)))?;
    use crate::application::login::capabilities::{Download, Exporter};
    let exporter = source.as_ref().filter(|_| !scope.held).map(|(branch, _)| {
        let branch = branch.clone();
        Box::new(move |format| -> Download {
            Box::pin(async move {
                if provider == Provider::Rpi {
                    use crate::infrastructure::rpi::live;
                    return live::branch::export(branch, format)
                        .await
                        .map_err(|e| match e {
                            live::Error::ExportSize => Error::TransferTooLarge,
                            other => super::super::coding::native_error(other),
                        });
                }
                use crate::infrastructure::pi::live;
                live::export(branch, format).await.map_err(|e| match e {
                    live::Error::ExportSize => Error::TransferTooLarge,
                    other => super::super::coding::native_error(other),
                })
            })
        }) as Exporter
    });
    let inspection = if provider == Provider::Grok {
        let idle = scope.state == "idle" && !scope.held;
        let native: String = row.try_get("native_id")?;
        let model = scope.model.clone();
        Some(Box::new(
            move |_| -> crate::application::login::capabilities::Inspection {
                Box::pin(async move {
                    use crate::domain::native::Status;
                    use crate::infrastructure::grok::live;
                    let mut probe = live::probe_binding(Some(&native)).await;
                    if !idle || probe.status != Status::Ready {
                        return (probe, Details::default());
                    }
                    let inspection = tokio::task::spawn_blocking(move || {
                        let origin = match grok_parent {
                            Parent::Stale => return None,
                            Parent::None => None,
                            Parent::Pinned { parent, digest } => Some((parent, digest)),
                        };
                        let (plan, agent_host) = live::inspect(
                            &directory,
                            &native,
                            origin,
                            last.as_ref().map(|(_, digest, _)| digest.as_str()),
                        )
                        .ok()?;
                        let context = last.and_then(|(request, digest, _)| {
                            live::context(&directory, &native, &model, &request, &digest).ok()
                        });
                        Some((plan, context, agent_host))
                    })
                    .await;
                    let Ok(Some((grok_plan, grok_context, grok_agent_host))) = inspection else {
                        probe.status = Status::Unavailable;
                        probe.models.clear();
                        return (probe, Details::default());
                    };
                    (
                        probe,
                        Details {
                            grok_plan,
                            grok_agent_host,
                            grok_context,
                            ..Default::default()
                        },
                    )
                })
            },
        ) as _)
    } else if provider == Provider::Agy {
        let revision = scope.profile_revision;
        let native: String = row.try_get("native_id")?;
        Some(Box::new(
            move |lookup| -> crate::application::login::capabilities::Inspection {
                Box::pin(async move {
                    let (probe, agy, flags) = crate::infrastructure::agy::live::probe_for(
                        Some((&server, &native, revision)),
                        lookup == yiwocode_protocol::native::listing::Lookup::Host,
                    )
                    .await;
                    (
                        probe,
                        Details {
                            agy,
                            agy_role: flags.role,
                            agy_schema: flags.schema,
                            agy_plan: flags.plan,
                            ..Default::default()
                        },
                    )
                })
            },
        ) as _)
    } else if provider == Provider::Acp {
        Some(Box::new(
            move |_| -> crate::application::login::capabilities::Inspection {
                Box::pin(async move {
                    let probe =
                        crate::infrastructure::acp::live::inspect_connection(agreement).await;
                    (probe, Details::default())
                })
            },
        ) as _)
    } else if provider == Provider::Claude && scope.state == "idle" && !scope.held {
        let native = row.try_get("native_id")?;
        let effort = scope.effort.clone();
        Some(Box::new(
            move |context| -> crate::application::login::capabilities::Inspection {
                Box::pin(async move {
                    let (probe, claude) = crate::infrastructure::claude::live::probe_session(
                        directory, native, effort, resume, fork, context, custody,
                    )
                    .await;
                    (
                        probe,
                        Details {
                            claude,
                            ..Default::default()
                        },
                    )
                })
            },
        ) as _)
    } else if provider == Provider::Rpi && !scope.held && !scope.imported && scope.state == "idle" {
        let branch = source.map(|(branch, _)| branch);
        Some(Box::new(
            move |_| -> crate::application::login::capabilities::Inspection {
                Box::pin(async move {
                    use crate::infrastructure::rpi::live;
                    let (probe, reading) =
                        tokio::join!(live::probe(), live::branch::inspect_session(branch));
                    (
                        probe,
                        Details {
                            pi: reading,
                            ..Default::default()
                        },
                    )
                })
            },
        ) as _)
    } else if provider == Provider::Pi && !scope.held {
        let model = scope.model.clone();
        let branch = source.map(|(branch, _)| branch);
        Some(Box::new(
            move |_| -> crate::application::login::capabilities::Inspection {
                Box::pin(async move {
                    let (probe, pi) =
                        crate::infrastructure::pi::live::probe_session(branch, Some(&model), None)
                            .await;
                    (
                        probe,
                        Details {
                            pi,
                            ..Default::default()
                        },
                    )
                })
            },
        ) as _)
    } else {
        None
    };
    Ok(Plan {
        exporter,
        inspection,
        scope,
        host: Arc::new(SetupHost(parent.clone())),
    })
}

fn counters(raw: Option<&str>, grok: bool) -> Vec<&'static str> {
    let Some(serde_json::Value::Object(totals)) = raw.and_then(|s| serde_json::from_str(s).ok())
    else {
        return vec![];
    };
    let mut features = vec![];
    for (field, key) in [
        ("input", "usage.input"),
        ("output", "usage.output"),
        ("cache_read", "usage.cacheRead"),
        ("cache_write", "usage.cacheWrite"),
        ("reasoning", "usage.thinking"),
        ("total", "usage.total"),
    ] {
        if field == "cache_write" && !grok {
            continue;
        }
        if totals
            .get(field)
            .and_then(|v| v.as_u64())
            .is_some_and(|n| n <= crate::domain::display::MAX)
        {
            features.push(key);
        }
    }
    if !features.is_empty() {
        features.push("usage");
    }
    features
}

#[test]
fn agy_zero_is_observed_but_absent_counters_are_unknown() {
    let agy_counters = |raw| counters(raw, false);
    assert!(agy_counters(None).is_empty());
    assert!(agy_counters(Some(r#"{"output":null,"total":-1}"#)).is_empty());
    assert_eq!(
        agy_counters(Some(
            r#"{"input":0,"output":1,"cache_read":0,"reasoning":2,"total":3}"#
        )),
        [
            "usage.input",
            "usage.output",
            "usage.cacheRead",
            "usage.thinking",
            "usage.total",
            "usage"
        ]
    );
}

#[test]
fn grok_observes_only_the_present_valid_counters() {
    assert!(counters(None, true).is_empty());
    assert_eq!(
        counters(
            Some(r#"{"input":null,"output":1,"cache_write":0,"cache_read":-1,"total":"2"}"#),
            true
        ),
        ["usage.output", "usage.cacheWrite", "usage"]
    );
}
