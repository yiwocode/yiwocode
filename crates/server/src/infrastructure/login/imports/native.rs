//! Reauthorize the same default workspace across the bounded host read.
//! No SQLite transaction is held while acquiring handoff writer locks.
use super::super::{
    Store, authorization::current_authority, coding::native_error, locations, membership,
    projects::LOOKUPS,
};
use super::{
    Digest, Error, Failure, Import, Message, Output, PasswordSession, ProjectResult, Sha256,
    SqliteConnection, Transcript, one, record, session_id,
};
use crate::infrastructure::claude::live::{self as claude, handoff};
use crate::{
    application::login::{Clock, projects::Operation},
    domain::{
        authorization::ProjectId,
        history::{Metadata, Preview, State},
    },
    infrastructure::{
        history::{Offer, Scope, hex},
        rpi::live::offers,
    },
};
use sqlx::{Connection, Row};

#[derive(PartialEq)]
struct Target {
    workspace: String,
    root: String,
    identity: String,
    server: String,
    acl: i64,
}

async fn authorize(
    db: &mut SqliteConnection,
    parent: &std::sync::Arc<crate::infrastructure::roots::Parent>,
    exposure: crate::domain::login::Exposure,
    actor: &PasswordSession,
    op: &Operation,
    project: ProjectId,
    now: i64,
) -> ProjectResult<Target> {
    let (server, role) = current_authority(db, actor, now, exposure).await?;
    op.authorize(role)?;
    let access = membership::workspace(db, &actor.user, role, project).await?;
    if !access.owner || !access.execute || access.overlap {
        return Err(Error::Forbidden);
    }
    if let Operation::Import(input) = op
        && input.workspace.encode() != access.id
    {
        return Err(Error::Missing);
    }
    let location = locations::resolve(db, parent, &access.id).await?;
    let acl = sqlx::query_scalar(
        "SELECT coalesce(max(acl_revision),1) FROM membership_audit WHERE project_id=?",
    )
    .bind(project.encode())
    .fetch_one(db)
    .await?;
    Ok(Target {
        workspace: access.id,
        root: location.root,
        identity: location.identity,
        server,
        acl,
    })
}

