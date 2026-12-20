//! Only an authorized project creator can plan discovery or receive its results.
//! Run offline peers outside both the service lock and the database transaction.
use super::{
    Failure, LoginFlow, PasswordSession,
    projects::{Error, Operation, Output, ProjectResult, ProjectStore},
};
use crate::domain::{
    authorization::ProjectId,
    profiles::{Blocked, Fixture, Profile},
};
use futures_util::{StreamExt, stream};
use std::time::Duration;
use tokio::time::timeout;

#[derive(Clone, PartialEq, Eq)]
pub(crate) struct Target {
    pub id: String,
    pub revision: i64,
    profile: Profile,
    model: &'static str,
}

#[derive(PartialEq, Eq)]
pub(crate) struct Plan(Vec<Target>);

impl<S: ProjectStore> LoginFlow<S> {
    pub(crate) async fn discovery(
        &mut self,
        actor: &PasswordSession,
        id: ProjectId,
    ) -> ProjectResult<Plan> {
        let Output::Profiles(catalog, managed, admin) =
            self.project(actor, Operation::Profiles(id, None)).await?
        else {
            return Err(Failure::InvalidState.into());
        };
        if !admin {
            return Err(Error::Forbidden);
        }
        let host = catalog.profiles().map(|profile| Target {
            id: profile.id().into(),
            revision: Profile::REVISION,
            profile,
            model: profile.model(),
        });
        let aliases = managed.into_iter().map(|p| Target {
            id: p.alias.id().into(),
            revision: p.revision,
            profile: Profile::Mock,
            model: p.launch.model(),
        });
        Ok(Plan(host.chain(aliases).collect()))
    }
}

#[derive(Debug, PartialEq, Eq)]
pub(crate) enum Login {
    SignedIn,
    SignedOut,
    NotRequired,
    Unknown,
}

pub(crate) struct Report {
    pub target: Target,
    pub version: Option<&'static str>,
    pub login: Login,
    pub account: Option<&'static str>,
    pub remaining: Option<u32>,
    pub model: Option<&'static str>,
    pub blocked: Option<Blocked>,
}

impl Target {
    fn report(&self, blocked: Option<Blocked>) -> Report {
        let mut report = Report {
            target: self.clone(),
            version: None,
            login: Login::Unknown,
            account: None,
            remaining: None,
            model: None,
            blocked,
        };
        match blocked {
            Some(Blocked::Executable | Blocked::Timeout) => return report,
            Some(Blocked::Version) => {
                report.version = Some("2.0.0");
                return report;
            }
            _ => {}
        }
        report.version = Some("1.0.0");
        report.login = match blocked {
            Some(Blocked::Login) => Login::SignedOut,
            Some(Blocked::VerifyLogin) => Login::Unknown,
            _ if self.profile == Profile::Mock => Login::NotRequired,
            _ => Login::SignedIn,
        };
        if report.login == Login::SignedIn {
            report.account = Some("fixture-user");
            report.remaining = Some(5);
        }
        if blocked.is_none() {
            report.model = Some(self.model);
        }
        report
    }

    // The host selects a deterministic peer. No filesystem, login or model I/O.
    async fn offline(&self) -> Report {
        match self.profile {
            Profile::RpiFixture(Fixture::Unresponsive) => std::future::pending().await,
            #[cfg(all(feature = "rpi-acceptance", target_os = "linux"))]
            Profile::RpiFixture(Fixture::Isolated) => {
                // The acceptance worker has its own explicit launch grant.
                let mut unknown = self.report(Some(Blocked::VerifyLogin));
                unknown.version = None;
                unknown
            }
            _ => self.report(self.profile.ready().err()),
        }
    }
}

impl Plan {
    pub(crate) async fn probe(&self) -> Vec<Report> {
        self.run(Target::offline).await
    }

    // Each future owns only local state. Timeout and request cancellation drop
    // that state synchronously. Never detach a process or blocking operation.
    async fn run(&self, peer: impl AsyncFn(&Target) -> Report) -> Vec<Report> {
        let mut results = stream::iter(self.0.iter().enumerate())
            .map(|(index, target)| {
                let response = peer(target);
                async move {
                    let report = timeout(Duration::from_millis(250), response)
                        .await
                        .unwrap_or_else(|_| target.report(Some(Blocked::Timeout)));
                    (index, report)
                }
            })
            .buffer_unordered(4)
            .collect::<Vec<_>>()
            .await;
        results.sort_unstable_by_key(|(index, _)| *index);
        results.into_iter().map(|(_, report)| report).collect()
    }

    pub(crate) fn release(
        &self,
        current: Plan,
        reports: Vec<Report>,
    ) -> ProjectResult<Vec<Report>> {
        if self != &current || !reports.iter().map(|r| &r.target).eq(self.0.iter()) {
            return Err(Error::Conflict);
        }
        Ok(reports)
    }
}

#[cfg(test)]
mod tests;
