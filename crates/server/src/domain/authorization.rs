//! Point-in-time resource policy. Sharing an execution host still requires mutual trust.

use super::login::Binding;

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Role {
    Admin,
    Member,
    Viewer,
}

/// A listing key, never proof of possession. Each login has an independent ID.
#[derive(Clone, Copy, PartialEq, Eq)]
pub struct DeviceLoginId(pub [u8; 16]);

/// Server-local identifier. Reject noncanonical aliases at the boundary.
#[derive(Clone, Copy, PartialEq, Eq)]
pub struct ProjectId(u128);

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) struct WorkspaceId(u128);

macro_rules! canonical_id {
    ($ty:ty) => {
        impl $ty {
            pub(crate) fn encode(self) -> String {
                format!("{:032x}", self.0)
            }
            pub(crate) fn decode(text: &str) -> Option<Self> {
                let id = Self(u128::from_str_radix(text, 16).ok()?);
                (id.encode() == text).then_some(id)
            }
        }
    };
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) struct AttachmentId(u128);

canonical_id!(AttachmentId);
canonical_id!(ProjectId);
canonical_id!(SessionId);
canonical_id!(WorkspaceId);

#[derive(Clone, Copy, PartialEq, Eq)]
pub struct SessionId(u128);

#[derive(Clone, Copy, PartialEq, Eq)]
pub struct ProfileId(u128);

impl From<u128> for ProjectId {
    fn from(value: u128) -> Self {
        Self(value)
    }
}

impl From<u128> for SessionId {
    fn from(value: u128) -> Self {
        Self(value)
    }
}

impl From<u128> for ProfileId {
    fn from(value: u128) -> Self {
        Self(value)
    }
}

/// Both device and service must allow each required capability.
#[derive(Clone, Copy, Default)]
pub struct Capabilities {
    pub administer: bool,
    pub view: bool,
    pub execute: bool,
    pub approve: bool,
    pub git_write: bool,
    pub share: bool,
}

/// Trusted, current server facts for one principal and at most one project.
/// Use deny-all capabilities or absent relationships for unavailable evidence.
#[derive(Clone, Copy)]
pub struct Grants<'a> {
    pub server: &'a str,
    pub user: &'a str,
    pub login: DeviceLoginId,
    pub binding: Binding,
    pub device: Capabilities,
    pub service: Capabilities,
    /// Present only for the creator or an explicit member.
    pub project: Option<ProjectGrant<'a>>,
}

#[derive(Clone, Copy)]
pub struct ProjectGrant<'a> {
    pub id: ProjectId,
    pub execute: bool,
    pub git_write: bool,
    pub session: Option<SessionGrant>,
    /// Only the profiles needed for this decision, scoped to this project.
    pub profiles: &'a [ProfileGrant],
}

#[derive(Clone, Copy)]
pub struct ProfileGrant {
    pub id: ProfileId,
    pub visible: bool,
    pub execute: bool,
}

#[derive(Clone, Copy)]
pub struct SessionGrant {
    pub id: SessionId,
    /// The actual current binding, never a caller-selected substitute.
    pub profile: ProfileId,
    pub scope: SessionScope,
}

#[derive(Clone, Copy)]
pub enum SessionScope {
    View,
    Control { approve: bool },
    Owner { approve: bool },
}

#[derive(Clone, Copy)]
pub enum Request {
    Administer,
    ReadProject(ProjectId),
    WriteGit(ProjectId),
    ViewProfile(ProjectId, ProfileId),
    UseProfile(ProjectId, ProfileId),
    Session(ProjectId, SessionId, SessionAction),
}

#[derive(Clone, Copy)]
pub enum SessionAction {
    View,
    Subscribe,
    Replay,
    Download,
    Control,
    Enqueue,
    Claim,
    Dispatch,
    Handoff { target: ProfileId },
    Approve,
    Share,
}

impl ProjectGrant<'_> {
    fn profile(&self, id: ProfileId) -> Option<&ProfileGrant> {
        let mut matches = self.profiles.iter().filter(|grant| grant.id == id);
        let grant = matches.next()?;
        matches.next().is_none().then_some(grant)
    }
}

impl Role {
    pub(crate) fn is_admin(self) -> bool {
        self == Self::Admin
    }

    /// Called only after authenticating the subject and matching the grant snapshot.
    pub(crate) fn permits(self, request: Request, grants: &Grants<'_>) -> bool {
        let device = grants.device;
        let service = grants.service;
        let project = grants.project.filter(|_| device.view && service.view);
        let access = |id| project.filter(|p| p.id == id);
        let writer = matches!(self, Self::Admin | Self::Member);
        let can_use = |project: ProjectGrant<'_>, id| {
            writer
                && project.execute
                && device.execute
                && service.execute
                && project.profile(id).is_some_and(|p| p.execute)
        };

        let (project, session_id, action) = match request {
            Request::Administer => {
                return self.is_admin() && device.administer && service.administer;
            }
            Request::ReadProject(id) => return access(id).is_some(),
            Request::WriteGit(id) => {
                return writer
                    && device.git_write
                    && service.git_write
                    && access(id).is_some_and(|p| p.git_write);
            }
            Request::ViewProfile(pid, id) => {
                return access(pid).is_some_and(|p| p.profile(id).is_some_and(|g| g.visible));
            }
            Request::UseProfile(pid, id) => return access(pid).is_some_and(|p| can_use(p, id)),
            Request::Session(pid, id, action) => (access(pid), id, action),
        };
        let Some(project) = project else {
            return false;
        };
        let Some(session) = project.session.filter(|s| s.id == session_id) else {
            return false;
        };
        let control =
            || !matches!(session.scope, SessionScope::View) && can_use(project, session.profile);
        match action {
            SessionAction::View
            | SessionAction::Subscribe
            | SessionAction::Replay
            | SessionAction::Download => true,
            SessionAction::Share => {
                writer
                    && matches!(session.scope, SessionScope::Owner { .. })
                    && device.share
                    && service.share
            }
            SessionAction::Control
            | SessionAction::Enqueue
            | SessionAction::Claim
            | SessionAction::Dispatch => control(),
            SessionAction::Handoff { target } => control() && can_use(project, target),
            SessionAction::Approve => {
                control()
                    && device.approve
                    && service.approve
                    && matches!(
                        session.scope,
                        SessionScope::Control { approve: true }
                            | SessionScope::Owner { approve: true }
                    )
            }
        }
    }
}

#[cfg(test)]
mod tests;
