//! Private sessions are created for the authenticated principal. Reads may
//! outlive execution rights, but never project access or session ownership.

use super::{
    Clock, LoginFlow, PasswordSession,
    projects::{Error, ProjectResult, ProjectStore},
};
use crate::domain::attachments::Object;
use crate::domain::authorization::{AttachmentId, SessionId, WorkspaceId};
use crate::domain::profiles::{Launch, Overrides};

pub(crate) struct Create {
    pub workspace: WorkspaceId,
    pub profile: String,
    pub model: Option<String>,
    pub profile_revision: Option<i64>,
    pub overrides: Option<Overrides>,
    pub title: String,
    pub key: String,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum Action {
    Archive,
    Reopen,
    Resume,
}

impl Action {
    pub(crate) fn label(self) -> &'static str {
        match self {
            Self::Archive => "archive",
            Self::Reopen => "reopen",
            Self::Resume => "resume",
        }
    }
}

pub(crate) struct Transition {
    pub session: SessionId,
    pub action: Action,
    pub expected: i64,
    pub key: String,
}

pub(crate) struct Share {
    pub session: SessionId,
    pub target: String,
    pub grant: bool,
    pub control: Option<bool>,
    pub revision: i64,
    pub key: String,
}

pub(crate) struct ObservedChange {
    pub fixture: bool,
    pub seq: i64,
    pub change: crate::domain::changes::Change,
    pub binding: Option<String>,
}

pub(crate) struct TurnPatch {
    pub turn: String,
    pub seq: i64,
    pub binding: String,
    pub files: Vec<(String, String)>,
}

pub(crate) enum Operation {
    TurnChanges(SessionId),
    Changes(SessionId, i64),
    Upload(SessionId, Object, String, Option<i64>),
    LookupUpload(SessionId, String),
    RemoveUpload(SessionId, AttachmentId),
    Download(SessionId, AttachmentId, usize),
    Members(SessionId),
    Share(Share),
    Transition(Transition),
    Create(Create),
    Coding(super::coding::Selection),
    Preview(SessionId, Overrides),
    List {
        workspace: Option<WorkspaceId>,
        after: Option<SessionId>,
        limit: u8,
    },
    Detail(SessionId),
    Recovery(SessionId, Option<super::replay::Page>),
    Display(
        SessionId,
        Option<super::replay::Page>,
        Vec<crate::domain::display::Kind>,
    ),
}

pub(crate) struct Session {
    pub project: Option<crate::domain::authorization::ProjectId>,
    pub id: SessionId,
    pub workspace: WorkspaceId,
    pub title: String,
    pub execution: Option<(String, i64, String)>,
    pub revision: i64,
    pub last_seq: i64,
    pub activity: Option<String>,
    pub archived: bool,
    pub shared_revision: Option<i64>,
}

pub(crate) enum Output {
    TurnChanges(Vec<TurnPatch>, bool),
    Changes(Vec<ObservedChange>, Option<i64>),
    RemovedUpload,
    Attachment {
        session: SessionId,
        id: AttachmentId,
        object: Object,
        offset: Option<usize>,
        created: bool,
    },
    Members(i64, Vec<(String, Option<bool>)>, bool),
    Granted(i64),
    Revoked,
    Changed(Action, i64),
    Created(Session),
    Preview(Launch, bool),
    Detail(Session),
    Recovery(Box<super::replay::Recovery>),
    Listed(Vec<Session>, Option<SessionId>),
}

pub(crate) trait SessionStore:
    super::coding::CodingStore + ProjectStore + super::holds::HoldStore
{
    type Reader: super::native::ReadOnlyAdapter;
    async fn native_reader(
        &mut self,
        actor: &PasswordSession,
        session: SessionId,
        clock: &Clock,
    ) -> ProjectResult<super::native::Target<Self::Reader>>;

    async fn handoff_plan(
        &mut self,
        actor: &PasswordSession,
        query: &super::handoff::Query,
        clock: &Clock,
    ) -> ProjectResult<super::handoff::Plan>;

    async fn input_plan(
        &mut self,
        actor: &PasswordSession,
        query: &super::preflight::Query,
        clock: &Clock,
    ) -> ProjectResult<super::preflight::Plan>;

    async fn sessions(
        &mut self,
        actor: &PasswordSession,
        op: Operation,
        clock: &Clock,
    ) -> ProjectResult<Output>;
}

impl<S: SessionStore> LoginFlow<S> {
    pub(crate) async fn sessions(
        &mut self,
        actor: &PasswordSession,
        op: Operation,
    ) -> ProjectResult<Output> {
        self.require_access(actor, actor.binding)?;
        if let Operation::Create(input) = &op
            && (input.title.trim().is_empty()
                || input.title.chars().count() > 128
                || input.title.chars().any(char::is_control))
        {
            return Err(Error::Invalid);
        }
        let mut out = self.store.sessions(actor, op, &*self.clock).await?;
        if let Output::Recovery(r) = &mut out
            && let Some(frame) = &mut r.display
        {
            frame.progress(&self.samples).ok_or(Error::Invalid)?;
        }
        Ok(out)
    }
}
