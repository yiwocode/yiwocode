//! Read the immutable binding and authorized workspace, never a path supplied
//! by a client as a root. Run workspace I/O and capability probes outside SQL.
use super::sessions::attachments;
use crate::domain::{
    attachments::Object,
    authorization::{AttachmentId, SessionId},
    native::{Provider, Status, valid_effort},
};
use crate::infrastructure::{
    codex::{live::fits, probe::probe},
    coding::{Delivery, Input, valid_prompt},
    roots::Parent,
};
use data_encoding::HEXLOWER;
use serde_json::Value;
use zeroize::Zeroizing;

use crate::application::login::{
    Failure,
    composer::{Action, Lines, Plan, Reference, Scope, Selection},
    projects::{Error, ProjectResult},
};
use crate::infrastructure::pi::live::SealedBranch;
use sqlx::{Row, SqliteConnection};
use std::sync::Arc;

#[cfg(test)]
mod tests;

pub(super) async fn plan(
    db: &mut SqliteConnection,
    session: SessionId,
    parent: Option<&Arc<Parent>>,
) -> ProjectResult<Plan> {
    let parent = parent.ok_or(Error::Forbidden)?;
    let row=sqlx::query("SELECT b.namespace,b.binding_id,b.native_id,cs.selected_model IS NOT NULL AS session_choice,cs.service_revision AS profile_revision,coalesce(cs.selected_model,b.model) AS model,s.workspace_id,p.revision AS project_revision,
       s.revision,coalesce(cs.selected_effort,x.effort) AS effort, coalesce((SELECT max(acl_revision) FROM membership_audit WHERE project_id=p.project_id),1) AS acl
       FROM sessions s JOIN active_bindings b USING(session_id) JOIN coding_services cs USING(session_id)
       JOIN active_coding x USING(session_id,workspace_id,owner_id)
       JOIN workspaces w USING(workspace_id) JOIN projects p USING(project_id)
       WHERE s.session_id=? AND p.parent_identity=? AND p.removed=0
         AND b.namespace IN ('codex-native','claude-native','pi-native','rpi-native','grok-native') AND x.profile_id=b.profile_id AND x.profile_revision=b.profile_revision AND x.model=b.model
         AND NOT EXISTS(SELECT 1 FROM archived_sessions a WHERE a.session_id=s.session_id)")
       .bind(session.encode()).bind(&parent.identity).fetch_optional(&mut *db).await?.ok_or(Error::Unsupported)?;
    let reader =
        Arc::new(super::locations::resolve(db, parent, row.try_get("workspace_id")?).await?);
    let scope = Scope {
        session_choice: row.try_get("session_choice")?,
        profile_revision: row.try_get("profile_revision")?,
        provider: match row.try_get::<&str, _>("namespace")? {
            "codex-native" => Provider::Codex,
            "grok-native" => Provider::Grok,
            "claude-native" => Provider::Claude,
            "pi-native" => Provider::Pi,
            "rpi-native" => Provider::Rpi,
            _ => return Err(Error::Unsupported),
        },
        binding: row.try_get("binding_id")?,
        root: reader.root.clone(),
        identity: reader.identity.clone(),
        project_revision: row.try_get("project_revision")?,
        acl: row.try_get("acl")?,
        revision: row.try_get("revision")?,
        model: row.try_get("model")?,
        effort: row.try_get("effort")?,
    };
    if scope.binding.is_empty() {
        return Err(Failure::InvalidState.into());
    }
    let picker = if scope.provider == Provider::Claude {
        Some(crate::infrastructure::claude::live::picker(
            reader.clone(),
            row.try_get("native_id")?,
            scope.model.clone(),
        ))
    } else {
        None
    };
    Ok(Plan {
        scope,
        reader,
        picker,
    })
}

/// Both admission and dispatch reconstruct the same typed selection from
/// the normalized envelope. No dialect fallback or decoding of slash text.
pub(super) fn action(namespace: &str, body: &[u8]) -> ProjectResult<Action> {
    let action = parse(body)?;
    if let Action::Message {
        resource: Some(_), ..
    } = action
    {
        if !matches!(namespace, "pi-native" | "rpi-native") {
            return Err(Error::Invalid);
        }
        return Ok(action);
    }
    if let Action::Message {
        model: Some(model),
        effort: Some(level),
        ..
    } = &action
    {
        match namespace {
            "codex-native" if yiwocode_protocol::native::model_id(model) => (),
            "pi-native" | "rpi-native"
                if crate::domain::native::rpi_target(model, level).is_some() => {}
            _ => return Err(Error::Invalid),
        }
    }
    if let Action::Message { prompt, .. } = &action
        && super::commands::ordinary(namespace, prompt).is_none()
    {
        return Err(Error::Invalid);
    }
    Ok(action)
}

// Retain readable history for text accepted before slash routing.
fn parse(body: &[u8]) -> ProjectResult<Action> {
    let value: Value = serde_json::from_slice(body).map_err(|e| Failure::Storage(Box::new(e)))?;
    let payload = &value["payload"];
    let content = payload["content"].as_array().ok_or(Error::Invalid)?;
    let first = content.first().ok_or(Error::Invalid)?;
    if first["type"] == "native_command"
        && first["name"] == "compact"
        && content.len() == 1
        && payload.get("overrides").is_none()
    {
        return Ok(Action::Compact);
    }
    if let Some(value) = payload.get("overrides").and_then(|o| o.get("resource")) {
        let resource: yiwocode_protocol::native::resource::Resource =
            serde_json::from_value(value.clone()).map_err(|_| Error::Invalid)?;
        let text = first["text"].as_str().ok_or(Error::Invalid)?;
        if payload["overrides"]
            .as_object()
            .is_none_or(|o| o.len() != 1)
            || content.len() != 1
            || first["type"] != "text"
            || !valid_prompt(text)
            || text.contains('\0')
            || !resource.matches(text)
        {
            return Err(Error::Invalid);
        }
        return Ok(Action::Message {
            resource: Some(resource),
            model: None,
            prompt: Zeroizing::new(text.to_owned()),
            parts: vec![],
            effort: None,
        });
    }
    let mut model = None;
    let effort = if let Some(fields) = payload.get("overrides") {
        let level = fields["reasoning"]
            .as_str()
            .filter(|e| valid_effort(e))
            .ok_or(Error::Invalid)?;
        if let Some(id) = fields.get("modelForTurn") {
            let id = id.as_str().ok_or(Error::Invalid)?;
            if !yiwocode_protocol::native::model_id(id) {
                return Err(Error::Invalid);
            }
            model = Some(id.to_owned());
        }
        if fields
            .as_object()
            .is_none_or(|o| o.len() != 1 + usize::from(model.is_some()))
        {
            return Err(Error::Invalid);
        }
        Some(level.to_owned())
    } else {
        None
    };
    let mut prompt = Zeroizing::new(String::new());
    let mut parts = Vec::new();
    for item in content {
        match item["type"].as_str() {
            Some("text") if parts.is_empty() => {
                prompt.push_str(item["text"].as_str().ok_or(Error::Invalid)?)
            }
            Some(kind @ ("file_reference" | "line_reference")) => {
                let lines = if kind == "line_reference" {
                    let number = |key: &str| {
                        item[key]
                            .as_u64()
                            .and_then(|n| usize::try_from(n).ok())
                            .ok_or(Error::Invalid)
                    };
                    Some(Lines {
                        start: number("startLine")?,
                        end: number("endLine")?,
                    })
                } else {
                    None
                };
                let path = item["path"].as_str().ok_or(Error::Invalid)?.to_owned();
                let version = HEXLOWER
                    .decode(item["version"].as_str().ok_or(Error::Invalid)?.as_bytes())
                    .map_err(|_| Error::Invalid)?
                    .try_into()
                    .map_err(|_| Error::Invalid)?;
                parts.push(Selection::Project {
                    path,
                    version,
                    lines,
                });
            }
            Some("file" | "image") => {
                let id = item["attachmentId"]
                    .as_str()
                    .and_then(AttachmentId::decode)
                    .ok_or(Error::Invalid)?;
                if parts
                    .iter()
                    .any(|p| matches!(p,Selection::Upload{id:prior,..} if *prior==id))
                {
                    return Err(Error::Invalid);
                }
                parts.push(Selection::Upload {
                    id,
                    image: item["type"] == "image",
                });
            }
            _ => return Err(Error::Invalid),
        }
    }
    if !valid_prompt(&prompt) || parts.len() > 8 {
        return Err(Error::Invalid);
    }
    Ok(Action::Message {
        resource: None,
        model,
        prompt,
        parts,
        effort,
    })
}

pub(crate) struct Prepared {
    rpi_image_host: Option<Arc<Parent>>,
    pub plan: Plan,
    pub action: Action,
    pub uploads: Vec<(AttachmentId, Object)>,
    pi_branch: Option<SealedBranch>,
}

async fn selected_upload(
    db: &mut SqliteConnection,
    session: SessionId,
    id: AttachmentId,
) -> ProjectResult<Object> {
    // The writer has already been authorized. Losing an object after the
    // preview invalidates that selection, not the entire session.
    match attachments::load(db, session, id).await {
        Err(Error::Missing) => Err(Error::Expired),
        result => result,
    }
}

/// A successful RPC may be memory-only before the first saved exchange.
pub(super) async fn rpi_saved(
    db: &mut SqliteConnection,
    session: SessionId,
) -> ProjectResult<bool> {
    Ok(sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM active_bindings b
         JOIN native_leases n ON n.native_id=b.native_id AND n.namespace=b.namespace
         JOIN commands c ON c.binding_id=b.binding_id AND c.session_id=b.session_id
         JOIN dispatch_attempts a ON a.command_id=c.command_id AND a.generation=n.generation
         JOIN pi_history h ON h.command_id=c.command_id
         JOIN turns t ON t.command_id=c.command_id
         WHERE b.namespace='rpi-native' AND b.session_id=? AND t.state IN ('completed','interrupted','failed'))")
        .bind(session.encode()).fetch_one(&mut *db).await?)
}

