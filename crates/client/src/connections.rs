//! A connection is immutable. Renaming or retargeting requires removal.
//! The serializable directory never contains credentials or workspace state.

mod drafts;

use crate::Error;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::net::SocketAddr;
use zeroize::Zeroizing;

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
/// Immutable operator-supplied endpoint and account pin.
pub struct Target {
    name: String,
    address: SocketAddr,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) tls: Option<crate::tls::Trust>,
    server_id: String,
    account: String,
    #[serde(skip)]
    state: SessionState,
}

#[derive(Default)]
struct SessionState {
    drafts_loaded: bool,
    managed: bool,
    token: Option<Zeroizing<String>>,
    views: BTreeMap<(String, String), View>,
    positions: BTreeMap<String, Position>,
    seen: BTreeMap<String, u64>,
}

// Transient preferences only, never the readings or the raw item IDs.
#[derive(Clone, Default)]
pub(crate) struct DisplayLayout {
    pub order: Vec<u64>,
    pub hidden: Vec<u64>,
}

#[derive(Clone, Default)]
pub(crate) struct Position {
    pub display: DisplayLayout,
    pub anchor: Option<String>,
    pub selected: Option<String>,
    pub delivery: Option<(String, Delivery)>,
    pub pi_delivery: Option<Box<PiDelivery>>,
    pub earlier_pi: Vec<PiDelivery>,
    pub answer: Option<DeferredReply>,
    pub drafts: Option<Box<SessionDrafts>>,
    pub context: crate::inputs::composer::Context,
    pub uncertain: Option<Box<UncertainTurn>>,
    pub file_review: Option<(crate::review::Query, usize, usize)>,
    pub review: Option<(crate::review::Query, usize, usize)>,
    pub caret: Option<usize>,
    pub expanded: bool,
    pub reading: Option<Reading>,
    pub tools_reading: Option<Reading>,
    pub scope: Option<RoomScope>,
}

// Pinned to one authenticated connection. A host change or replaced binding
// invalidates any saved selections, even if a stale session ID still matches.
#[derive(Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct RoomScope {
    #[serde(default)]
    pub draft_reset: u64,
    pub epoch: String,
    pub session: String,
    pub binding: String,
    pub profile: String,
    pub revision: u64,
    pub host: Option<String>,
    pub root: Option<String>,
    pub model: Option<String>,
    pub effort: Option<String>,
}

#[derive(Clone, Debug)]
pub(crate) struct Reading {
    pub item: String,
    pub row: usize,
    pub through: u64,
    pub offset: usize,
}

impl Position {
    pub(crate) fn restrict(&mut self) {
        *self = Self {
            display: std::mem::take(&mut self.display),
            anchor: self.anchor.take(),
            scope: self.scope.take(),
            ..Self::default()
        };
    }
}

#[derive(Clone)]
pub(crate) struct DeferredReply {
    pub turn: String,
    pub prompt: String,
    pub text: String,
}

#[derive(Clone, Copy, PartialEq, Debug)]
pub(crate) enum Delivery {
    Queue,
    Steer,
    FollowUp,
    Changed,
}

// Admission is provisional until the Pi receiver consumes or removes the
// exact live input. Persist separately from editable drafts on disconnect.
#[derive(Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct PiDelivery {
    #[serde(default)]
    pub admitted: bool,
    pub request: String,
    pub turn: String,
    pub revision: u64,
    pub follow_up: bool,
    pub text: String,
    #[serde(skip)]
    pub checked: Option<(u64, bool)>,
    #[serde(skip)]
    pub missing: bool,
}

// A lost response is reconciled by reading this command, never by posting again.
#[derive(Clone)]
pub(crate) struct UncertainTurn {
    pub control: Option<(&'static str, Option<String>)>,
    pub request: String,
    pub revision: u64,
    pub message: Option<(String, crate::inputs::composer::Context)>,
}

// Only in the authenticated connection's memory, including while away from a room.
#[derive(Clone)]
pub(crate) struct SessionDrafts {
    pub epoch: String,
    pub binding: String,
    pub submitted: Option<SubmittedDraft>,
    pub saved: std::collections::VecDeque<(String, crate::inputs::composer::Context)>,
}

#[derive(Clone)]
pub(crate) struct SubmittedDraft {
    pub turn: String,
    pub request: String,
    pub text: String,
    pub context: crate::inputs::composer::Context,
}

#[derive(Default)]
/// Transient per-project, per-session state. Never automatically forward it.
pub struct View {
    /// Unsent text.
    pub draft: String,
    /// Local selections pending confirmation.
    pub attachments: Vec<String>,
    /// Last applied epoch and continuous sequence.
    pub cursor: Option<(String, u64)>,
}

impl Target {
    /// Check local syntax only. Obtain the expected server ID from a trusted operator.
    pub fn new(name: &str, url: &str, server: &str, user: &str) -> Result<Self, Error> {
        Self::register(name, url.strip_prefix("http://"), server, user, None)
    }

