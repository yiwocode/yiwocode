//! Password and second-factor decisions. Resource authorization remains a separate gate.
use super::authorization::Role;

/// Origin of the candidate login, established by the server interface.
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Client {
    Web,
    Cli,
}

/// Trusted service-side device context. A device label is not authentication.
#[derive(Clone, Copy, PartialEq, Eq)]
pub struct Binding {
    pub client: Client,
    pub device: [u8; 16],
}

/// Deployment policy selected by the trusted server, never by a login request.
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Exposure {
    Local,
    Public,
}

/// A request to enroll can only narrow a successful password login.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum LoginIntent {
    SignIn,
    EnrollMfa,
}

/// State after the password check. No bearer or refresh credential is issued here.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Next {
    Authenticated,
    VerifyMfa,
    ChangePassword,
    EnrollMfa,
}

/// Requested operation at the password gate, before proof and resource checks.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Action {
    VerifyMfa,
    ReauthenticatePassword,
    ChangePassword,
    ReauthenticateEnrollment,
    ReauthenticateSettings,
    ReauthenticateManagement,
    EnrollMfa,
    VerifyEnrollment,
    BusinessRead,
    Refresh,
    SocketTicket,
}

impl Next {
    pub(crate) fn permits(self, action: Action) -> bool {
        match self {
            Self::ChangePassword => matches!(
                action,
                Action::ReauthenticatePassword | Action::ChangePassword
            ),
            Self::EnrollMfa => matches!(
                action,
                Action::ReauthenticateEnrollment | Action::EnrollMfa | Action::VerifyEnrollment
            ),
            Self::VerifyMfa => action == Action::VerifyMfa,
            Self::Authenticated => action != Action::VerifyMfa,
        }
    }

    pub(crate) fn lifetime(self) -> i64 {
        match self {
            Self::Authenticated => 900,
            Self::VerifyMfa | Self::ChangePassword | Self::EnrollMfa => 300,
        }
    }
}

#[derive(PartialEq, Eq, Clone)]
pub(crate) struct Policy {
    pub(crate) temporary_until: Option<i64>,
    pub(crate) consumed_at: Option<i64>,
    pub(crate) disabled: bool,
    pub(crate) role: Role,
    pub(crate) has_factor: bool,
    pub(crate) enroll_required: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Denial {
    Invalid,
    Expired,
    Used,
    Disabled,
    Changed,
    Throttled,
}

impl Policy {
    pub(crate) fn after_password(&self, now: i64, intent: LoginIntent) -> Result<Next, Denial> {
        let next = self.decide(now)?;
        if self.has_factor {
            return Ok(Next::VerifyMfa);
        }
        if next == Next::Authenticated && intent == LoginIntent::EnrollMfa {
            return Ok(Next::EnrollMfa);
        }
        Ok(next)
    }

    pub(crate) fn decide(&self, now: i64) -> Result<Next, Denial> {
        if self.disabled {
            return Err(Denial::Disabled);
        }
        if self.consumed_at.is_some() {
            return Err(Denial::Used);
        }
        if let Some(until) = self.temporary_until {
            if now >= until {
                return Err(Denial::Expired);
            }
            return Ok(Next::ChangePassword);
        }
        if self.enroll_required {
            return Ok(Next::EnrollMfa);
        }
        Ok(Next::Authenticated)
    }
}

/// The only action a recent authentication can authorize.
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Purpose {
    Password,
    MfaEnroll,
    Settings,
    Role,
    Disable,
    RevokeDevice,
}

impl Purpose {
    pub(crate) fn deadline(self, now: i64, login_deadline: i64) -> i64 {
        now.saturating_add(300).min(login_deadline)
    }

    pub(crate) fn action(self) -> Action {
        match self {
            Self::Password => Action::ReauthenticatePassword,
            Self::MfaEnroll => Action::ReauthenticateEnrollment,
            Self::Settings => Action::ReauthenticateSettings,
            Self::Role | Self::Disable | Self::RevokeDevice => Action::ReauthenticateManagement,
        }
    }
}

/// Refresh never extends the original login's absolute lifetime.
pub(crate) const FAMILY_LIFETIME: i64 = 30 * 24 * 60 * 60;

impl Policy {
    pub(crate) fn can_recover_admin(&self) -> bool {
        self.role.is_admin() && !self.disabled
    }

    pub(crate) fn can_read_audit(&self) -> bool {
        self.role.is_admin()
    }

    pub(crate) fn can_manage_devices(&self, actor: &str, owner: &str) -> bool {
        self.role.is_admin() || actor == owner
    }

    // A verified device remains eligible across changes in listener exposure.
    pub(crate) fn permits_device(&self, now: i64, _exposure: Exposure) -> bool {
        self.decide(now) == Ok(Next::Authenticated)
    }
}