pub(in crate::infrastructure::login) async fn execute(
    store: &mut Store,
    actor: &PasswordSession,
    op: Operation,
    clock: &Clock,
) -> ProjectResult<Output> {
    let project = match &op {
        Operation::Import(input) => input.project,
        Operation::Histories(id) => *id,
        _ => return Err(Error::Invalid),
    };
    let exposure = store.exposure();
    let host = store.2.as_ref().ok_or(Error::Missing)?;
    let mut tx = store.0.begin().await?;
    let target = authorize(&mut tx, host, exposure, actor, &op, project, clock()?).await?;
    tx.commit().await.map_err(super::super::commit_failure)?;
    let parent = store.2.clone().ok_or(Error::Missing)?;
    let owner = actor.user.clone();
    let workspace = target.workspace.clone();
    let root = target.root.clone();
    let identity = target.identity.clone();
    let permit = LOOKUPS.try_acquire().map_err(|_| Failure::Busy)?;
    let selected = match &op {
        Operation::Import(i) => Some(i.selector.clone()),
        _ => None,
    };
    let models = if offers::account().is_some() {
        crate::infrastructure::rpi::live::probe().await.models
    } else {
        Vec::new()
    };
    let claude_models = if handoff::account().is_some() {
        claude::probe_new("default").await.models
    } else {
        Vec::new()
    };
    let mut offers = tokio::task::spawn_blocking(move || {
        let _permit = permit;
        let cwd = parent.coding_path(&root, &identity).map_err(native_error)?;
        let mut scope = Scope {
            root: parent.history_root(),
            project,
            owner,
            workspace,
            cwd,
        };
        let mut entries = scope.scan(selected.as_deref()).map_err(native_error)?;
        scope.root = parent.claude_history_root();
        entries.extend(handoff::scan(&scope, selected.as_deref()).map_err(native_error)?);
        Ok::<_, Error>(entries)
    })
    .await
    .map_err(native_error)??;
    for item in &mut offers {
        let models = if item.metadata.source == "claude" {
            &claude_models
        } else {
            &models
        };
        if let Some(history) = &item.history
            && !models.iter().any(|m| {
                item.metadata
                    .preview
                    .as_ref()
                    .is_some_and(|p| m.id == p.model)
                    && m.efforts.contains(&history.effort)
            })
        {
            item.metadata.state = State::Unverified;
        }
    }
    let mut tx = store.0.begin_with("BEGIN IMMEDIATE").await?;
    let now = clock()?;
    if authorize(&mut tx, host, exposure, actor, &op, project, now).await? != target {
        return Err(Error::Conflict);
    }
    // A Claude UUID cannot be enrolled a second time under a new process
    // instance or a different grant, including after a provider transfer.
    for offer in offers.iter_mut().filter(|o| o.metadata.source == "claude") {
        let (_, id) = offer.native.split_once('/').ok_or(Error::Conflict)?;
        if sqlx::query_scalar::<_, bool>(
            "SELECT EXISTS(SELECT 1 FROM bindings b
            LEFT JOIN history_imports h USING(session_id)
            WHERE b.namespace='claude-native' AND substr(b.native_id,-36)=?
            AND (b.native_id<>? OR h.selector IS NULL OR h.selector<>?))",
        )
        .bind(id)
        .bind(&offer.native)
        .bind(&offer.metadata.id)
        .fetch_one(&mut *tx)
        .await?
        {
            offer.metadata.state = State::Unverified;
            offer.history = None;
        }
    }
    let result = if let Operation::Import(input) = op {
        let item = offers
            .into_iter()
            .find(|o| o.metadata.id == input.selector)
            .ok_or(Error::Missing)?;
        let revision = if item.metadata.source == "rpi" {
            item.metadata
                .preview
                .as_ref()
                .and_then(|p| models.iter().find(|m| m.id == p.model))
                .and_then(|m| m.service_revision)
                .unwrap_or(1)
        } else {
            1
        };
        associate(&mut tx, actor, &target, now, input, item, revision).await?
    } else {
        let mut items = Vec::new();
        for item in offers {
            let mut metadata = item.metadata;
            if let Some(p) = &mut metadata.preview {
                p.root.clone_from(&target.root);
            }
            if let Some(history)=item.history && history.appended && !sqlx::query_scalar::<_,bool>("SELECT EXISTS(SELECT 1 FROM history_imports WHERE project_id=? AND selector=? AND user_id=?)")
                .bind(project.encode()).bind(&metadata.id).bind(&actor.user).fetch_one(&mut *tx).await? {
                metadata.state=State::Unverified;
            }
            items.push(metadata);
        }
        // Discovery never loads a peer. Offer its
        // authorized local transcript before an explicit verified reopen.
        let rows=sqlx::query("SELECT s.session_id,s.title,s.created_at,s.model FROM sessions s JOIN archived_sessions a USING(session_id)
          JOIN active_bindings b USING(session_id) WHERE s.owner_id=? AND s.workspace_id=? AND b.namespace='acp-native'
          ORDER BY s.created_at DESC,s.session_id LIMIT 16").bind(&actor.user).bind(&target.workspace).fetch_all(&mut *tx).await?;
        for row in rows {
            let sid: String = row.try_get("session_id")?;
            items.push(Metadata {
                id: hex(&Sha256::digest(sid.as_bytes())),
                source: "acp",
                state: State::Unsupported,
                preview: Some(Preview {
                    root: target.root.clone(),
                    note: String::new(),
                    title: row.try_get("title")?,
                    updated: row.try_get::<i64, _>("created_at")?.saturating_mul(1000),
                    model: row.try_get("model")?,
                    session: Some(sid),
                }),
            });
        }
        items.sort_by_key(|item| match item.state {
            State::Available => 0,
            State::External => 1,
            State::Unverified => 2,
            State::Unsupported => 3,
        });
        Output::Histories(items)
    };
    tx.commit().await.map_err(super::super::commit_failure)?;
    Ok(result)
}