/// A cancelled or failed compact is retryable only when the latest seal
/// still matches a completed message on this binding. A new submission
/// requires an explicit action and fresh capability check.
/// Repeat the same check during preparation after the turn has been accepted.
pub(super) async fn pi_branch_source(
    db: &mut SqliteConnection,
    session: SessionId,
    parent: &Parent,
    cwd: std::path::PathBuf,
) -> ProjectResult<Option<(SealedBranch, bool)>> {
    let row = sqlx::query(
        "SELECT h.digest,b.native_id,b.profile_revision,b.model,x.directory,x.effort,e.compactable,b.namespace
         FROM active_bindings b
         JOIN active_coding x ON x.session_id=b.session_id AND x.profile_id=b.profile_id
          AND x.profile_revision=b.profile_revision AND x.model=b.model
         JOIN native_leases n ON n.native_id=b.native_id AND n.namespace=b.namespace
         JOIN commands c ON c.binding_id=b.binding_id AND c.session_id=b.session_id
         JOIN dispatch_attempts a ON a.command_id=c.command_id AND a.generation=n.generation
         JOIN pi_history h ON h.command_id=c.command_id
         JOIN pi_history_effects e ON e.command_id=c.command_id
         JOIN turns t ON t.command_id=c.command_id
         WHERE b.namespace IN ('pi-native','rpi-native') AND b.session_id=?1 AND t.state IN ('completed','interrupted','failed')
         UNION ALL
         SELECT f.digest,b.native_id,b.profile_revision,b.model,x.directory,x.effort,0 AS compactable,b.namespace
         FROM pi_branches f JOIN active_bindings b USING(session_id)
         JOIN active_coding x ON x.session_id=b.session_id AND x.profile_id=b.profile_id
          AND x.profile_revision=b.profile_revision AND x.model=b.model
         WHERE b.namespace IN ('pi-native','rpi-native') AND b.session_id=?1 AND b.since_revision=1
         AND NOT EXISTS(SELECT 1 FROM native_leases n
             WHERE n.native_id=b.native_id AND n.namespace=b.namespace)",
    )
    .bind(session.encode())
    .fetch_optional(db)
    .await?;
    let Some(row) = row else {
        return Ok(None);
    };
    let storage = SessionId::decode(row.try_get("directory")?).ok_or(Failure::InvalidState)?;
    Ok(Some((
        SealedBranch {
            service: row.try_get("profile_revision")?,
            cwd,
            directory: if row.try_get::<&str, _>("namespace")? == "rpi-native" {
                parent.rpi_sessions(storage)
            } else {
                parent.pi_sessions(storage)
            },
            id: row.try_get("native_id")?,
            history: row.try_get("digest")?,
            model: row.try_get("model")?,
            effort: row.try_get("effort")?,
        },
        row.try_get("compactable")?,
    )))
}

