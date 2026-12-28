//! A slot follows its ACP process through opening or verified restore,
//! dispatch and idle time until explicit archive, exit or failure.
use super::{Error, Live, Preparing, ProjectResult, SessionId, Store};
use crate::{MockLimits, domain::settings::Settings, infrastructure::login::coding::Pool};
use std::sync::Arc;

impl Pool {
    /// A resident ACP peer already owns its slot. All other launches
    /// compete for the remainder, including work accepted before an open.
    pub(in crate::infrastructure::login) async fn slots_full(
        &self,
        db: &mut sqlx::SqliteConnection,
        limits: MockLimits,
        admission: bool,
        opening: bool,
    ) -> ProjectResult<bool> {
        let reserved = self.acp.iter().filter(|s| s.strong_count() != 0).count();
        if reserved == 0 && !opening {
            return Ok(false);
        }
        let policy = crate::infrastructure::login::settings::current(db).await?;
        let available = i64::from(limits.resolve(&policy).residents()) - reserved as i64;
        if available <= 0 {
            return Ok(true);
        }
        let used: i64 = sqlx::query_scalar(
            "SELECT count(*) FROM (SELECT 1 FROM outbox o JOIN commands c USING(command_id)
              JOIN active_bindings b ON b.binding_id=c.binding_id AND b.session_id=c.session_id
              WHERE b.namespace IN ('mock-local','codex-native','rpi-native','claude-native','pi-native','grok-native','agy-native')
              AND c.operation NOT IN ('turn.follow_up','turn.steer') AND o.state IN ('claimed','attempting','dispatched')
              UNION ALL SELECT 1 FROM ready_dispatch WHERE ? AND namespace IN ('mock-local','codex-native','rpi-native','claude-native','pi-native','grok-native','agy-native')
              LIMIT ?)"
        ).bind(admission).bind(available).fetch_one(db).await?;
        Ok(used >= available)
    }

    fn other_jobs(&self) -> usize {
        self.active
            .iter()
            .filter(|r| !matches!(r.process, Live::Acp(_)))
            .count()
            + usize::from(
                self.pending
                    .as_ref()
                    .is_some_and(|p| p.target.namespace != "acp-native"),
            )
    }

    pub(in crate::infrastructure::login) fn reserve_acp(
        &mut self,
        limit: u8,
    ) -> ProjectResult<Arc<()>> {
        self.acp.retain(|slot| slot.strong_count() != 0);
        if self.acp.len() + self.other_jobs() >= usize::from(limit) {
            return Err(Error::Busy);
        }
        let slot = Arc::new(());
        self.acp.push(Arc::downgrade(&slot));
        Ok(slot)
    }

    pub(in crate::infrastructure::login) fn track_acp(
        &mut self,
        session: SessionId,
        slot: &Arc<()>,
    ) -> ProjectResult<()> {
        self.acp_sessions
            .retain(|(_, held)| held.strong_count() != 0);
        if self.acp_sessions.iter().any(|(id, _)| *id == session) {
            return Err(Error::Busy);
        }
        self.acp_sessions.push((session, Arc::downgrade(slot)));
        Ok(())
    }

    pub(in crate::infrastructure::login) fn acp_connection(
        &mut self,
        session: SessionId,
        native: &str,
        directory: &std::path::Path,
        model: &str,
    ) -> Option<(
        [u8; 16],
        crate::domain::native::Probe,
        crate::domain::native::AcpObservations,
    )> {
        // Only consume immediately available idle notifications. An active
        // turn owns its reader until it reaches a terminal event.
        if let Some(index) = self.idle.iter().position(|r| r.session == session)
            && let Live::Acp(peer) = &mut self.idle[index].live
            && peer.drain_idle().is_err()
        {
            self.idle.remove(index);
            return None;
        }
        let process = self
            .idle
            .iter()
            .find(|r| r.session == session)
            .map(|r| &r.live)
            .or_else(|| {
                self.active
                    .iter()
                    .find(|r| r.job.session == session)
                    .map(|r| &r.process)
            })?;
        let Live::Acp(peer) = process else {
            return None;
        };
        peer.matches(native, directory, model).then(|| {
            let (generation, probe) = peer.agreement();
            (generation, probe, peer.observations())
        })
    }

    pub(in crate::infrastructure::login) fn release_acp(&mut self, session: SessionId) {
        self.idle
            .retain(|r| r.session != session || !matches!(r.live, Live::Acp(_)));
    }

    pub(super) fn trim(&mut self, policy: &Settings, limits: MockLimits) {
        self.idle.retain(|r| match &r.live {
            Live::Acp(peer) => !peer.exited(),
            _ => !policy.reclaim_idle(
                0,
                r.since.elapsed().as_secs().try_into().unwrap_or(i64::MAX),
            ),
        });
        self.acp.retain(|slot| slot.strong_count() != 0);
        let mut left = usize::from(limits.resolve(policy).residents())
            .saturating_sub(self.acp.len() + self.other_jobs());
        for index in (0..self.idle.len()).rev() {
            if matches!(self.idle[index].live, Live::Acp(_)) {
                continue;
            }
            if left == 0 {
                self.idle.remove(index);
            } else {
                left -= 1;
            }
        }
    }
}

impl Preparing {
    pub(super) async fn check_peer(&self, store: &mut Store) -> Option<usize> {
        let slots = &mut store.4.idle;
        let index = slots.iter().position(|r| r.session == self.job.session)?;
        let Live::Acp(peer) = &mut slots[index].live else {
            return None;
        };
        if peer.revision() != self.target.profile_revision
            || !peer.matches(
                &self.target.thread,
                &self.target.directory,
                &self.target.model,
            )
        {
            return None;
        }
        if peer.drain_idle().is_err() {
            slots.remove(index);
            return None;
        }
        Some(index)
    }
}

#[test]
fn acp_open_reserves_capacity_until_the_process_is_released() {
    let mut pool = Pool::default();
    let Ok(first) = pool.reserve_acp(1) else {
        panic!("first slot")
    };
    assert!(matches!(pool.reserve_acp(1), Err(Error::Busy)));
    let session = SessionId::decode("aabbccddeeff00112233445566778899").unwrap();
    let second = Arc::new(());
    assert!(pool.track_acp(session, &first).is_ok());
    assert!(matches!(pool.track_acp(session, &second), Err(Error::Busy)));
    drop(first);
    assert!(pool.track_acp(session, &second).is_ok());
    assert!(pool.reserve_acp(1).is_ok());
}
