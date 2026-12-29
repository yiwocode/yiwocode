//! Each key can start at most one thread. The durable attempt precedes the
//! native write. A lost response cannot create an executable binding.
pub(super) mod forks;
pub(super) mod grok;
mod pi;
use super::{Store, authorization::current_authority, locations, step_up::one};
use crate::{
    application::login::{
        Clock, Failure, PasswordSession,
        coding::{CodingStore, Plan, Selection},
        projects::{Error, ProjectResult},
        sessions::Session,
    },
    domain::{
        authorization::{ProjectId, SessionId},
        login::Exposure,
        native::Provider,
    },
    infrastructure::{
        acp::live::Live as Acp,
        codex::{
            CodexError,
            live::Live as Codex,
            probe::{self, probe},
        },
        coding::Live,
        roots::Parent,
        rpi::live as rpi,
    },
};
use sha2::{Digest, Sha256};
use sqlx::{Connection, Row, SqliteConnection};
use std::{path::PathBuf, time::Instant};

#[derive(PartialEq, Eq)]
pub(crate) struct Target {
    grok_branch: Option<grok::Source>,
    fork: Option<forks::Source>,
    codex_branch: Option<forks::CodexSource>,
    pi_branch: Option<pi::Source>,
    server: String,
    project: Option<ProjectId>,
    pub(super) path: PathBuf,
    identity: String,
    pub(super) model: String,
    effort: String,
    acl: i64,
    provider: Provider,
    pub(super) revision: i64,
}

pub(crate) enum Prepared {
    Codex(Box<Codex>),
    Rpi(std::path::PathBuf),
    Acp(Box<Acp>),
    Pi,
    RpiBranch(Box<rpi::branch::Copy>, PathBuf),
    PiBranch(Box<crate::infrastructure::pi::live::Branch>),
    Agy,
    Grok,
    Claude,
    Clear(Box<crate::infrastructure::claude::live::Clear>),
}

pub(crate) struct Opening {
    id: SessionId,
    target: Target,
    process: Prepared,
}

pub(crate) struct Opened(Opening, String);

pub(super) struct Resident {
    pub session: SessionId,
    pub live: Live,
    pub since: Instant,
}

#[derive(Default)]
pub(super) struct Pool {
    pub(super) acp_sessions: Vec<(SessionId, std::sync::Weak<()>)>,
    pub(super) transfers: Vec<(SessionId, std::sync::Weak<()>)>,
    pub(super) acp: Vec<std::sync::Weak<()>>,
    pub idle: Vec<Resident>,
    pub pending: Option<super::dispatch::coding::Preparing>,
    pub recent_mcp: std::collections::VecDeque<(SessionId, String, i64, Vec<String>)>,
    pub recent_thinking: std::collections::VecDeque<(
        SessionId,
        String,
        crate::domain::display::thinking::Thinking,
    )>,
    pub active: Vec<super::dispatch::coding::Running>,
}

pub(super) fn native_error(e: impl std::error::Error + Send + Sync + 'static) -> Error {
    Failure::Native(Box::new(e)).into()
}

pub(super) fn binding(profile: &str) -> Option<(Provider, &'static str)> {
    match profile {
        "codex" | "codex-1" | "codex-2" => Some((Provider::Codex, "codex-native")),
        "acp" => Some((Provider::Acp, "acp-native")),
        "pi" => Some((Provider::Pi, "pi-native")),
        "agy" => Some((Provider::Agy, "agy-native")),
        "grok" => Some((Provider::Grok, "grok-native")),
        "claude" => Some((Provider::Claude, "claude-native")),
        "rpi" => Some((Provider::Rpi, "rpi-native")),
        _ => None,
    }
}

pub(super) fn namespace(profile: &str) -> Option<&'static str> {
    binding(profile).map(|(_, namespace)| namespace)
}

