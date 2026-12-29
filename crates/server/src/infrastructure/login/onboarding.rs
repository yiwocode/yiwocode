//! Selection is read-only. Only explicit owner saves append a version. No
//! native executable, account, credential or invocation is supplied by clients.
use super::{membership, step_up::one};
use crate::application::login::{
    Failure, PasswordSession,
    onboarding::{Catalog, Grant, Intent, Observation, Request},
    projects::{Error, ProjectResult},
};
use crate::domain::{
    authorization::{ProjectId, Role},
    native::{Profile, Provider},
    workspace::valid_path,
};
use crate::infrastructure::roots::Parent;
use sha2::{Digest, Sha256};
use sqlx::{Row, SqliteConnection, sqlite::SqliteRow};

pub(super) async fn grant(
    db: &mut SqliteConnection,
    actor: &PasswordSession,
    role: Role,
    server: String,
    parent: &std::sync::Arc<Parent>,
    request: &Request,
) -> ProjectResult<Grant> {
    request.validate()?;
    let mut grant = Grant {
        server,
        parent: parent.identity.clone(),
        root: String::new(),
        identity: None,
        workspace: None,
        acl: 0,
        manage: role.is_admin(),
    };
    match request {
        Request::Agent(_) => {
            // No project has been selected. Only an administrator or an
            // existing executor may inspect service host readiness.
            if !role.is_admin() {
                use crate::application::login::projects::Scope;
                let scopes: Vec<String> = sqlx::query_scalar(
                    "SELECT DISTINCT CASE WHEN p.owner_id=?1 THEN 'execute' ELSE m.scope END
                     FROM projects p LEFT JOIN project_members m ON m.project_id=p.project_id AND m.user_id=?1
                     WHERE p.removed=0 AND (p.owner_id=?1 OR m.user_id IS NOT NULL)",
                ).bind(&actor.user).fetch_all(&mut *db).await?;
                if !scopes
                    .iter()
                    .any(|s| Scope::decode(s).is_some_and(|s| s.can_execute(role)))
                {
                    return Err(Error::Forbidden);
                }
            }
        }
        Request::Browse(path) => {
            if !role.is_admin() {
                return Err(Error::Forbidden);
            }
            grant.root.clone_from(path);
        }
        Request::Native(project, intent) => {
            let selected = match intent {
                Intent::Inspect(_, id) => *id,
                Intent::Select(id, _) | Intent::Save(id, ..) => Some(*id),
            };
            let mut access = membership::workspace(db, &actor.user, role, *project).await?;
            grant.manage = access.owner && role.is_admin();
            if !access.execute || (matches!(intent, Intent::Save(..)) && !grant.manage) {
                return Err(Error::Forbidden);
            }
            if let Some(id) = selected {
                access = super::locations::select(db, &actor.user, *project, access, &id.encode())
                    .await
                    .map_err(|error| match error {
                        Error::Missing
                            if matches!(intent, Intent::Select(..) | Intent::Save(..)) =>
                        {
                            Error::Conflict
                        }
                        other => other,
                    })?;
            }
            let location = super::locations::resolve(db, parent, &access.id).await?;
            location.verify_checkout().map_err(Error::Worktree)?;
            grant.root = location.root;
            if !valid_path(&grant.root) {
                return Err(Failure::InvalidState.into());
            }
            grant.identity = Some(location.identity);
            grant.acl = sqlx::query_scalar(
                "SELECT coalesce(max(acl_revision),1) FROM membership_audit WHERE project_id=?",
            )
            .bind(project.encode())
            .fetch_one(db)
            .await?;
            grant.workspace = Some(access.id);
        }
    }
    Ok(grant)
}

fn read(row: SqliteRow) -> ProjectResult<Profile> {
    let profile = Profile {
        slot: row.try_get("slot")?,
        service_revision: Some(row.try_get("service_revision")?).filter(|n| *n != 1),
        revision: row.try_get("revision")?,
        name: row.try_get("name")?,
        model: row.try_get("model")?,
        effort: row.try_get("effort")?,
    };
    if !profile.valid() || profile.slot == 0 || profile.revision == 0 {
        return Err(Failure::InvalidState.into());
    }
    Ok(profile)
}

