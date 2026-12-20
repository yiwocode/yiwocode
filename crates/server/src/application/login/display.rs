//! One authorized replacement per subscriber. Only the trusted coordinator
//! holds source identities, process handles and connection-local tickets.
use super::{
    LoginFlow, PasswordSession, SessionScope,
    projects::Error as ProjectError,
    replay::{Data, EPOCH},
    sessions::{Operation, Output, SessionStore},
};
use crate::domain::{
    authorization::SessionId,
    display::{Item, Kind, MAX, project},
};
use std::sync::Arc;

/// Redacted stream errors. Discard the subscription on any error.
#[derive(thiserror::Error)]
pub enum DisplayError {
    #[error("display authorization unavailable")]
    Access(#[source] Box<dyn std::error::Error + Send + Sync>),
    #[error("display subscription closed")]
    Closed,
    #[error("invalid display projection")]
    Invalid,
}
impl std::fmt::Debug for DisplayError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        std::fmt::Display::fmt(self, f)
    }
}
impl From<ProjectError> for DisplayError {
    fn from(error: ProjectError) -> Self {
        Self::Access(Box::new(error))
    }
}
type Result<T> = std::result::Result<T, DisplayError>;

#[derive(Clone, PartialEq)]
struct Anchor {
    server: String,
    epoch: &'static str,
    session: SessionId,
    last_transition: i64,
    owner_access_loss: i64,
    binding: String,
    profile: String,
    revision: i64,
}
#[derive(PartialEq)]
struct Viewer {
    user: String,
    version: i64,
    shared: bool,
    grant: i64,
}
struct Access {
    anchor: Anchor,
    viewer: Viewer,
    high: u64,
}

/// One coordinator-owned active process. Never reuse after a restart,
/// successful switch or change in effective capabilities.
pub struct Channel {
    issuer: Arc<()>,
    anchor: Arc<Anchor>,
}
impl Channel {
    /// Invalidate all previous callbacks before replacing this process.
    pub fn reset(&mut self) {
        self.anchor = Arc::new((*self.anchor).clone());
    }

    /// Current source binding, safe to include in the authorized envelope.
    pub fn binding(&self) -> &str {
        &self.anchor.binding
    }
}

/// Identity captured at subscription acknowledgement. Clones belong to that
/// generation only. Never replace a delayed callback's original ticket.
#[derive(Clone)]
pub struct Ticket(Arc<Generation>);
struct Generation {
    source: Arc<Anchor>,
    viewer: Viewer,
}
impl Ticket {
    /// Attach the original initiator of a trusted operation, never the
    /// recipient, plugin-supplied identity or last speaker.
    pub fn private(&self, item: Item) -> Reading {
        Reading {
            source: self.0.source.clone(),
            audience: Audience::Private(self.0.clone()),
            item,
        }
    }
    /// Explicit platform grant for this field within this process. Never
    /// derive sharing permission from extension content.
    pub fn shared(&self, item: Item) -> Reading {
        Reading {
            source: self.0.source.clone(),
            audience: Audience::Shared,
            item,
        }
    }
    /// Missing provenance is private and cannot match any subscriber.
    pub fn unattributed(&self, item: Item) -> Reading {
        Reading {
            source: self.0.source.clone(),
            audience: Audience::Unknown,
            item,
        }
    }
}

enum Audience {
    Shared,
    Private(Arc<Generation>),
    Unknown,
}
/// One source observation before audience filtering. Keep same-key readings
/// from distinct operations separate until projection.
pub struct Reading {
    source: Arc<Anchor>,
    audience: Audience,
    item: Item,
}

/// Advance only after applying durable events. A receive supplies a complete
/// source snapshot, including independent private entries for all initiators.
pub enum Step<'a> {
    Read,
    Advance {
        ticket: &'a Ticket,
        applied: u64,
    },
    Receive {
        ticket: &'a Ticket,
        serial: u64,
        through_seq: u64,
        readings: &'a [Reading],
    },
}
/// Only Apply denotes a new visible replacement, including an empty clear.
#[derive(Debug, PartialEq, Eq)]
pub enum Change {
    Apply,
    Wait,
    Drop,
    Unchanged,
}
/// Borrowed current view. A pending replacement never changes the visible
/// sequence or items until the durable dependency has been applied.
pub struct Update<'a> {
    pub change: Change,
    pub items: &'a [Item],
    pub serial: Option<u64>,
    pub through_seq: u64,
}

struct Frame {
    serial: u64,
    through: u64,
    items: Vec<Item>,
}
struct Live {
    ticket: Ticket,
    login: Vec<u8>,
    scope: SessionScope,
    kinds: Vec<Kind>,
    applied: u64,
    current: Option<Frame>,
    pending: Option<Frame>,
}

/// One device and one subscription. Never clone or serialize its private state.
#[derive(Default)]
pub struct Subscription(Option<Live>);
impl Subscription {
    /// Copy when enqueueing a callback. A closed stream has no ticket.
    pub fn ticket(&self) -> Option<Ticket> {
        self.0.as_ref().map(|s| s.ticket.clone())
    }
    /// Drop the visible view, pending replacement and serial baseline together.
    pub fn close(&mut self) {
        self.0 = None;
    }
}