    pub(crate) fn https(
        name: &str,
        url: &str,
        server: &str,
        user: &str,
        ca: &std::path::Path,
    ) -> Result<Self, Error> {
        let endpoint = url.strip_prefix("https://").ok_or(Error::Usage)?;
        Self::register(
            name,
            Some(endpoint),
            server,
            user,
            Some(crate::tls::Trust::read(ca)?),
        )
    }

    fn register(
        name: &str,
        endpoint: Option<&str>,
        server: &str,
        user: &str,
        tls: Option<crate::tls::Trust>,
    ) -> Result<Self, Error> {
        let target = Self {
            name: name.into(),
            address: endpoint.and_then(|s| s.parse().ok()).ok_or(Error::Usage)?,
            tls,
            server_id: server.into(),
            account: user.to_ascii_lowercase(),
            state: SessionState::default(),
        };
        target.valid().then_some(target).ok_or(Error::Usage)
    }

    pub(crate) fn imported(mut self, account: String, name: String) -> Result<Self, Error> {
        if self.tls.is_none() || !self.valid() {
            return Err(Error::Invalid);
        }
        self.name = name;
        self.account = account.to_ascii_lowercase();
        self.valid().then_some(self).ok_or(Error::Invalid)
    }

    // Copy only the pinned public connection. Never transfer credentials or views.
    pub(crate) fn for_account(&self, name: &str, account: &str) -> Result<Self, Error> {
        let target = Self {
            name: name.into(),
            address: self.address,
            tls: self.tls.clone(),
            server_id: self.server_id.clone(),
            account: account.to_ascii_lowercase(),
            state: SessionState::default(),
        };
        target.valid().then_some(target).ok_or(Error::Invalid)
    }

    fn valid(&self) -> bool {
        fn label(value: &str) -> bool {
            (1..=256).contains(&value.len())
                && value
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b"._-".contains(&b))
        }
        label(&self.name)
            && !self.name.starts_with('-')
            && label(&self.account)
            && self.account == self.account.to_ascii_lowercase()
            && self.server_id.len() == 32
            && self
                .server_id
                .bytes()
                .all(|b| b.is_ascii_hexdigit() && !b.is_ascii_uppercase())
            && (self.address.ip().is_loopback() || self.tls.is_some())
            && !self.address.ip().to_canonical().is_unspecified()
            && !self.address.ip().to_canonical().is_multicast()
            && self.address.port() != 0
            && !matches!(self.address, SocketAddr::V6(v) if v.scope_id() != 0)
    }

    /// Local connection alias.
    pub fn name(&self) -> &str {
        &self.name
    }
    /// Numeric transport socket. Use the full identity for confirmation.
    pub fn address(&self) -> SocketAddr {
        self.address
    }
    pub(crate) fn endpoint(&self) -> String {
        match &self.tls {
            None => self.address.to_string(),
            Some(trust) => format!("https://{}#sha256={}", self.address, trust.fingerprint()),
        }
    }
    /// Normalized ASCII login.
    pub fn account(&self) -> &str {
        &self.account
    }
    /// Expected service identity.
    pub fn server_id(&self) -> &str {
        &self.server_id
    }
    pub(crate) fn managed(&self) -> bool {
        self.state.managed
    }

    /// Full local confirmation string and credential store key.
    pub fn identity(&self) -> String {
        format!("{}/{}@{}", self.server_id, self.account, self.endpoint())
    }
}

/// Exclusive access to the selected target until the borrow ends.
pub struct Session<'a>(&'a mut Target);