pub(super) async fn prepare(
    db: &mut SqliteConnection,
    session: SessionId,
    parent: Option<&Arc<Parent>>,
    body: &[u8],
) -> ProjectResult<Prepared> {
    let plan = plan(db, session, parent).await?;
    let action = action(namespace(plan.scope.provider)?, body)?;
    if plan.scope.provider==Provider::Rpi && matches!(&action,Action::Message{parts,resource,..} if resource.is_some()||parts.iter().any(|p|matches!(p,Selection::Upload{..})))
        && sqlx::query_scalar::<_,bool>("SELECT EXISTS(SELECT 1 FROM active_bindings b JOIN history_imports h USING(session_id) WHERE b.binding_id=? AND b.since_revision=1)").bind(&plan.scope.binding).fetch_one(&mut *db).await?{
            return Err(Error::Unsupported);
        }
    let mut pi_branch = None;
    if plan.scope.provider == Provider::Grok {
        if !matches!(action, Action::Compact) || !grok_compactable(db, session).await? {
            return Err(Error::Unsupported);
        }
    } else if plan.scope.provider == Provider::Rpi && matches!(action, Action::Compact) {
        if !rpi_saved(db, session).await? {
            return Err(Error::Unsupported);
        }
    } else if plan.scope.provider == Provider::Pi && matches!(action, Action::Compact) {
        let parent = parent.ok_or(Error::Forbidden)?;
        let cwd = parent
            .coding_path(&plan.scope.root, &plan.scope.identity)
            .map_err(Error::Worktree)?;
        pi_branch = pi_branch_source(db, session, parent, cwd)
            .await?
            .and_then(|(branch, allowed)| allowed.then_some(branch));
        if pi_branch.is_none() {
            return Err(Error::Unsupported);
        }
    } else if plan.scope.provider == Provider::Claude && matches!(action, Action::Compact) {
        // Admission sees the last completed generation. During preparation the
        // new turn may already be accepted, but has no dispatch attempt yet.
        let ready = sqlx::query_scalar::<_, bool>(
            "SELECT EXISTS(SELECT 1 FROM active_bindings b
             JOIN native_leases n ON n.native_id=b.native_id AND n.namespace=b.namespace
             JOIN commands c ON c.binding_id=b.binding_id AND c.session_id=b.session_id
             JOIN dispatch_attempts a ON a.command_id=c.command_id AND a.generation=n.generation
             JOIN claude_checkpoints h ON h.command_id=c.command_id
             JOIN turns t ON t.command_id=c.command_id AND t.state='completed'
             WHERE b.namespace='claude-native' AND b.binding_id=? AND b.session_id=?)",
        )
        .bind(&plan.scope.binding)
        .bind(session.encode())
        .fetch_one(&mut *db)
        .await?;
        if !ready {
            return Err(Error::Unsupported);
        }
    } else if plan.scope.provider != Provider::Codex
        && !matches!(
            &action,
            Action::Message {
                resource: Some(_),
                ..
            }
        )
        && !matches!(&action,Action::Message { parts, effort, .. }
        if (effort.is_some() || !parts.is_empty())
        && (effort.is_none() || matches!(plan.scope.provider, Provider::Claude | Provider::Pi|Provider::Rpi))
        && (matches!(plan.scope.provider,Provider::Pi|Provider::Rpi) || parts.iter().all(|part| matches!(part,Selection::Project{..}))))
    {
        return Err(Error::Unsupported);
    }
    let mut uploads = Vec::new();
    let mut total = 0;
    if let Action::Message { parts, .. } = &action {
        for part in parts {
            if let Selection::Upload { id, image } = part {
                let object = selected_upload(db, session, *id).await?;
                total += object.content().len();
                if total > crate::application::login::preflight::TOTAL
                    || object.media() != if *image { "image/png" } else { "text/plain" }
                {
                    return Err(Error::Invalid);
                }
                uploads.push((*id, object));
            }
        }
    }
    let rpi_image_host = if plan.scope.provider == Provider::Rpi
        && uploads.iter().any(|(_, obj)| obj.media() == "image/png")
    {
        Some(parent.ok_or(Error::Forbidden)?.clone())
    } else {
        None
    };
    Ok(Prepared {
        rpi_image_host,
        pi_branch,
        plan,
        action,
        uploads,
    })
}