async fn associate(
    db: &mut SqliteConnection,
    actor: &PasswordSession,
    target: &Target,
    now: i64,
    input: Import,
    item: Offer,
    revision: i64,
) -> ProjectResult<Output> {
    if item.metadata.state != State::Available {
        return Err(Error::Conflict);
    }
    let history = item.history.ok_or(Error::Conflict)?;
    let preview = item.metadata.preview.ok_or(Failure::InvalidState)?;
    let profile = item.metadata.source;
    let (namespace, domain) = match profile {
        "rpi" => ("rpi-native", b"\0yiwo/import/rpi/1".as_slice()),
        "claude" => ("claude-native", b"\0yiwo/import/claude/1".as_slice()),
        _ => return Err(Error::Conflict),
    };
    if let Some(row)=sqlx::query("SELECT h.session_id,h.selector,h.source_digest,h.item_count,s.owner_id,s.workspace_id
        FROM bindings b JOIN sessions s USING(session_id) LEFT JOIN history_imports h USING(session_id)
        WHERE b.namespace=? AND b.native_id=?").bind(namespace).bind(&item.native).fetch_optional(&mut *db).await?{
        if row.try_get::<&str,_>("owner_id")?!=actor.user || row.try_get::<&str,_>("workspace_id")?!=target.workspace{return Err(Error::Missing);}
        if row.try_get::<Option<&str>,_>("selector")?!=Some(&input.selector) ||
            row.try_get::<&[u8],_>("source_digest")?!=history.digest || row.try_get::<i64,_>("item_count")?!=history.messages.len() as i64{return Err(Error::Conflict);}
        return Ok(Output::Imported(session_id(row.try_get("session_id")?)?,history.messages.len() as i64));
    }
    if history.appended {
        return Err(Error::Conflict);
    }
    let key = Sha256::new()
        .chain_update(domain)
        .chain_update(&input.selector)
        .finalize();
    let sid:String=sqlx::query_scalar("INSERT INTO coding_opens(session_id,owner_id,device_id,create_key,workspace_id,profile_id,
        profile_revision,model,effort,acl_revision,attempted_at) VALUES(lower(hex(randomblob(16))),?,?,?,?,?,?,?,?,?,?) RETURNING session_id")
        .bind(&actor.user).bind(actor.binding.device.as_slice()).bind(key.as_slice()).bind(&target.workspace).bind(profile).bind(revision)
        .bind(&preview.model).bind(&history.effort).bind(target.acl).bind(now).fetch_one(&mut *db).await?;
    one(sqlx::query("INSERT INTO sessions(session_id,owner_id,workspace_id,title,profile_id,profile_revision,model,created_at,create_key)
        SELECT session_id,owner_id,workspace_id,?,profile_id,profile_revision,model,?,create_key FROM coding_opens WHERE session_id=?")
        .bind(preview.title).bind(now).bind(&sid).execute(&mut *db).await?.rows_affected())?;
    one(sqlx::query("INSERT INTO bindings(binding_id,session_id,profile_id,profile_revision,model,namespace,native_id)
        VALUES(lower(hex(randomblob(16))),?,?,?,?,?,?)").bind(&sid).bind(profile).bind(revision).bind(&preview.model).bind(namespace).bind(&item.native).execute(&mut *db).await?.rows_affected())?;
    one(sqlx::query("INSERT INTO session_creation_audit(session_id,event_id,request_id,recorded_at,server_id,user_id,device_id,action,outcome,reason)
        VALUES(?,randomblob(16),randomblob(16),?,?,?,?,'session.create','success','private')")
        .bind(&sid).bind(now).bind(&target.server).bind(&actor.user).bind(actor.binding.device.as_slice()).execute(&mut *db).await?.rows_affected())?;
    let messages = history
        .messages
        .iter()
        .map(|m| Message {
            id: &m.id,
            role: m.role,
            text: &m.text,
        })
        .collect();
    record(
        db,
        actor,
        &target.server,
        now,
        input,
        &sid,
        Transcript {
            messages,
            digest: history.digest,
        },
    )
    .await
}

pub(in crate::infrastructure::login) async fn custody(
    db: &mut SqliteConnection,
    parent: &crate::infrastructure::roots::Parent,
    cwd: &std::path::Path,
    binding: &str,
) -> ProjectResult<Option<handoff::Custody>> {
    let row=sqlx::query("SELECT h.project_id,s.workspace_id,h.user_id,h.selector,h.source_digest FROM history_imports h
       JOIN sessions s USING(session_id) JOIN bindings b USING(session_id)
       WHERE b.namespace='claude-native' AND b.since_revision=1 AND b.native_id=?").bind(binding).fetch_optional(db).await?;
    row.map(|row| {
        Ok(handoff::Custody {
            scope: Scope {
                cwd: cwd.to_owned(),
                root: parent.claude_history_root(),
                project: crate::domain::authorization::ProjectId::decode(
                    row.try_get("project_id")?,
                )
                .ok_or(Error::Conflict)?,
                workspace: row.try_get("workspace_id")?,
                owner: row.try_get("user_id")?,
            },
            binding: binding.to_owned(),
            selector: row.try_get("selector")?,
            digest: row.try_get("source_digest")?,
        })
    })
    .transpose()
}
