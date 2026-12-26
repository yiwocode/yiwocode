//! YiwoCode server library.
mod application;
mod bootstrap;
mod domain;
mod infrastructure;
mod interfaces;
mod usage;
pub use usage::usage;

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
    let raw: Vec<_> = std::env::args_os().skip(1).collect();
    let words: Vec<_> = raw.iter().map(|s| s.to_str().unwrap_or("")).collect();
    #[cfg(target_os = "linux")]
    if let ["--internal-grok-worker", parent, mode, session] = words.as_slice() {
        return infrastructure::grok::live::run(parent, mode, session);
    }
    #[cfg(target_os = "linux")]
    if let ["--internal-agy-worker", parent, conversation] = words.as_slice() {
        return infrastructure::agy::live::worker::run(parent, conversation);
    }
    if let Some(status) = usage(true, &words) {
        return status;
    }
    bootstrap::exit(bootstrap::run_server())
}

/// Guide the owner through local initialization, startup and verified registration.
pub fn setup() -> ExitCode {
    bootstrap::setup::guided()
}

/// Explicit service-manager registration and recovery.
pub fn service_setup() -> ExitCode {
    bootstrap::setup::run()
}

/// Run local maintenance using process arguments and the controlling terminal.
/// Failure after a commit requires checking durable state before any retry.
pub fn maintain() -> ExitCode {
    bootstrap::exit(bootstrap::run_admin())
}

/// Resolve only the owner's initialized, live loopback instance. No remote discovery.
pub fn local_instance(
    root: Option<&std::path::Path>,
) -> Option<(std::net::SocketAddr, String, String)> {
    let dir = root
        .map(std::path::Path::to_owned)
        .or_else(bootstrap::configured_data_dir)?;
    if !dir.is_absolute() {
        return None;
    }
    infrastructure::control::discover(&dir).ok()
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