impl Live {
    fn step(&mut self, step: Step<'_>, high: u64) -> Result<Change> {
        if self.applied > high {
            return Err(DisplayError::Closed);
        }
        match step {
            Step::Read => Ok(Change::Unchanged),
            Step::Advance {
                ticket,
                applied: seq,
            } => {
                if !Arc::ptr_eq(&ticket.0, &self.ticket.0) {
                    return Ok(Change::Drop);
                }
                if seq < self.applied || seq > high {
                    return Err(DisplayError::Invalid);
                }
                self.applied = seq;
                if self.pending.as_ref().is_some_and(|p| p.through <= seq) {
                    self.current = self.pending.take();
                    return Ok(Change::Apply);
                }
                Ok(Change::Unchanged)
            }
            Step::Receive {
                ticket,
                serial,
                through_seq,
                readings,
            } => {
                if !Arc::ptr_eq(&ticket.0, &self.ticket.0) {
                    return Ok(Change::Drop);
                }
                let latest = self.pending.as_ref().or(self.current.as_ref());
                if latest.is_some_and(|f| serial <= f.serial) {
                    return Ok(Change::Drop);
                }
                // Drop a retired producer before considering its clock or items.
                if readings.len() > 16384 {
                    return Err(DisplayError::Invalid);
                }
                if readings
                    .iter()
                    .any(|r| !Arc::ptr_eq(&r.source, &ticket.0.source))
                {
                    return Ok(Change::Drop);
                }
                if !(1..=MAX).contains(&serial)
                    || through_seq > high
                    || latest.is_some_and(|f| through_seq < f.through)
                {
                    return Err(DisplayError::Invalid);
                }
                let items = project(readings.iter().filter_map(|r| {
                    let allowed = match &r.audience {
                        Audience::Shared => true,
                        Audience::Private(source) => source.viewer == ticket.0.viewer,
                        Audience::Unknown => false,
                    };
                    (allowed && self.kinds.contains(&r.item.kind())).then_some(&r.item)
                }))
                .ok_or(DisplayError::Invalid)?;
                let frame = Frame {
                    serial,
                    through: through_seq,
                    items,
                };
                if through_seq > self.applied {
                    self.pending = Some(frame);
                    return Ok(Change::Wait);
                }
                self.pending = None;
                self.current = Some(frame);
                Ok(Change::Apply)
            }
        }
    }
}

impl<S: SessionStore> LoginFlow<S> {
    async fn display_access(
        &mut self,
        actor: &PasswordSession,
        session: SessionId,
    ) -> Result<Access> {
        let Output::Recovery(r) = self
            .sessions(actor, Operation::Recovery(session, None))
            .await?
        else {
            return Err(DisplayError::Closed);
        };
        let Data::Snapshot {
            archived: false,
            shared,
            binding,
            ..
        } = r.data
        else {
            return Err(DisplayError::Closed);
        };
        let high = u64::try_from(r.high).map_err(|_| DisplayError::Closed)?;
        if high > MAX || r.session != session {
            return Err(DisplayError::Closed);
        }
        Ok(Access {
            anchor: Anchor {
                server: r.server,
                epoch: EPOCH,
                session,
                last_transition: r.last_transition,
                owner_access_loss: r.owner_access_loss,
                binding: binding.binding,
                profile: binding.profile,
                revision: binding.revision,
            },
            viewer: Viewer {
                user: actor.user.clone(),
                version: actor.version,
                shared,
                grant: r.revoked_at,
            },
            high,
        })
    }
    pub(crate) async fn display_channel(
        &mut self,
        actor: &PasswordSession,
        session: SessionId,
    ) -> Result<Channel> {
        let access = self.display_access(actor, session).await?;
        if access.viewer.shared {
            return Err(DisplayError::Closed);
        }
        Ok(Channel {
            issuer: self.issuer.clone(),
            anchor: Arc::new(access.anchor),
        })
    }
    async fn access_channel(
        &mut self,
        actor: &PasswordSession,
        channel: &Channel,
    ) -> Result<Access> {
        if !Arc::ptr_eq(&self.issuer, &channel.issuer) {
            return Err(DisplayError::Closed);
        }
        let access = self.display_access(actor, channel.anchor.session).await?;
        if access.anchor != *channel.anchor {
            return Err(DisplayError::Closed);
        }
        Ok(access)
    }
    pub(crate) async fn subscribe_display(
        &mut self,
        actor: &PasswordSession,
        channel: &Channel,
        kinds: &[Kind],
        applied: u64,
    ) -> Result<Subscription> {
        let access = self.access_channel(actor, channel).await?;
        if applied > access.high
            || kinds.len() > Kind::ALL.len()
            || kinds
                .iter()
                .enumerate()
                .any(|(i, k)| kinds[..i].contains(k))
        {
            return Err(DisplayError::Invalid);
        }
        let ticket = Ticket(Arc::new(Generation {
            source: channel.anchor.clone(),
            viewer: access.viewer,
        }));
        Ok(Subscription(Some(Live {
            ticket,
            login: actor.login_id.clone(),
            scope: actor.scope(),
            kinds: kinds.to_vec(),
            applied,
            current: None,
            pending: None,
        })))
    }

    pub(crate) async fn display<'a>(
        &mut self,
        actor: &PasswordSession,
        channel: &Channel,
        s: &'a mut Subscription,
        step: Step<'_>,
    ) -> Result<Update<'a>> {
        // Take before the read so cancellation, loss of authority or invalid
        // data cannot leave a readable cached frame in the subscription.
        let mut live = s.0.take().ok_or(DisplayError::Closed)?;
        if !live.scope.matches(actor)
            || live.login != actor.login_id
            || !Arc::ptr_eq(&live.ticket.0.source, &channel.anchor)
        {
            return Err(DisplayError::Closed);
        }
        let access = self.access_channel(actor, channel).await?;
        if live.ticket.0.viewer != access.viewer {
            return Err(DisplayError::Closed);
        }
        let change = live.step(step, access.high)?;
        let current = s.0.insert(live).current.as_ref();
        Ok(Update {
            change,
            items: current.map_or(&[], |f| f.items.as_slice()),
            serial: current.map(|f| f.serial),
            through_seq: current.map_or(0, |f| f.through),
        })
    }
}