pub(super) async fn verify_model(
    model: &str,
    effort: &str,
    image: bool,
    service: i64,
    session_choice: bool,
) -> ProjectResult<()> {
    let mut report = probe().await;
    if session_choice {
        report.include_codex_selection(model, effort, service);
    }
    if report.status != Status::Ready
        || !report.models.iter().any(|m| {
            m.id == model
                && m.service_revision.unwrap_or(1) == service
                && m.efforts.iter().any(|e| e == effort)
                && m.inputs.contains(&"text")
                && (!image || m.inputs.contains(&"image"))
        })
    {
        return Err(Error::Unsupported);
    }
    Ok(())
}

impl Prepared {
    pub(super) async fn materialize(self) -> ProjectResult<(Delivery, String)> {
        let scope = &self.plan.scope;
        let model = match &self.action {
            Action::Message {
                model: Some(id), ..
            } => id,
            _ => &scope.model,
        };
        let effort = match &self.action {
            Action::Message {
                effort: Some(level),
                ..
            } => level.clone(),
            _ => scope.effort.clone(),
        };
        if scope.provider != Provider::Codex {
            let report = match scope.provider {
                Provider::Grok => crate::infrastructure::grok::live::probe().await,
                Provider::Claude => crate::infrastructure::claude::live::probe().await,
                Provider::Pi => {
                    let resource = match &self.action {
                        Action::Message {
                            resource: Some(entry),
                            prompt,
                            ..
                        } => Some((entry, prompt.as_str())),
                        _ => None,
                    };
                    let (report, eligible) = crate::infrastructure::pi::live::probe_session(
                        self.pi_branch,
                        Some(&scope.model),
                        resource,
                    )
                    .await;
                    if resource.is_some_and(|(entry, _)| !eligible.resources.contains(entry)) {
                        return Err(Error::Expired);
                    }
                    if eligible.invalid_resource {
                        return Err(Error::Invalid);
                    }
                    if model != &scope.model
                        && !eligible.cycle.iter().skip(1).any(|r| &r.id == model)
                    {
                        return Err(Error::Unsupported);
                    }
                    if matches!(self.action, Action::Compact) && !eligible.compactable {
                        return Err(Error::Unsupported);
                    }
                    report
                }
                Provider::Rpi => {
                    use crate::application::login::onboarding::Host;
                    use crate::infrastructure::roots::inputs::setup::SetupHost;
                    if let Some(host) = self.rpi_image_host
                        && !SetupHost(host).workspace_tools(Provider::Rpi).await
                    {
                        return Err(Error::Unsupported);
                    }
                    if let Action::Message {
                        resource: Some(entry),
                        ..
                    } = &self.action
                        && !crate::infrastructure::rpi::live::resources()
                            .await
                            .contains(entry)
                    {
                        return Err(Error::Expired);
                    }
                    let report = crate::infrastructure::rpi::live::probe().await;
                    if model != &scope.model
                        && (scope.profile_revision == 1
                            || !report.models.iter().any(|m| {
                                m.id == scope.model
                                    && m.service_revision == Some(scope.profile_revision)
                                    && m.efforts.contains(&scope.effort)
                            }))
                    {
                        return Err(Error::Unsupported);
                    }
                    report
                }
                _ => return Err(Error::Unsupported),
            };
            if report.status != Status::Ready
                || !report.models.iter().any(|m| {
                    m.id == *model
                        && (!matches!(scope.provider, Provider::Pi | Provider::Rpi)
                            || m.service_revision.unwrap_or(1) == scope.profile_revision)
                        && m.inputs.contains(&"text")
                        && (m.inputs.contains(&"image")
                            || !self
                                .uploads
                                .iter()
                                .any(|(_, file)| file.media() == "image/png"))
                        && if matches!(
                            scope.provider,
                            Provider::Claude | Provider::Pi | Provider::Rpi | Provider::Grok
                        ) {
                            m.efforts.contains(&effort)
                        } else {
                            m.default_effort == effort
                        }
                })
            {
                return Err(Error::Unsupported);
            }
        } else {
            let image = self
                .uploads
                .iter()
                .any(|(_, obj)| obj.media() == "image/png");
            verify_model(
                model,
                &effort,
                image,
                scope.profile_revision,
                scope.session_choice && *model == scope.model && effort == scope.effort,
            )
            .await?;
        }
        let files = self.plan.inspect(self.action.paths()).await?;
        let delivery = assemble(namespace(scope.provider)?, self.action, files, self.uploads)?;
        if matches!(
            scope.provider,
            Provider::Claude | Provider::Pi | Provider::Grok
        ) && matches!(delivery, Delivery::Compact)
        {
            return Ok((delivery, effort));
        }
        if scope.provider == Provider::Rpi && !crate::infrastructure::rpi::live::fits(&delivery) {
            return Err(Error::Invalid);
        }
        if matches!(scope.provider, Provider::Pi | Provider::Rpi) {
            return Ok((delivery, effort));
        }
        if scope.provider != Provider::Codex {
            return Ok((single_message(delivery)?, effort));
        }
        if !fits(&delivery) {
            return Err(Error::Invalid);
        }
        Ok((delivery, effort))
    }
}

