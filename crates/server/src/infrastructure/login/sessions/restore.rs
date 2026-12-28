//! Reload one archived native ID. No new binding, prompt, imported items
//! or visible transition until the whole authorized checkpoint matches.
use super::super::coding::{self, Resident};
use super::*;
use crate::{
    MockLimits,
    application::login::{
        coding::Selection,
        sessions::{Action, RestoreStore, Transition},
    },
    infrastructure::{acp::live::Live as Peer, coding::Live, roots::Parent},
};
use std::{sync::Arc, time::Instant};

pub(super) struct Verified;
#[derive(PartialEq, Eq)]
pub(crate) struct Checkpoint {
    target: coding::Target,
    native: String,
    binding: String,
    messages: Vec<String>,
}

async fn history(
    db: &mut SqliteConnection,
    session: &str,
    binding: &str,
) -> ProjectResult<Vec<String>> {
    // Failed admissions without a native attempt do not enter peer history.
    // Require a closed pair for every dispatch, including interrupted work.
    let attempts:i64=sqlx::query_scalar("SELECT count(*) FROM commands c JOIN dispatch_attempts USING(command_id) WHERE c.session_id=?")
        .bind(session).fetch_one(&mut *db).await?;
    if !(1..=64).contains(&attempts) {
        return Err(Error::Unsupported);
    }
    let rows = sqlx::query(
        "SELECT i.turn_id,i.role,i.body,i.complete,t.state,c.binding_id,n.native_turn
        FROM items i JOIN turns t USING(session_id,turn_id)
        JOIN commands c ON c.command_id=t.command_id
        LEFT JOIN coding_turns n ON n.command_id=c.command_id
        WHERE i.session_id=? ORDER BY i.position LIMIT 129",
    )
    .bind(session)
    .fetch_all(&mut *db)
    .await?;
    if rows.len() != attempts as usize * 2 {
        return Err(Error::Conflict);
    }
    let mut seen = std::collections::HashSet::new();
    let mut messages = Vec::with_capacity(rows.len());
    let mut bytes = 0;
    for pair in rows.as_chunks::<2>().0 {
        let turn = pair[0].try_get::<&str, _>("turn_id")?;
        if !seen.insert(turn) {
            return Err(Error::Conflict);
        }
        for (item, role) in pair.iter().zip(["user", "assistant"]) {
            let text: String = item.try_get("body")?;
            bytes += text.len();
            if bytes > 64 * 1024 {
                return Err(Error::Unsupported);
            }
            if !item.try_get::<bool, _>("complete")?
                || item.try_get::<&str, _>("role")? != role
                || item.try_get::<&str, _>("turn_id")? != turn
                || item.try_get::<&str, _>("state")? != "completed"
                || item.try_get::<&str, _>("binding_id")? != binding
                || item.try_get::<Option<&str>, _>("native_turn")?.is_none()
                || text.is_empty()
            {
                return Err(Error::Conflict);
            }
            messages.push(text);
        }
    }
    Ok(messages)
}

impl Access<'_> {
    async fn candidate(
        &self,
        db: &mut SqliteConnection,
        change: &Transition,
        parent: Option<&Arc<Parent>>,
        now: i64,
        exposure: crate::domain::login::Exposure,
    ) -> ProjectResult<Option<Checkpoint>> {
        if change.action != Action::Reopen {
            return Err(Error::Invalid);
        }
        let Some(session) = self.check_transition(db, change).await? else {
            return Ok(None);
        };
        let (profile, revision, model) = session.execution.ok_or(Error::Forbidden)?;
        if profile != "acp" {
            return Ok(None);
        }
        let id = change.session.encode();
        let (native, binding): (String, String) = sqlx::query_as(
            "SELECT b.native_id,b.binding_id FROM active_bindings b
            JOIN active_coding x USING(session_id,profile_id,profile_revision,model)
            WHERE b.session_id=? AND b.namespace='acp-native' AND b.profile_id='acp'
            AND x.owner_id=? AND x.workspace_id=? AND b.model=? AND b.profile_revision=?",
        )
        .bind(&id)
        .bind(&self.actor.user)
        .bind(session.workspace.encode())
        .bind(&model)
        .bind(revision)
        .fetch_optional(&mut *db)
        .await?
        .ok_or(Error::Conflict)?;
        // A connection-local handle is not an ACP session/load selector.
        if !crate::domain::native::peer_id(&native) {
            return Err(Error::Conflict);
        }
        let selection = Selection {
            origin: None,
            input: Create {
                workspace: session.workspace,
                profile,
                profile_revision: Some(revision),
                model: Some(model),
                title: session.title,
                key: change.key.clone(),
                overrides: None,
            },
            effort: "default".into(),
        };
        let target = coding::target(
            db,
            parent.ok_or(Error::Missing)?,
            self.actor,
            &selection,
            now,
            exposure,
        )
        .await?;
        let messages = history(db, &id, &binding).await?;
        Ok(Some(Checkpoint {
            target,
            native,
            binding,
            messages,
        }))
    }
}

