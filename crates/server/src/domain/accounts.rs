//! Account transitions and eligibility of a replacement administrator.

use super::authorization::Role;
use super::login::{Exposure, Policy};

pub(crate) const TEMPORARY_SECONDS: i64 = 24 * 60 * 60;

/// Select existing accounts by stable server ID, never by login name.
#[derive(Clone, Copy)]
pub enum AccountChange<'a> {
    Create {
        name: &'a str,
        role: Role,
    },
    /// Replace an outstanding temporary password, including a lost or consumed one.
    Reissue(&'a str),
    SetRole(&'a str, Role),
    Disable(&'a str),
}

impl AccountChange<'_> {
    pub(crate) fn allowed_for(self, target: &Policy, alternative: bool) -> bool {
        if target.disabled {
            return false;
        }
        match self {
            Self::Create { .. } => false,
            Self::Reissue(_) => target.temporary_until.is_some(),
            Self::SetRole(_, next) => {
                next != target.role && (!target.role.is_admin() || alternative)
            }
            Self::Disable(_) => !target.role.is_admin() || alternative,
        }
    }
}

impl Policy {
    pub(crate) fn usable_admin(&self, now: i64, exposure: Exposure) -> bool {
        self.role.is_admin() && self.permits_device(now, exposure)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn removing_an_administrator_requires_an_eligible_successor() {
        let mut policy = Policy {
            role: Role::Admin,
            temporary_until: None,
            consumed_at: None,
            disabled: false,
            has_factor: false,
            enroll_required: false,
        };
        for change in [
            AccountChange::Disable("id"),
            AccountChange::SetRole("id", Role::Viewer),
        ] {
            assert!(!change.allowed_for(&policy, false));
            assert!(change.allowed_for(&policy, true));
        }
        assert!(policy.usable_admin(1, Exposure::Local));
        assert!(!policy.usable_admin(1, Exposure::Public));
        policy.has_factor = true;
        assert!(policy.usable_admin(1, Exposure::Public));
        policy.temporary_until = Some(100);
        assert!(!policy.usable_admin(1, Exposure::Local));
        assert!(!policy.usable_admin(100, Exposure::Local));
        policy.consumed_at = Some(10);
        assert!(!policy.usable_admin(11, Exposure::Local));
    }
}
