//! Closed, versioned test profiles. No fixture carries a native launch grant.

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum Fixture {
    #[cfg(all(feature = "rpi-acceptance", target_os = "linux"))]
    Isolated,
    Ready,
    Histories,
    TruncatedHistory,
    BusyHistory,
    UnverifiedHistory,
    MissingExecutable,
    Incompatible,
    Unresponsive,
    MissingLogin,
    UnknownLogin,
    MissingModel,
}

impl Fixture {
    pub(crate) fn has_history(self) -> bool {
        matches!(
            self,
            Self::Histories | Self::TruncatedHistory | Self::BusyHistory | Self::UnverifiedHistory
        )
    }

    pub(crate) fn parse(name: &str) -> Option<Self> {
        match name {
            #[cfg(all(feature = "rpi-acceptance", target_os = "linux"))]
            "isolated-rpc" => Some(Self::Isolated),
            "ready" => Some(Self::Ready),
            "histories" => Some(Self::Histories),
            "histories-truncated" => Some(Self::TruncatedHistory),
            "histories-busy" => Some(Self::BusyHistory),
            "histories-unverified" => Some(Self::UnverifiedHistory),
            "incompatible" => Some(Self::Incompatible),
            "unresponsive" => Some(Self::Unresponsive),
            "missing-executable" => Some(Self::MissingExecutable),
            "missing-login" => Some(Self::MissingLogin),
            "unknown-login" => Some(Self::UnknownLogin),
            "missing-model" => Some(Self::MissingModel),
            _ => None,
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum Profile {
    Mock,
    RpiFixture(Fixture),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Blocked {
    Executable,
    Version,
    Timeout,
    Login,
    VerifyLogin,
    Model,
}

impl Profile {
    pub(crate) const REVISION: i64 = 1;

    pub(crate) fn id(self) -> &'static str {
        match self {
            Self::Mock => "mock",
            #[cfg(all(feature = "rpi-acceptance", target_os = "linux"))]
            Self::RpiFixture(Fixture::Isolated) => "rpi-probe",
            Self::RpiFixture(_) => "rpi-test",
        }
    }

    pub(crate) fn model(self) -> &'static str {
        match self {
            Self::Mock => "deterministic",
            Self::RpiFixture(_) => "model-a",
        }
    }

    /// Catalog readiness only. A real adapter must independently verify host
    /// identity, native login and model access before any external action.
    pub(crate) fn ready(self) -> Result<Self, Blocked> {
        match self {
            #[cfg(all(feature = "rpi-acceptance", target_os = "linux"))]
            Self::RpiFixture(Fixture::Isolated) => Ok(self),
            Self::Mock
            | Self::RpiFixture(
                Fixture::Ready
                | Fixture::Histories
                | Fixture::TruncatedHistory
                | Fixture::BusyHistory
                | Fixture::UnverifiedHistory,
            ) => Ok(self),
            Self::RpiFixture(Fixture::Incompatible) => Err(Blocked::Version),
            Self::RpiFixture(Fixture::Unresponsive) => Err(Blocked::Timeout),
            Self::RpiFixture(Fixture::MissingExecutable) => Err(Blocked::Executable),
            Self::RpiFixture(Fixture::MissingLogin) => Err(Blocked::Login),
            Self::RpiFixture(Fixture::UnknownLogin) => Err(Blocked::VerifyLogin),
            Self::RpiFixture(Fixture::MissingModel) => Err(Blocked::Model),
        }
    }
}

pub(crate) struct Catalog {
    pub(crate) fixture: Option<Fixture>,
}

impl Catalog {
    pub(crate) fn profiles(&self) -> impl Iterator<Item = Profile> {
        std::iter::once(Profile::Mock).chain(self.fixture.map(Profile::RpiFixture))
    }

    pub(crate) fn find(&self, id: &str, model: &str) -> Option<Profile> {
        self.profiles()
            .find(|profile| profile.id() == id && profile.model() == model)
    }
}

/// A project alias cannot shadow a host profile or specify a program path.
#[derive(PartialEq, Eq)]
pub(crate) struct Alias(String);

impl Alias {
    pub(crate) fn parse(value: String) -> Option<Self> {
        let suffix = value.strip_prefix("mock-")?;
        ((1..=24).contains(&suffix.len())
            && suffix
                .bytes()
                .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit()))
        .then_some(Self(value))
    }

    pub(crate) fn id(&self) -> &str {
        &self.0
    }
}

/// Closed host presets. Neither a process environment nor a credential is
/// accepted from a client. The in-process receiver is the only allowed target.
#[derive(Clone, Copy, Default, PartialEq, Eq)]
pub(crate) struct Launch {
    compact: bool,
    alternate: bool,
    high: bool,
}

impl Launch {
    pub(crate) fn resolve(executable: &str, model: &str, environment: &str) -> Option<Self> {
        if executable != "mock" {
            return None;
        }
        Some(Self {
            compact: compact(model)?,
            high: false,
            alternate: match environment {
                "standard" => false,
                "alternate" => true,
                _ => return None,
            },
        })
    }

