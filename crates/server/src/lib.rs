//! YiwoCode server library.
mod application;
mod bootstrap;
mod domain;
mod infrastructure;
mod interfaces;

use std::process::ExitCode;

// Server-only authentication boundary. Clients will use the authenticated transport.
pub use application::login::accounts::{AccountChange, AccountUpdate, TemporaryPassword};
pub use application::login::audit::{AuditCursor, AuditDecision, AuditRecord, AuditResource};
pub use application::login::device::{AccessToken, DeviceCredentials, RefreshToken};
pub use application::login::dispatch::{MockClaim, MockReceiver};
pub use application::login::mfa::{Enrollment, FactorCode, RecoveryCodes};
pub use application::login::revocation::{
    DeviceInvalidation, DeviceLoginId, DeviceOwner, DeviceSummary,
};
pub use application::login::rpi::{RpiProfile, RpiTarget};
pub use application::login::step_up::RecentAuth;
pub use application::login::writers::{WriterError, WriterLease};
pub use application::login::{LoginError, PasswordSession};
pub use application::stream::StreamEvent;
pub use bootstrap::login::PasswordService;
pub use domain::authorization::Role;
pub use domain::budgets::MockLimits;
pub use domain::login::{Action, Binding, Client, Exposure, Next, Purpose};
pub use infrastructure::acp::{
    Acp, AcpAccess, AcpError, AcpEvent, AcpFeatures, AcpHistory, AcpLauncher, AcpPermission,
};
pub use infrastructure::agy::{Agy, AgyError, AgyResume};
pub use infrastructure::claude::{Claude, ClaudeError, ClaudeEvent, ClaudePermission};
pub use infrastructure::codex::{Codex, CodexApproval, CodexError, CodexEvent};
pub use infrastructure::grok::{Grok, GrokError, GrokOutcome, GrokReport, GrokResume};
pub use infrastructure::mock::MockTurn;
pub use infrastructure::pi::{
    DialogKind as PiDialogKind, Disposition as PiDisposition, Pi, PiDialog, PiError, PiEvent,
    PiExtensions, Reply as PiReply, Route as PiRoute, SteerResult as PiSteerResult,
    SteerTarget as PiSteerTarget,
};
pub use infrastructure::rpi::{Rpi, RpiError, RpiQuery, RpiResume};

/// Run the service until shutdown. The default listener is loopback only. Report only sanitized startup failures.
pub fn serve() -> ExitCode {
    bootstrap::exit(bootstrap::run_server())
}

/// Run local maintenance using process arguments and the controlling terminal.
/// Failure after a commit requires checking durable state before any retry.
pub fn maintain() -> ExitCode {
    bootstrap::exit(bootstrap::run_admin())
}

/// Package version embedded at compile time.
pub const VERSION: &str = env!("CARGO_PKG_VERSION");

#[cfg(test)]
mod tests {
    use super::VERSION;

    #[test]
    fn version_is_available() {
        assert!(!VERSION.is_empty());
    }
}

/// Server-side resource policy inputs. Never accept grant facts from a client.
pub mod authorization {
    pub use crate::domain::authorization::{
        Capabilities, Grants, ProfileGrant, ProfileId, ProjectGrant, ProjectId, Request,
        SessionAction, SessionGrant, SessionId, SessionScope,
    };
}

/// Host-only primitives for a dedicated, single-launch Linux worker.
#[cfg(target_os = "linux")]
pub mod worker {
    pub use crate::infrastructure::worker::{AcpLaunchError, OwnedTree, Stop, WorkerError};
}

/// In-process, server-only display projection. Grants, tickets and operation
/// attribution come from trusted platform state, never the agent or client.
pub mod display {
    pub use crate::application::login::display::{
        Change, Channel, DisplayError, Reading, Step, Subscription, Ticket, Update,
    };
    pub use crate::domain::display::context::{
        Category, ContextAccess, ContextError, ContextReading, ContextUpdate, ContextView, Coverage,
    };
    pub use crate::domain::display::usage::{Cost, Count, MeterError, TurnMeter, Usage, Window};
    pub use crate::domain::display::{Content, Item, Kind, Measurement, Scope};
}

/// Server-only authority rules for a serialized recovery review. Never
/// accept authorization, subject, fence or disposition facts from a client.
pub mod recovery {
    pub use crate::domain::recovery::*;
}
