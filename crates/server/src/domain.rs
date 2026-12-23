//! Identity rules and administrator password policy.
pub(crate) mod accounts;
pub(crate) mod attachments;
pub(crate) mod authorization;
pub(crate) mod budgets;
pub(crate) mod changes;
pub(crate) mod display;
pub(crate) mod handoff;
pub(crate) mod history;
pub(crate) mod login;
pub(crate) mod native;
pub(crate) mod profiles;
pub(crate) mod recovery;
pub(crate) mod settings;
pub(crate) mod workspace;

use zeroize::Zeroizing;

#[derive(Debug, thiserror::Error)]
pub(crate) enum IdentityError {
    #[error("admin: already initialized")]
    Initialized,
    #[error("admin: passwords do not match")]
    Mismatch,
    #[error("admin: expected 15 to 128 characters without control characters")]
    InvalidPassword,
}

/// Existing accounts or an earlier successful bootstrap permanently close setup.
pub(crate) fn first_admin(
    has_accounts: bool,
    previously_created: bool,
) -> Result<(), IdentityError> {
    if has_accounts || previously_created {
        Err(IdentityError::Initialized)
    } else {
        Ok(())
    }
}

pub(crate) struct Password(Zeroizing<String>);

impl Password {
    pub(crate) fn confirmed(
        value: Zeroizing<String>,
        confirmation: Zeroizing<String>,
    ) -> Result<Self, IdentityError> {
        let password = Self::validate(value)?;
        if password.0 != confirmation {
            return Err(IdentityError::Mismatch);
        }
        Ok(password)
    }

    pub(crate) fn validate(value: Zeroizing<String>) -> Result<Self, IdentityError> {
        if value.len() > 512
            || !(15..=128).contains(&value.chars().count())
            || value.trim().is_empty()
            || value.chars().any(char::is_control)
        {
            return Err(IdentityError::InvalidPassword);
        }
        Ok(Self(value))
    }

    pub(crate) fn bytes(&self) -> &[u8] {
        self.0.as_bytes()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn admin_setup_requires_both_empty_state_and_no_prior_creation() {
        assert!(first_admin(false, false).is_ok());
        for (accounts, previous) in [(true, false), (false, true), (true, true)] {
            assert!(matches!(
                first_admin(accounts, previous),
                Err(IdentityError::Initialized)
            ));
        }
    }

    #[test]
    fn admin_password_limits_count_characters_without_trimming() {
        for (s, accepted) in [
            (" ".repeat(15), false),
            ("a".repeat(14), false),
            ("好".repeat(15), true),
            ("a".repeat(128), true),
            ("a".repeat(129), false),
            ("a\0".repeat(10), false),
        ] {
            let value = Password::confirmed(Zeroizing::new(s.clone()), Zeroizing::new(s.clone()));
            assert_eq!(value.is_ok(), accepted);
            if let Ok(value) = value {
                assert_eq!(value.bytes(), s.as_bytes());
            }
        }
    }
}
