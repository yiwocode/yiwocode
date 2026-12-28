//! Recovery data is scoped to a single authorized read and its commit point.

pub(crate) mod display;
use crate::domain::{authorization::SessionId, display::Kind};

pub(crate) const EPOCH: &str = "initial";

pub(crate) struct Page {
    pub epoch: String,
    pub after: i64,
    pub limit: u8,
}

pub(crate) struct Origin {
    pub turn_model: Option<String>,
    pub actor: String,
    pub client: String,
    pub execution: Option<Execution>,
}

pub(crate) struct Execution {
    pub binding: String,
    pub provider: &'static str,
    pub profile: String,
    pub revision: i64,
}

pub(crate) struct Event {
    pub seq: i64,
    pub timestamp: i64,
    pub body: Option<EventBody>,
}

pub(crate) enum Activity {
    NotDispatched { start_request: String },
    Interaction(String, bool),
    PermissionDenied,
    RateLimited,
    ContextOverflow,
    UnsupportedQuestion,
    ToolName(String),
    ModelRetry,
    Exit(i32),
    Child { id: String, state: Option<String> },
}

pub(crate) struct EventBody {
    pub usage: Option<display::Totals>,
    pub activity: Option<Activity>,
    pub dispatch: Option<(String, String)>,
    pub kind: String,
    pub request: String,
    pub turn: String,
    pub revision: i64,
    pub origin: Origin,
    pub item: Option<String>,
    pub text: Option<String>,
    pub role: Option<String>,
}

pub(crate) struct Item {
    pub turn: String,
    pub id: String,
    pub role: String,
    pub text: String,
    pub origin: Option<Origin>,
}

pub(crate) struct Active {
    pub queue_allowed: bool,
    pub follow_up: bool,
    pub steer: bool,
    pub attempt: Option<super::dispatch::Attempt>,
    pub turn: String,
    pub state: String,
    pub origin: Origin,
}

pub(crate) struct Queued {
    pub text: Option<zeroize::Zeroizing<String>>,
    pub entry: String,
    pub binding: String,
    pub revision: i64,
    pub state: String,
    pub origin: Origin,
}

pub(crate) struct Prompt {
    pub question_count: Option<u8>,
    pub reply_format: Option<yiwocode_protocol::events::snapshot::ReplyFormat>,
    pub id: String,
    pub turn: String,
    pub approval: bool,
    pub detail: Option<String>,
    pub allow: bool,
}

pub(crate) struct Handoff {
    pub target: String,
    pub mode: String,
    pub state: HoldState,
}
pub(crate) enum HoldState {
    Previewed(i64),
    Unknown(String),
}

pub(crate) struct CodingTarget {
    pub host: String,
    pub root: String,
    pub model: String,
    pub effort: String,
}

pub(crate) enum Data {
    Snapshot {
        follow_ups: Vec<super::dispatch::Attempt>,
        prompts: Vec<Prompt>,
        coding: Option<Box<CodingTarget>>,
        queue: Vec<Queued>,
        archived: bool,
        shared: bool,
        handoff: Option<Box<Handoff>>,
        revision: i64,
        binding: Execution,
        active: Option<Box<Active>>,
        open: Vec<Item>,
        recent: Vec<Item>,
    },
    Events {
        after: i64,
        items: Vec<Event>,
    },
}

pub(crate) struct Recovery {
    pub controller: bool,
    pub kinds: Vec<Kind>,
    pub display: Option<display::Frame>,
    pub revision: i64,
    pub last_transition: i64,
    pub owner_access_loss: i64,
    pub revoked_at: i64,
    pub session: SessionId,
    pub server: String,
    pub high: i64,
    pub data: Data,
}