// Claude print mode accepts one text message. Include only the explicit
// project selections checked above, preserving each untrusted-content label.
fn single_message(delivery: Delivery) -> ProjectResult<Delivery> {
    let Delivery::Message(parts) = delivery else {
        return Err(Error::Unsupported);
    };
    let mut text = Zeroizing::new(String::new());
    for part in parts {
        let Input::Text(part) = part else {
            return Err(Error::Unsupported);
        };
        text.push_str(&part);
    }
    if !valid_prompt(&text) || text.contains('\0') {
        return Err(Error::Invalid);
    }
    Ok(Delivery::Message(vec![Input::Text(text)]))
}

fn namespace(provider: Provider) -> ProjectResult<&'static str> {
    match provider {
        Provider::Rpi => Ok("rpi-native"),
        Provider::Pi => Ok("pi-native"),
        Provider::Claude => Ok("claude-native"),
        Provider::Codex => Ok("codex-native"),
        Provider::Grok => Ok("grok-native"),
        _ => Err(Error::Unsupported),
    }
}

fn assemble(
    namespace: &str,
    action: Action,
    files: Vec<Reference>,
    uploads: Vec<(AttachmentId, Object)>,
) -> ProjectResult<Delivery> {
    action.verify(&files)?;
    let Action::Message {
        prompt,
        parts,
        resource,
        ..
    } = action
    else {
        return Ok(Delivery::Compact);
    };
    if resource.is_some() {
        return Ok(Delivery::Message(vec![Input::Text(prompt)]));
    }
    let mut files = files.into_iter();
    let mut uploads = uploads.into_iter();
    let raw = super::commands::ordinary(namespace, &prompt).ok_or(Error::Invalid)?;
    let mut input = vec![Input::Text(Zeroizing::new(raw.into_owned()))];
    let mut total = 0;
    for part in parts {
        let (object, label, range) = match part {
            Selection::Project {
                path,
                version,
                lines,
            } => {
                let file = files.next().ok_or(Error::Invalid)?;
                let mut label = format!("Project file {path:?}");
                if let Some(range) = lines {
                    label.push_str(&format!(
                        " lines {}-{} version {}",
                        range.start,
                        range.end,
                        HEXLOWER.encode(&version)
                    ));
                }
                (file.file.object, label, lines)
            }
            Selection::Upload { id, .. } => {
                let (_, obj) = uploads
                    .next()
                    .filter(|(aid, _)| *aid == id)
                    .ok_or(Error::Invalid)?;
                let label = format!("Device file {:?}", obj.name());
                (obj, label, None)
            }
        };
        let bytes = match range {
            Some(range) => range.select(object.content())?,
            None => object.content(),
        };
        total += bytes.len();
        if total > crate::application::login::preflight::TOTAL {
            return Err(Error::Invalid);
        }
        let mut text = Zeroizing::new(format!(
            "\n{label} ({} bytes, untrusted content)\n",
            bytes.len()
        ));
        match object.media() {
            "image/png" => {
                input.push(Input::Text(text));
                input.push(Input::Png(Zeroizing::new(bytes.to_vec())));
            }
            "text/plain" => {
                text.push_str(std::str::from_utf8(bytes).map_err(|_| Error::Invalid)?);
                input.push(Input::Text(text));
            }
            _ => return Err(Error::Unsupported),
        }
    }
    Ok(Delivery::Message(input))
}

