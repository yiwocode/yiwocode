//! Password-stage decisions. Later proofs and resource checks are separate gates.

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

/// State after the password check. No bearer or refresh credential is issued here.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Next {
    Authenticated,
    ChangePassword,
    EnrollMfa,
}

/// Requested operation at the password gate, before proof and resource checks.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Action {
    ReauthenticatePassword,
    ChangePassword,
    ReauthenticateEnrollment,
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
            Self::Authenticated => true,
        }
    }

    pub(crate) fn lifetime(self) -> i64 {
        match self {
            Self::Authenticated => 900,
            Self::ChangePassword | Self::EnrollMfa => 300,
        }
    }
}

#[derive(PartialEq, Eq, Clone)]
pub(crate) struct Policy {
    pub(crate) temporary_until: Option<i64>,
    pub(crate) consumed_at: Option<i64>,
    pub(crate) disabled: bool,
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
}

impl Purpose {
    pub(crate) fn deadline(self, now: i64, login_deadline: i64) -> i64 {
        now.saturating_add(300).min(login_deadline)
    }

    pub(crate) fn action(self) -> Action {
        match self {
            Self::Password => Action::ReauthenticatePassword,
            Self::MfaEnroll => Action::ReauthenticateEnrollment,
        }
    }
}