pub(super) async fn target(
    db: &mut SqliteConnection,
    parent: &std::sync::Arc<Parent>,
    actor: &PasswordSession,
    selection: &Selection,
    now: i64,
    exposure: Exposure,
) -> ProjectResult<Target> {
    let (server, role) = current_authority(db, actor, now, exposure).await?;
    let input = &selection.input;
    let row=sqlx::query("SELECT w.project_id,p.root,p.root_identity,
        coalesce((SELECT max(acl_revision) FROM membership_audit WHERE project_id=p.project_id AND target_id=?),1) AS acl
        FROM workspaces w JOIN projects p USING(project_id)
        WHERE w.workspace_id=? AND p.parent_identity=? AND p.removed=0")
        .bind(&actor.user).bind(input.workspace.encode()).bind(&parent.identity)
        .fetch_optional(&mut *db).await?.ok_or(Error::Missing)?;
    let project = ProjectId::decode(row.try_get("project_id")?).ok_or(Failure::InvalidState)?;
    let grant =
        locations::selected(db, &actor.user, role, project, &input.workspace.encode()).await?;
    if !grant.execute || grant.overlap || grant.id != input.workspace.encode() {
        return Err(Error::Forbidden);
    }
    let model = input.model.as_deref().ok_or(Error::Invalid)?;
    let effort = &selection.effort;
    let slot = match input.profile.as_str() {
        "codex" | "rpi" | "claude" | "pi" | "agy" | "grok" | "acp" => None,
        "codex-1" => Some(1),
        "codex-2" => Some(2),
        _ => return Err(Error::Invalid),
    };
    // A fork can inherit a later session selection. codex_source below
    // verifies the exact effective model and effort against the same binding.
    let service = if let Some(slot) = slot {
        sqlx::query_scalar::<_,i64>("SELECT service_revision FROM native_profile_edits JOIN codex_profile_services USING(project_id,slot,revision)
        WHERE project_id=? AND slot=? AND revision=? AND ((model=? AND effort=?) OR ?)
        AND revision=(SELECT max(revision) FROM native_profile_edits WHERE project_id=? AND slot=?)")
        .bind(project.encode()).bind(slot).bind(input.profile_revision).bind(model).bind(effort).bind(selection.origin.is_some()).bind(project.encode()).bind(slot)
        .fetch_optional(&mut *db).await?.ok_or(Error::Conflict)?
    } else {
        input.profile_revision.ok_or(Error::Invalid)?
    };
    let location = locations::resolve(db, parent, &grant.id).await?;
    location.verify_checkout().map_err(Error::Worktree)?;
    let identity = location.identity;
    let path = parent
        .coding_path(&location.root, &identity)
        .map_err(Error::Worktree)?;
    let is_codex = namespace(&input.profile) == Some("codex-native");
    let codex_branch = if is_codex {
        forks::codex_source(db, actor, selection).await?
    } else {
        None
    };
    let is_grok = input.profile == "grok";
    let grok_branch = if is_grok {
        grok::resolve(db, actor, selection).await?
    } else {
        None
    };
    let (fork, pi_branch) = if is_codex || is_grok {
        (None, None)
    } else if matches!(input.profile.as_str(), "pi" | "rpi") {
        (
            None,
            pi::resolve(db, actor, selection, parent, &path).await?,
        )
    } else {
        (forks::resolve(db, actor, selection).await?, None)
    };
    Ok(Target {
        grok_branch,
        codex_branch,
        fork,
        pi_branch,
        server,
        project: location.managed.map(|_| project),
        path,
        identity,
        model: model.into(),
        effort: effort.clone(),
        acl: row.try_get("acl")?,
        revision: service,
        provider: binding(&input.profile).ok_or(Error::Unsupported)?.0,
    })
}

impl CodingStore for Store {
    type Target = Target;
    type Process = Prepared;
    type Attempt = Opening;
    type Opened = Opened;
    async fn plan(
        &mut self,
        actor: &PasswordSession,
        selection: &Selection,
        clock: &Clock,
    ) -> ProjectResult<Plan<Target>> {
        let exposure = self.exposure();
        let mut tx = self.0.begin().await?;
        let now = clock()?;
        let input = &selection.input;
        let key = Sha256::digest(input.key.as_bytes());
        let expected = target(
            &mut tx,
            self.2.as_ref().ok_or(Error::Missing)?,
            actor,
            selection,
            now,
            exposure,
        )
        .await?;
        if let Some(row)=sqlx::query("SELECT s.*,o.effort,EXISTS(SELECT 1 FROM archived_sessions a WHERE a.session_id=s.session_id) AS archived,NULL AS shared_revision
            FROM sessions s LEFT JOIN coding_opens o USING(session_id) WHERE s.owner_id=? AND s.create_key=?")
            .bind(&actor.user).bind(key.as_slice()).fetch_optional(&mut *tx).await? {
            if row.try_get::<&str,_>("workspace_id")?!=input.workspace.encode() ||
               row.try_get::<&str,_>("title")?!=input.title || row.try_get::<&str,_>("profile_id")?!=input.profile ||
               row.try_get::<Option<i64>,_>("profile_revision")?!=input.profile_revision ||
               row.try_get::<&str,_>("model")?!=expected.model || row.try_get::<Option<&str>,_>("effort")?!=Some(&expected.effort) {
                return Err(Error::Key);
            }
            let mut session=super::sessions::project_row(&row,false)?;
            session.project=expected.project;
            session.execution=Some(sqlx::query_as("SELECT profile_id,profile_revision,model FROM active_coding WHERE session_id=?")
                .bind(session.id.encode()).fetch_one(&mut *tx).await?);
            return Ok(Plan::Existing(Box::new(session)));
        }
        if sqlx::query_scalar::<_, bool>(
            "SELECT EXISTS(SELECT 1 FROM coding_opens WHERE owner_id=? AND create_key=?)",
        )
        .bind(&actor.user)
        .bind(key.as_slice())
        .fetch_one(&mut *tx)
        .await?
        {
            return Err(Error::Conflict);
        }
        tx.commit().await.map_err(super::commit_failure)?;
        Ok(Plan::New(expected))
    }

    async fn prepare(t: &Target) -> ProjectResult<Prepared> {
        let result = match t.provider {
            Provider::Rpi => rpi::probe().await,
            Provider::Acp => {
                return Ok(Prepared::Acp(Box::new(
                    Acp::prepare(&t.path, &t.model, t.revision)
                        .await
                        .map_err(|e| match e {
                            crate::infrastructure::acp::live::Error::Profile => Error::Conflict,
                            other => native_error(other),
                        })?,
                )));
            }
            Provider::Pi => crate::infrastructure::pi::live::probe().await,
            Provider::Agy => crate::infrastructure::agy::live::probe().await,
            Provider::Grok => {
                use crate::infrastructure::grok::live;
                if t.grok_branch.is_some() && !live::options().await.fork {
                    return Err(Error::Conflict);
                }
                live::probe_binding(t.grok_branch.as_ref().map(|s| s.native.as_str())).await
            }
            Provider::Claude => match &t.fork {
                Some(source) => source.inspect(t).await?,
                None => crate::infrastructure::claude::live::probe_new(&t.effort).await,
            },
            Provider::Codex => {
                let mut result = probe().await;
                if t.codex_branch
                    .as_ref()
                    .is_some_and(|source| source.setting.is_some())
                {
                    result.include_codex_selection(&t.model, &t.effort, t.revision);
                }
                result
            }
        };
        if result.status != crate::domain::native::Status::Ready
            || !result.models.iter().any(|m| {
                m.id == t.model
                    && m.efforts.contains(&t.effort)
                    && (!matches!(t.provider, Provider::Pi | Provider::Rpi | Provider::Codex)
                        || m.service_revision.unwrap_or(1) == t.revision)
            })
        {
            return Err(Error::Conflict);
        }
        match t.provider {
            Provider::Acp => Err(Error::Conflict),
            Provider::Pi if t.pi_branch.is_some() => Ok(Prepared::PiBranch(Box::new(
                crate::infrastructure::pi::live::Branch::prepare()
                    .await
                    .map_err(native_error)?,
            ))),
            Provider::Pi => Ok(Prepared::Pi),
            Provider::Agy => Ok(Prepared::Agy),
            Provider::Grok => Ok(Prepared::Grok),
            Provider::Claude => match &t.fork {
                Some(source) if source.clear => Ok(Prepared::Clear(Box::new(
                    crate::infrastructure::claude::live::Clear::prepare(
                        &source.native,
                        &t.path,
                        &t.model,
                        &t.effort,
                    )
                    .await
                    .map_err(native_error)?,
                ))),
                _ => Ok(Prepared::Claude),
            },
            Provider::Rpi if t.pi_branch.is_some() => {
                let source = t.pi_branch.as_ref().ok_or(Failure::InvalidState)?;
                Ok(Prepared::RpiBranch(
                    Box::new(
                        rpi::branch::Copy::prepare(&source.branch, source.position)
                            .await
                            .map_err(native_error)?,
                    ),
                    PathBuf::new(),
                ))
            }
            Provider::Rpi => Ok(Prepared::Rpi(std::path::PathBuf::new())),
            Provider::Codex => Ok(Prepared::Codex(Box::new(
                Codex::prepare(t.revision).await.map_err(|e| match e {
                    probe::Error::Protocol(CodexError::Unsupported) => Error::Conflict,
                    other => native_error(other),
                })?,
            ))),
        }
    }

    async fn begin(
        &mut self,
        actor: &PasswordSession,
        selection: &Selection,
        expected: Target,
        mut process: Prepared,
        limits: crate::MockLimits,
        clock: &Clock,
    ) -> ProjectResult<Opening> {
        let exposure = self.exposure();
        let mut tx = self.0.begin_with("BEGIN IMMEDIATE").await?;
        let now = clock()?;
        if target(
            &mut tx,
            self.2.as_ref().ok_or(Error::Missing)?,
            actor,
            selection,
            now,
            exposure,
        )
        .await?
            != expected
        {
            return Err(Error::Conflict);
        }
        let acp = matches!(process, Prepared::Acp(_));
        if (acp || matches!(process, Prepared::Codex(_)))
            && self.4.slots_full(&mut tx, limits, true, acp).await?
        {
            return Err(Error::Busy);
        }
        let slot = if acp {
            let policy = super::settings::current(&mut tx).await?;
            let budget = limits.resolve(&policy).residents();
            Some(self.4.reserve_acp(budget)?)
        } else {
            None
        };
        let input = &selection.input;
        let key = Sha256::digest(input.key.as_bytes());
        let raw:String=sqlx::query_scalar("INSERT INTO coding_opens(session_id,owner_id,device_id,create_key,
             workspace_id,profile_id,profile_revision,model,effort,acl_revision,attempted_at)
             SELECT lower(hex(randomblob(16))),?,?,?,?,?,?,?,?,?,?
             WHERE NOT EXISTS(SELECT 1 FROM coding_opens WHERE owner_id=? AND create_key=?)
             AND NOT EXISTS(SELECT 1 FROM sessions WHERE owner_id=? AND create_key=?) RETURNING session_id")
            .bind(&actor.user).bind(actor.binding.device.as_slice()).bind(key.as_slice()).bind(input.workspace.encode())
            .bind(&input.profile).bind(input.profile_revision).bind(&expected.model).bind(&expected.effort).bind(expected.acl).bind(now)
            .bind(&actor.user).bind(key.as_slice()).bind(&actor.user).bind(key.as_slice())
            .fetch_optional(&mut *tx).await?.ok_or(Error::Conflict)?;
        let id = SessionId::decode(&raw).ok_or(Failure::InvalidState)?;
        tx.commit().await.map_err(super::commit_failure)?;
        match &mut process {
            Prepared::Codex(live) => {
                if let Some(source) = &expected.codex_branch {
                    live.fork(
                        &expected.path,
                        &expected.model,
                        &source.thread,
                        &source.turn,
                    )
                    .await
                } else {
                    live.open(&expected.path, &expected.model, None).await
                }
                .map_err(native_error)?;
            }
            Prepared::Acp(live) => {
                let slot = slot.ok_or(Failure::InvalidState)?;
                self.4.track_acp(id, &slot)?;
                live.open(slot).await.map_err(native_error)?;
            }
            Prepared::Clear(live) => live.send().await.map_err(native_error)?,
            Prepared::PiBranch(copy) => {
                let source = expected.pi_branch.as_ref().ok_or(Failure::InvalidState)?;
                let destination = self.2.as_ref().ok_or(Error::Missing)?.pi_sessions(id);
                copy.send(&source.branch, source.position, &destination)
                    .await
                    .map_err(native_error)?;
            }
            Prepared::Pi | Prepared::Grok | Prepared::Agy | Prepared::Claude => (),
            Prepared::RpiBranch(_, dir) | Prepared::Rpi(dir) => {
                *dir = self.2.as_ref().ok_or(Error::Missing)?.rpi_sessions(id)
            }
        }
        Ok(Opening {
            id,
            target: expected,
            process,
        })
    }

    async fn observe(mut attempt: Opening) -> ProjectResult<Opened> {
        let t = &attempt.target;
        let thread = match &mut attempt.process {
            Prepared::Codex(live) => live.opened().await.map_err(native_error)?,
            Prepared::Acp(live) => live.opened().await.map_err(native_error)?,
            Prepared::RpiBranch(copy, dir) => copy.materialize(dir).await.map_err(native_error)?,
            Prepared::PiBranch(copy) => {
                let source = t.pi_branch.as_ref().ok_or(Failure::InvalidState)?;
                copy.observe(&source.branch.id)
                    .await
                    .map_err(native_error)?
            }
            Prepared::Pi => {
                crate::infrastructure::pi::live::create(&t.path, &t.model, &t.effort, t.revision)
                    .await
                    .map_err(native_error)?
            }
            Prepared::Grok => crate::infrastructure::grok::live::create(
                &t.path,
                &t.model,
                &t.effort,
                t.grok_branch
                    .as_ref()
                    .map(|s| (s.native.clone(), s.digest.clone())),
            )
            .await
            .map_err(native_error)?,
            Prepared::Agy => crate::infrastructure::agy::live::create(
                &t.path, &t.server, &t.model, &t.effort, t.revision,
            )
            .await
            .map_err(native_error)?,
            Prepared::Clear(live) => live
                .observe(&t.path, &t.model, &t.effort)
                .await
                .map_err(native_error)?,
            Prepared::Claude => {
                crate::infrastructure::claude::live::binding().map_err(native_error)?
            }
            // RPi writes no history until the first prompt. Verify the native
            // identity now, then recheck it on a fresh process at dispatch.
            Prepared::Rpi(dir) => {
                rpi::Live::open(&t.path, dir, &t.model, &t.effort, t.revision, None, None)
                    .await
                    .map_err(native_error)?
                    .native_id()
                    .to_owned()
            }
        };
        Ok(Opened(attempt, thread))
    }

    async fn bind(
        &mut self,
        actor: &PasswordSession,
        selection: Selection,
        opened: Opened,
        clock: &Clock,
    ) -> ProjectResult<Session> {
        let Opened(
            Opening {
                id,
                target: expected,
                process,
            },
            thread,
        ) = opened;
        let exposure = self.exposure();
        let mut tx = self.0.begin_with("BEGIN IMMEDIATE").await?;
        let now = clock()?;
        if target(
            &mut tx,
            self.2.as_ref().ok_or(Error::Missing)?,
            actor,
            &selection,
            now,
            exposure,
        )
        .await?
            != expected
        {
            return Err(Error::Conflict);
        }
        let row=sqlx::query("INSERT INTO sessions(session_id,owner_id,workspace_id,title,profile_id,profile_revision,model,created_at,create_key)
            SELECT session_id,owner_id,workspace_id,?,profile_id,profile_revision,model,?,create_key
            FROM coding_opens WHERE session_id=? AND owner_id=? AND device_id=?
            RETURNING session_id,workspace_id,title,profile_id,profile_revision,model,revision,last_seq,0 AS archived,NULL AS shared_revision")
            .bind(&selection.input.title).bind(now).bind(id.encode()).bind(&actor.user).bind(actor.binding.device.as_slice()).fetch_one(&mut *tx).await?;
        let mut session = super::sessions::project_row(&row, true)?;
        session.project = expected.project;
        one(sqlx::query("INSERT INTO bindings(binding_id,session_id,profile_id,profile_revision,model,namespace,native_id)
            SELECT lower(hex(randomblob(16))),session_id,profile_id,profile_revision,model,?,?
            FROM sessions WHERE session_id=?").bind(namespace(&selection.input.profile).ok_or(Error::Invalid)?).bind(thread).bind(id.encode()).execute(&mut *tx).await?.rows_affected())?;
        if let Some(source) = expected.pi_branch {
            let digest = match &process {
                Prepared::PiBranch(copy) => copy.digest.as_ref(),
                Prepared::RpiBranch(copy, _) => copy.digest.as_ref(),
                _ => None,
            }
            .ok_or(Failure::InvalidState)?;
            sqlx::query("INSERT INTO pi_branches(session_id,command_id,source_revision,position,digest) VALUES(?,?,?,?,?)")
                .bind(id.encode()).bind(source.command).bind(source.revision)
                .bind(source.position).bind(digest).execute(&mut *tx).await?;
        }
        if let Some(source) = expected.codex_branch {
            one(sqlx::query(
                "INSERT INTO codex_forks(session_id,command_id,source_revision,setting_command) VALUES(?,?,?,?)",
            )
            .bind(id.encode())
            .bind(source.command)
            .bind(source.revision)
            .bind(source.setting)
            .execute(&mut *tx)
            .await?
            .rows_affected())?;
        }
        if let Some(source) = expected.grok_branch {
            one(sqlx::query(
                "INSERT INTO grok_forks(session_id,command_id,source_revision) VALUES(?,?,?)",
            )
            .bind(id.encode())
            .bind(source.command)
            .bind(source.revision)
            .execute(&mut *tx)
            .await?
            .rows_affected())?;
        }
        if let Some(source) = expected.fork {
            sqlx::query(
                "INSERT INTO claude_forks(session_id,command_id,source_revision,cleared) VALUES(?,?,?,?)",
            )
            .bind(id.encode())
            .bind(source.command)
            .bind(source.revision)
            .bind(source.clear)
            .execute(&mut *tx)
            .await?;
        }
        one(sqlx::query("INSERT INTO session_creation_audit(session_id,event_id,request_id,recorded_at,server_id,user_id,device_id,action,outcome,reason)
            VALUES(?,randomblob(16),randomblob(16),?,?,?,?,'session.create','success','private')")
            .bind(id.encode()).bind(now).bind(expected.server).bind(&actor.user).bind(actor.binding.device.as_slice())
            .execute(&mut *tx).await?.rows_affected())?;
        tx.commit().await.map_err(super::commit_failure)?;
        let resident = match process {
            Prepared::Codex(live) => Some(Live::Codex(live)),
            Prepared::Acp(live) => Some(Live::Acp(live)),
            _ => None,
        };
        if let Some(live) = resident {
            self.4.idle.push(Resident {
                session: id,
                live,
                since: Instant::now(),
            });
        }
        Ok(session)
    }

    async fn poll_coding(
        &mut self,
        clock: &Clock,
        limits: crate::MockLimits,
    ) -> ProjectResult<(bool, bool)> {
        super::dispatch::coding::poll(self, clock, limits).await
    }
}