    pub(crate) fn model(self) -> &'static str {
        if self.compact {
            "compact"
        } else {
            "deterministic"
        }
    }

    pub(crate) fn apply(self, settings: Overrides) -> Self {
        Self {
            compact: settings.compact.unwrap_or(self.compact),
            high: settings.high.unwrap_or(self.high),
            ..self
        }
    }

    pub(crate) fn reasoning(self) -> &'static str {
        if self.high { "high" } else { "low" }
    }

    pub(crate) fn environment(self) -> &'static str {
        if self.alternate {
            "alternate"
        } else {
            "standard"
        }
    }
}

fn compact(model: &str) -> Option<bool> {
    match model {
        "deterministic" => Some(false),
        "compact" => Some(true),
        _ => None,
    }
}

/// Only these two options can change on a Mock invocation. Neither a
/// workspace grant nor the profile's environment can be widened here.
#[derive(Clone, Copy, Default, PartialEq, Eq)]
pub(crate) struct Overrides {
    compact: Option<bool>,
    high: Option<bool>,
}

impl Overrides {
    pub(crate) fn parse(model: Option<&str>, reasoning: Option<&str>) -> Option<Self> {
        Some(Self {
            compact: match model {
                Some(value) => Some(compact(value)?),
                None => None,
            },
            high: match reasoning {
                Some("high") => Some(true),
                Some("low") => Some(false),
                Some(_) => return None,
                None => None,
            },
        })
    }

    pub(crate) fn model(self) -> Option<&'static str> {
        self.compact.map(|_| Launch::default().apply(self).model())
    }

    pub(crate) fn reasoning(self) -> Option<&'static str> {
        self.high.map(|_| Launch::default().apply(self).reasoning())
    }
}

pub(crate) struct Managed {
    pub alias: Alias,
    pub name: String,
    pub launch: Launch,
    pub revision: i64,
    pub edit: i64,
}

pub(crate) fn valid_name(name: &str) -> bool {
    !name.trim().is_empty() && name.chars().count() <= 128 && !name.chars().any(char::is_control)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn blocked_profiles_never_reach_execution_or_fall_back() {
        for state in [
            Fixture::MissingExecutable,
            Fixture::MissingLogin,
            Fixture::UnknownLogin,
            Fixture::MissingModel,
        ] {
            let catalog = Catalog {
                fixture: Some(state),
            };
            let mut calls = 0;
            let mut attempt = |id, model| {
                catalog
                    .find(id, model)
                    .and_then(|p| p.ready().ok())
                    .inspect(|_| {
                        calls += 1;
                    })
            };
            assert!(attempt("rpi-test", "model-a").is_none());
            assert!(attempt("rpi-test", "deterministic").is_none());
            assert!(attempt("mock", "deterministic") == Some(Profile::Mock));
            assert_eq!(calls, 1);
        }
    }
}
