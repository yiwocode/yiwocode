//! Host-side decisions for one restored item. Only use independent, freshly
//! authenticated facts inside the caller's serialized review transaction.
//! Persist changes and audit together. Nothing here releases an old outbox.
use super::authorization::{
    DeviceLoginId, Grants, ProjectId, Request, Role, SessionAction, SessionId, SessionScope,
};

/// The coordinator binds the entry to its original immutable command version.
#[derive(Clone, Copy, PartialEq, Eq)]
pub struct Target {
    pub epoch: u128,
    pub session: SessionId,
    pub entry: u128,
    pub command: u128,
    pub revision: u64,
}

/// Trusted reconciliation facts. No other state permits a mutation.
#[derive(Clone, Copy)]
pub enum Evidence {
    ReadOnly,
    Blocked,
    Unknown {
        attempt: u128,
        requires_approval: bool,
    },
}

/// Fresh authentication and item-level read facts, never client fields.
/// A missing grant must be represented by no relationship, never a fallback.
#[derive(Clone, Copy)]
pub struct Current<'a> {
    pub grants: Grants<'a>,
    pub role: Role,
    pub authenticated_epoch: u128,
    pub item_read: bool,
}

/// The caller supplies the current, independently checked target fingerprint.
/// It covers the binding, profile version, model, content and attachments.
#[derive(Clone, Copy)]
pub enum Review {
    Inspect,
    Cancel,
    Close {
        attempt: u128,
        acknowledge_risk: bool,
    },
    ConfirmNew {
        request: u128,
        reviewed: [u8; 32],
    },
}

/// Only the normal queue.add path can create work. A positive decision
/// authorizes no later effect and cannot substitute for admission checks.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Outcome {
    Visible,
    Cancelled,
    Closed,
    SubmitSeparately,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Denied {
    Unavailable,
    Conflict,
}

/// Internal facts for the coordinator. Do not expose this object as a client
/// response. The caller must hold the session revision for the whole change.
#[derive(Clone, Copy)]
pub struct Item<'a> {
    pub server: &'a str,
    pub project: ProjectId,
    pub target: Target,
    pub author: &'a str,
    pub original_login: DeviceLoginId,
    pub original_request: &'a str,
    pub evidence: Evidence,
}

pub struct Recovery<'a> {
    item: Item<'a>,
    cancelled_by_author: bool,
}

impl<'a> Recovery<'a> {
    pub fn new(item: Item<'a>) -> Self {
        Self {
            item,
            cancelled_by_author: false,
        }
    }

    /// Omit the fingerprint if execution is blocked, the target is unknown
    /// or any required confirmation is missing. A new request is always
    /// distinct from the old one. The regular command store checks uniqueness.
    pub fn decide(
        &mut self,
        current: Current<'_>,
        expected: Target,
        review: Review,
        executable: Option<[u8; 32]>,
    ) -> Result<Outcome, Denied> {
        let g = current.grants;
        let item = &mut self.item;
        let permits = |action| {
            current.role.permits(
                Request::Session(item.project, item.target.session, action),
                &g,
            )
        };
        if g.server != item.server
            || g.login == item.original_login
            || current.authenticated_epoch != item.target.epoch
            || !current.item_read
            || !permits(SessionAction::View)
        {
            return Err(Denied::Unavailable);
        }
        if expected != item.target || expected.revision == 0 {
            return Err(Denied::Conflict);
        }
        if matches!(review, Review::Inspect) {
            return Ok(Outcome::Visible);
        }
        if !permits(SessionAction::Control) {
            return Err(Denied::Unavailable);
        }
        let owner = g
            .project
            .and_then(|p| p.session)
            .is_some_and(|s| matches!(s.scope, SessionScope::Owner { .. }));
        let author = g.user == item.author;
        let outcome = match (review, item.evidence) {
            (Review::Cancel, Evidence::Blocked) if owner || author => Outcome::Cancelled,
            (
                Review::Close {
                    attempt,
                    acknowledge_risk: true,
                },
                Evidence::Unknown {
                    attempt: verified,
                    requires_approval,
                },
            ) if owner
                && attempt == verified
                && (!requires_approval || permits(SessionAction::Approve)) =>
            {
                Outcome::Closed
            }
            (Review::ConfirmNew { request, reviewed }, Evidence::ReadOnly)
                if self.cancelled_by_author
                    && author
                    && permits(SessionAction::Enqueue)
                    && executable == Some(reviewed)
                    && format!("{request:032x}") != item.original_request =>
            {
                Outcome::SubmitSeparately
            }
            _ => return Err(Denied::Unavailable),
        };
        item.target.revision = expected
            .revision
            .checked_add(1)
            .filter(|r| *r <= 9_007_199_254_740_991)
            .ok_or(Denied::Conflict)?;
        item.evidence = Evidence::ReadOnly;
        self.cancelled_by_author = outcome == Outcome::Cancelled && author;
        Ok(outcome)
    }
}