async fn profiles(db: &mut SqliteConnection, project: ProjectId) -> ProjectResult<Vec<Profile>> {
    let mut profiles = Vec::new();
    for slot in [1, 2] {
        let row = sqlx::query("SELECT slot,revision,name,model,effort,service_revision FROM native_profile_edits LEFT JOIN codex_profile_services USING(project_id,slot,revision) WHERE project_id=? AND slot=? ORDER BY revision DESC LIMIT 1")
            .bind(project.encode()).bind(slot).fetch_optional(&mut *db).await?;
        if let Some(row) = row {
            profiles.push(read(row)?);
        }
    }
    Ok(profiles)
}

async fn save(
    db: &mut SqliteConnection,
    actor: &PasswordSession,
    now: i64,
    catalog: &Catalog,
    project: ProjectId,
    mut profile: Profile,
    key: String,
) -> ProjectResult<()> {
    let digest = Sha256::digest(key.as_bytes());
    let current = catalog.profiles.iter().find(|p| p.slot == profile.slot);
    let previous = profile.revision;
    profile.revision += 1;
    if !profile.valid() {
        return Err(Error::Conflict);
    }
    let row = sqlx::query("SELECT slot,revision,name,model,effort,service_revision FROM native_profile_edits LEFT JOIN codex_profile_services USING(project_id,slot,revision) WHERE project_id=? AND user_id=? AND request_key=?")
        .bind(project.encode()).bind(&actor.user).bind(digest.as_slice()).fetch_optional(&mut *db).await?;
    if let Some(row) = row {
        if read(row)? != profile {
            return Err(Error::Key);
        }
        if current != Some(&profile) {
            return Err(Error::Conflict);
        }
        return Ok(());
    }
    if current.map_or(0, |p| p.revision) != previous {
        return Err(Error::Conflict);
    }
    one(sqlx::query("INSERT INTO native_profile_edits(project_id,slot,revision,adapter,name,model,effort,user_id,device_id,server_id,request_key,recorded_at)
        VALUES(?,?,?,'codex',?,?,?,?,?,?,?,?)")
        .bind(project.encode()).bind(profile.slot).bind(profile.revision)
        .bind(profile.name).bind(profile.model).bind(profile.effort).bind(&actor.user)
        .bind(actor.binding.device.as_slice()).bind(&catalog.grant.server).bind(digest.as_slice()).bind(now)
        .execute(&mut *db).await?.rows_affected())?;
    one(sqlx::query("INSERT INTO codex_profile_services(project_id,slot,revision,service_revision) VALUES (?,?,?,?)")
        .bind(project.encode()).bind(profile.slot).bind(profile.revision).bind(profile.service_revision.unwrap_or(1))
        .execute(db).await?.rows_affected())?;
    Ok(())
}

pub(super) async fn finish(
    db: &mut SqliteConnection,
    actor: &PasswordSession,
    now: i64,
    grant: Grant,
    observation: Observation,
) -> ProjectResult<Catalog> {
    if observation.grant != grant {
        return Err(Error::Conflict);
    }
    let mut catalog = Catalog {
        provider: match observation.request {
            Request::Agent(provider) | Request::Native(_, Intent::Inspect(provider, _)) => provider,
            _ => Provider::Codex,
        },
        agy_agents: observation.agy_agents,
        grok_host: observation.grok_host.filter(|_| {
            grant.manage
                && matches!(
                    observation.request,
                    Request::Native(_, Intent::Inspect(crate::domain::native::Provider::Grok, _))
                )
        }),
        workspace_tools: observation.workspace_tools,
        grant,
        directory: observation.directory,
        probe: observation.probe,
        profiles: Vec::new(),
    };
    if let Request::Native(project, intent) = observation.request {
        let probe = catalog.probe.as_ref().ok_or(Failure::InvalidState)?;
        if catalog.provider.profile_slots() {
            catalog.profiles = profiles(db, project).await?;
        }
        match intent {
            Intent::Inspect(..) => (),
            Intent::Select(_, profile) => {
                if !profile.matches_selection(&catalog.profiles) || !profile.supported(probe) {
                    return Err(Error::Conflict);
                }
            }
            Intent::Save(_, profile, key) => {
                if !profile.supported(probe) {
                    return Err(Error::Conflict);
                }
                save(db, actor, now, &catalog, project, profile, key).await?;
                catalog.profiles = profiles(db, project).await?;
            }
        }
    }
    Ok(catalog)
}