// A failed verification cannot change an archive. Keep transport and
// storage failures distinct from a known incompatible peer or transcript.
fn peer_error(error: crate::infrastructure::acp::live::Error) -> Error {
    use crate::infrastructure::acp::live::Error as Native;
    match error {
        Native::Protocol(_) | Native::Profile | Native::Missing => Error::Unsupported,
        other => coding::native_error(other),
    }
}

impl RestoreStore for Store {
    type Checkpoint = Checkpoint;
    type Peer = Box<Peer>;

    async fn checkpoint(
        &mut self,
        actor: &PasswordSession,
        change: &Transition,
        clock: &Clock,
    ) -> ProjectResult<Option<Checkpoint>> {
        let exposure = self.exposure();
        let mut tx = self.0.begin().await?;
        let now = clock()?;
        let (_, role) = current_authority(&mut tx, actor, now, exposure).await?;
        let result = Access {
            actor,
            role,
            fixture: self.3,
        }
        .candidate(&mut tx, change, self.2.as_ref(), now, exposure)
        .await?;
        tx.commit().await.map_err(super::super::commit_failure)?;
        Ok(result)
    }
    async fn connect_peer(plan: &Checkpoint) -> ProjectResult<Box<Peer>> {
        let target = &plan.target;
        Peer::prepare(&target.path, &target.model, target.revision)
            .await
            .map(Box::new)
            .map_err(peer_error)
    }
    async fn load_peer(
        &mut self,
        actor: &PasswordSession,
        change: &Transition,
        plan: &Checkpoint,
        peer: &mut Box<Peer>,
        limits: MockLimits,
        clock: &Clock,
    ) -> ProjectResult<()> {
        if self.checkpoint(actor, change, clock).await?.as_ref() != Some(plan) {
            return Err(Error::Conflict);
        }
        let pool = &mut self.4;
        if pool.idle.iter().any(|r| r.session == change.session)
            || pool.slots_full(&mut self.0, limits, true, true).await?
        {
            return Err(Error::Busy);
        }
        let policy = super::super::settings::current(&mut self.0).await?;
        let slot = pool.reserve_acp(limits.resolve(&policy).residents())?;
        pool.track_acp(change.session, &slot)?;
        peer.load(slot, &plan.native, plan.messages.clone())
            .await
            .map_err(peer_error)
    }
    async fn verify_peer(plan: &Checkpoint, peer: &mut Box<Peer>) -> ProjectResult<()> {
        if peer.opened().await.map_err(peer_error)? != plan.native {
            return Err(Error::Conflict);
        }
        peer.drain_idle().map_err(peer_error)
    }
    async fn activate_peer(
        &mut self,
        actor: &PasswordSession,
        change: Transition,
        plan: Checkpoint,
        peer: Box<Peer>,
        clock: &Clock,
    ) -> ProjectResult<Output> {
        let exposure = self.exposure();
        let mut tx = self.0.begin_with("BEGIN IMMEDIATE").await?;
        let now = clock()?;
        let (server, role) = current_authority(&mut tx, actor, now, exposure).await?;
        let access = Access {
            actor,
            role,
            fixture: self.3,
        };
        if access
            .candidate(&mut tx, &change, self.2.as_ref(), now, exposure)
            .await?
            .as_ref()
            != Some(&plan)
            || !peer.matches(&plan.native, &plan.target.path, &plan.target.model)
        {
            return Err(Error::Conflict);
        }
        let session = change.session;
        let (result, changed) = access
            .transition(&mut tx, &server, now, change, Some(&Verified))
            .await?;
        if !changed {
            return Err(Error::Conflict);
        }
        tx.commit().await.map_err(super::super::commit_failure)?;
        self.4.idle.push(Resident {
            session,
            live: Live::Acp(peer),
            since: Instant::now(),
        });
        Ok(result)
    }
}