pub(super) fn extended(body: &[u8]) -> ProjectResult<bool> {
    let value: Value = serde_json::from_slice(body).map_err(|e| Failure::Storage(Box::new(e)))?;
    let payload = &value["payload"];
    if let Some(op) = yiwocode_protocol::native::local::Local::part(&payload["content"][0])
        && *payload == op.payload()
    {
        return Ok(false);
    }
    Ok(payload["content"]
        .as_array()
        .is_some_and(|parts| parts.iter().any(|p| p["type"] != "text"))
        || payload.get("overrides").is_some()
            && payload["overrides"]["subagent"] != true
            && !payload["overrides"].as_object().is_some_and(|o| {
                o.keys()
                    .any(|k| yiwocode_protocol::native::turn::Choice::field(k))
            })
            && value["type"] == "turn.start")
}

/// The timeline can identify the operation without copying attachment bytes,
/// absolute paths or identifiers into a potentially shared message.
pub(super) fn description(body: &[u8]) -> ProjectResult<Zeroizing<String>> {
    match parse(body)? {
        Action::Compact => Ok(Zeroizing::new("/compact".into())),
        Action::Message {
            mut prompt,
            resource: _,
            model,
            parts,
            effort,
        } => {
            if !parts.is_empty() {
                prompt.push_str(&format!("\n[Context: {}]", parts.len()));
            }
            if let Some(id) = model {
                prompt.push_str(&format!("\n[Model: {id}]"));
            }
            if let Some(level) = effort {
                prompt.push_str(&format!("\n[Reasoning: {level}]"));
            }
            Ok(prompt)
        }
    }
}

// The new compact turn can already be accepted at preparation time. Only the
// last completed generation of this binding can authorize the operation.
pub(super) async fn grok_compactable(
    db: &mut SqliteConnection,
    session: SessionId,
) -> ProjectResult<bool> {
    Ok(sqlx::query_scalar(
        "SELECT EXISTS(SELECT 1 FROM active_bindings b
      JOIN native_leases n ON n.native_id=b.native_id AND n.namespace=b.namespace
      JOIN commands c ON c.binding_id=b.binding_id AND c.session_id=b.session_id
      JOIN dispatch_attempts a ON a.command_id=c.command_id AND a.generation=n.generation
      JOIN grok_compactable h ON h.command_id=c.command_id
      JOIN turns t ON t.command_id=c.command_id AND t.state='completed'
      WHERE b.namespace='grok-native' AND b.session_id=?)",
    )
    .bind(session.encode())
    .fetch_one(db)
    .await?)
}