impl Session<'_> {
    /// Discard credentials and views without changing the confirmed target.
    /// External credential deletion and remote revocation remain the caller's responsibility.
    pub fn clear(&mut self) {
        self.0.state = SessionState::default();
    }

    /// Access this project's session after authorization. The caller must
    /// revalidate any cached cursor before applying new events.
    pub fn view(&mut self, project: &str, session: &str) -> &mut View {
        self.0
            .state
            .views
            .entry((project.into(), session.into()))
            .or_default()
    }

    pub(crate) fn position(&mut self, session: &str) -> &mut Position {
        self.0
            .state
            .positions
            .entry(session.to_owned())
            .or_default()
    }

    pub(crate) fn has_draft(&self, sid: &str) -> bool {
        self.0
            .state
            .views
            .get(&(String::new(), sid.to_owned()))
            .is_some_and(|view| !view.draft.is_empty())
            || self
                .0
                .state
                .positions
                .get(sid)
                .is_some_and(|p| p.context.active() || p.uncertain.is_some())
    }

    pub(crate) fn seen(&self, sid: &str) -> Option<u64> {
        self.0.state.seen.get(sid).copied()
    }

    pub(crate) fn restrict_session(&mut self, sid: &str) {
        self.0.state.views.remove(&(String::new(), sid.to_owned()));
        if let Some(position) = self.0.state.positions.get_mut(sid) {
            position.restrict();
        }
    }

    pub(crate) fn forget_session(&mut self, sid: &str) {
        self.0.state.positions.remove(sid);
        self.0.state.views.remove(&(String::new(), sid.to_owned()));
        self.0.state.seen.remove(sid);
    }

    pub(crate) fn observe(&mut self, sid: &str, through: u64) {
        self.0.state.seen.insert(sid.to_owned(), through);
    }

    pub(crate) fn retain_sessions(&mut self, visible: &std::collections::HashSet<&str>) {
        let state = &mut self.0.state;
        state.seen.retain(|sid, _| visible.contains(sid.as_str()));
        state
            .positions
            .retain(|sid, _| visible.contains(sid.as_str()));
        state
            .views
            .retain(|(_, sid), _| sid.is_empty() || visible.contains(sid.as_str()));
    }

    pub(crate) fn keep_managed(&mut self, token: Zeroizing<String>) {
        self.keep_in_memory(token);
        self.0.state.managed = true;
    }
    pub(crate) fn keep_in_memory(&mut self, token: Zeroizing<String>) {
        use crate::vault::device;
        if self
            .token()
            .is_some_and(|old| !matches!((device(old), device(&token)), (Ok(a), Ok(b)) if a == b))
        {
            self.clear();
        }
        self.0.state.managed = false;
        self.0.state.token = Some(token);
    }

    /// Only offer the credential to a protected store under its scoped key.
    /// On failure retain it solely in this session and report the failure.
    pub fn remember<E>(
        &mut self,
        token: Zeroizing<String>,
        save: impl FnOnce(&str, &str) -> Result<(), E>,
    ) -> Result<(), E> {
        let result = save(&self.0.identity(), &token);
        self.keep_in_memory(token);
        result
    }

    /// Borrow the current secret. Never print it or reuse it with another target.
    pub fn token(&self) -> Option<&str> {
        self.0.state.token.as_deref().map(String::as_str)
    }
}

#[derive(Default, Serialize)]
/// One device directory. Only connection metadata can be serialized.
pub struct Connections {
    selected: Option<String>,
    connections: Vec<Target>,
}

impl Connections {
    /// List registered targets in insertion order.
    pub fn targets(&self) -> &[Target] {
        &self.connections
    }
    /// Read the current target, if any.
    pub fn selected(&self) -> Option<&Target> {
        self.connections
            .iter()
            .find(|c| Some(&c.name) == self.selected.as_ref())
    }

    /// Register without selecting. Reject invalid, duplicate or excess entries.
    pub fn add(&mut self, target: Target) -> Result<(), Error> {
        if !target.valid()
            || self.connections.len() >= 64
            || self.connections.iter().any(|c| {
                c.name == target.name
                    || (c.server_id == target.server_id && c.account == target.account)
            })
        {
            return Err(Error::Conflict);
        }
        self.connections.push(target);
        Ok(())
    }

    fn confirmed(&self, name: &str, identity: &str) -> Result<usize, Error> {
        self.connections
            .iter()
            .position(|c| c.name == name && c.identity() == identity)
            .ok_or(Error::Conflict)
    }

    /// Change selection only on exact local confirmation. No remote verification.
    pub fn select(&mut self, name: &str, identity: &str) -> Result<(), Error> {
        self.confirmed(name, identity)?;
        self.selected = Some(name.into());
        Ok(())
    }

    /// On exact confirmation drop one local record and its volatile state. No remote logout.
    pub fn remove(&mut self, name: &str, identity: &str) -> Result<(), Error> {
        let index = self.confirmed(name, identity)?;
        self.connections.remove(index);
        if self.selected.as_deref() == Some(name) {
            self.selected = None;
        }
        Ok(())
    }

    pub(crate) fn view(
        &mut self,
        server: &str,
        account: &str,
        project: &str,
        session: &str,
    ) -> Result<&mut View, Error> {
        let active = self.session(server, account)?;
        active.token().ok_or(Error::Denied)?;
        Ok(active
            .0
            .state
            .views
            .entry((project.into(), session.into()))
            .or_default())
    }

    /// Call with the identity observed on the authenticated transport.
    /// Reject a mismatch before lending exclusive access to the selected cache.
    pub fn session(&mut self, server: &str, account: &str) -> Result<Session<'_>, Error> {
        self.connections
            .iter_mut()
            .find(|c| {
                Some(&c.name) == self.selected.as_ref()
                    && c.server_id == server
                    && c.account == account
            })
            .map(Session)
            .ok_or(Error::Conflict)
    }

    pub(crate) fn parse(data: &[u8]) -> Result<Self, Error> {
        #[derive(Deserialize)]
        #[serde(deny_unknown_fields)]
        struct Stored {
            selected: Option<String>,
            connections: Vec<Target>,
        }
        let stored: Stored = serde_json::from_slice(data)?;
        let mut checked = Self::default();
        for target in stored.connections {
            checked.add(target).map_err(|_| Error::Invalid)?;
        }
        checked.selected = stored.selected;
        if checked.selected.is_some() && checked.selected().is_none() {
            return Err(Error::Invalid);
        }
        Ok(checked)
    }
}
