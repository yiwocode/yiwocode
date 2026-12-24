//! Rust client shared by command-line and terminal front ends.

// Only static UI templates are localized. Values such as paths, identifiers
// and provider text are passed unchanged to the selected template.
macro_rules! ui_format {
    ($en:literal, $zh:literal $(, $value:expr)* $(,)?) => {
        if crate::presentation::current().chinese {
            format!($zh $(, $value)*)
        } else {
            format!($en $(, $value)*)
        }
    };
}

mod administration;
mod auth;
mod connections;
mod directory;
mod display;
mod git;
mod inputs;
mod notifications;
mod presentation;
mod profiles;
mod projects;
mod prompt;
mod quick;
mod review;
mod script;
mod sessions;
mod settings;
mod status;
#[cfg(test)]
mod tests;
mod tls;
mod tui;
mod turns;
mod vault;
mod wire;

pub use connections::{Connections, Session, Target, View};
use std::{ffi::OsString, io::Write, process::ExitCode};

/// Redacted CLI diagnostics. Do not print underlying data-dependent causes.
#[derive(thiserror::Error)]
pub enum Error {
    /// Failed to allocate a command identity before dispatch.
    #[error("command ID unavailable")]
    Random(#[from] getrandom::Error),
    /// A failed operation followed by a failed terminal restoration.
    #[error("{0}. terminal restore failed")]
    TerminalCleanup(#[source] Box<Error>, Box<Error>),
    /// Terminal output or mode restoration failed.
    #[error("terminal restore failed")]
    Restore(#[source] std::io::Error),
    /// Interactive shell requires a terminal on both streams.
    #[error(
        "usage: yiwo on a terminal, or yiwo connection|login|mfa|project|file|profile|settings|notifications|user|member|device|audit|session|script"
    )]
    TerminalUsage,
    #[error("usage: yiwo add|list|use|remove|connect (see yiwo --help)")]
    QuickUsage,
    #[error("usage: yiwo status [--json]")]
    StatusUsage,
    #[error("Cancelled")]
    Cancelled,
    #[error("No initialized local HTTP service found. Run yiwo setup or check --data-dir")]
    NotRunning,
    #[error(
        "Service identity mismatch. Check the service before removing and adding the connection again"
    )]
    IdentityChanged,
    /// Confirmed v1 cursor expiry, permitting a fresh authorized snapshot.
    #[error("cursor expired")]
    CursorExpired,
    /// Stop recovery if a non-success response could not be read completely.
    #[error("incomplete service error")]
    IncompleteError(#[source] Box<Error>),
    /// A failed logout after a failed operation. Retain both causes privately.
    #[error("{0}. Device logout failed, check device access")]
    Cleanup(#[source] Box<Error>, Box<Error>),
    /// The local protected device record is not readable.
    #[error(
        "Cannot read protected login. Check client directory permissions or run yiwo logout before signing in again"
    )]
    Vault,
    /// A clean disconnect could not preserve local work.
    #[error("Could not save local drafts. Check protected storage or other open terminals")]
    DraftStorage(#[source] Box<Error>),
    /// Removed locally, but remote revocation could not be confirmed.
    #[error(
        "Signed out of CLI and TUI locally. Remote revocation unconfirmed. Check devices from another login"
    )]
    LocalLogout(#[source] Box<Error>),
    /// Logout failed after the requested operation may have succeeded.
    #[error("device logout failed, check device access and operation status")]
    Logout(#[source] Box<Error>),
    /// Invalid arguments or redirected input.
    #[error(
        "usage: yiwo script <create|send|watch|interrupt|queue-list|queue-edit|queue-cancel|approval-respond|inspect|resolve|review|settings|user-list|user-role|user-disable|member-list|member-grant|member-remove|device-list|device-revoke|audit|settings-update|git-trees|git-preview|git-confirm|git-receipt|files|catalog|native|handoff-preview|handoff-cancel|handoff-confirm> [--wait] with a scoped JSON request on stdin"
    )]
    ScriptUsage,
    /// The exact handoff must be previewed again.
    #[error("Preview expired. Review again.")]
    PreviewExpired(#[source] Box<Error>),
    /// The selection exceeds the target or transport limit.
    #[error("Exceeds capacity. Shorten the text or select fewer items.")]
    TransferSize(#[source] Box<Error>),
    /// A handoff cannot carry an unsupported selection.
    #[error("Unsupported content or attachment. Check for private data and adjust the selection.")]
    TransferContent(#[source] Box<Error>),
    /// Local file reader failed.
    #[error("local file reader failed")]
    LocalWorker(#[source] tokio::task::JoinError),
    /// An upload may have persisted before verification failed.
    #[error("upload {0} may have been stored, check before retrying")]
    UploadUnconfirmed(String, #[source] Box<Error>),
    /// A name cannot choose between multiple authorized records.
    #[error("Multiple matches. Use the exact ID from the list.")]
    Ambiguous,
    /// A selected record is absent or no longer accessible.
    #[error("No visible match. Check the list and your selection.")]
    Missing,
    /// Server project registration was never configured.
    #[error(
        "No project directory configured. Ask the owner to start the service with --project-root."
    )]
    NoRoot,
    /// A named connection is required.
    #[error("No selected connection. Run yiwo or yiwo use NAME.")]
    NoSelection,
    /// Registration directory is read only at the protected terminal.
    #[error(
        "usage: yiwo project <list|open NAME|use NAME|register NAME [--key KEY]|register --name NAME --key KEY> [--server SELECTED] [--json]"
    )]
    ProjectUsage,
    /// Invalid read-only workspace request.
    #[error(
        "usage: yiwo file <tree|read|search|status|diff|changes> ID [OPTIONS] [--server SELECTED] [--json]"
    )]
    FileUsage,
    /// A policy change may have committed even when the reply is missing.
    #[error("Save outcome unknown. Read settings before any new change.")]
    PolicyUnknown(#[source] Box<Error>),
    /// Invalid administrative command or scope.
    #[error(
        "usage: yiwo user|member|device|audit list [SCOPE] [--cursor ID], member grant PROJECT USER SCOPE REVISION, member remove PROJECT USER REVISION or device revoke OWNER LOGIN [--server SELECTED] [--json]"
    )]
    AdministrationUsage,
    /// A submitted change may have taken effect.
    #[error("Change outcome unknown. Check the directory and audit before taking further action.")]
    AdministrationUnknown(#[source] Box<Error>),
    /// Invalid notification query or acknowledgement.
    #[error("usage: yiwo notifications <list [--cursor ID]|read ID> [--server SELECTED] [--json]")]
    NotificationUsage,
    /// Acknowledgement may have persisted before confirmation was lost.
    #[error("Read status uncertain. List notifications before retrying.")]
    ReadUnknown(#[source] Box<Error>),
    /// Invalid settings query.
    #[error("usage: yiwo settings [--server SELECTED] [--json]")]
    SettingsUsage,
    /// Invalid profile command or unsupported parameter.
    #[error(
        "usage: yiwo profile <list PROJECT|probe PROJECT|preview SESSION [--model MODEL] [--reasoning LEVEL]|save PROJECT ALIAS --name NAME --model MODEL --environment ENV --key KEY [--revision EDIT]> [--server SELECTED] [--json]"
    )]
    ProfileUsage,
    /// Invalid session operation.
    #[error(
        "usage: yiwo session <list|open TITLE|create [PROJECT] --profile ID [--title TITLE]|create --workspace ID --profile ID --key KEY|attach ID|histories PROJECT|import PROJECT SELECTOR --workspace ID --key KEY|members ID|(archive|reopen|resume) ID --revision REV --key KEY|(share|revoke) ID USER --revision REV --key KEY> [--server SELECTED] [--json]"
    )]
    SessionUsage,
    /// A fresh authorized recovery view is required.
    #[error("session recovery failed")]
    Recovery(#[from] yiwocode_protocol::events::ReplayError),
    /// Authentication or identity verification failed.
    #[error("authentication or target verification failed")]
    Denied,
    /// Unexpected response status.
    #[error("service returned HTTP {0}")]
    Status(u16),
    /// A bounded event read may be retried with a smaller cursor range.
    #[error("event page exceeds response limit")]
    EventPageLimit,
    /// Reject invalid or oversized responses.
    #[error("invalid service response")]
    Protocol,
    /// Typed protocol validation error.
    #[error("invalid service response")]
    Decode(#[from] yiwocode_protocol::DecodeError),
    /// Do not retry a timed-out write.
    #[error("request timed out, check state before retrying")]
    Timeout(#[source] tokio::time::error::Elapsed),
    /// A failed exchange may have committed.
    #[error("connection lost, check state before retrying")]
    Transport(#[from] hyper::Error),
    /// Refuse automatic login retries.
    #[error("login temporarily rate limited")]
    RateLimited,
    /// Authentication requires a confirmed connection.
    #[error("usage: yiwo login|logout [--server SELECTED] [--json]")]
    LoginUsage,
    /// Invalid personal authentication setting.
    #[error("usage: yiwo mfa [status|enable|disable]")]
    FactorUsage,
    /// Invalid connection management command.
    #[error(
        "usage: yiwo connection <list|add NAME URL SERVER_ID ACCOUNT [--ca-file PEM]|use NAME --confirm IDENTITY|remove NAME --confirm IDENTITY> [--json]"
    )]
    Usage,
    /// Receipt access failed after a write was sent.
    #[error(
        "Git access unavailable after dispatch. The write may have taken effect. Keep the original request ID and verify before further action."
    )]
    GitAccessLost(#[source] Box<Error>),
    /// A worktree move and its database update can fail independently.
    #[error(
        "Worktree conflict. Effects may be partial. Preserve and inspect the repository, retained directories and registrations before further action."
    )]
    WorktreeConflict(#[source] Box<Error>),
    /// Duplicate or unconfirmed target.
    #[error("conflict: check identity, revision and external use")]
    Conflict,
    /// Unsafe directory or inconsistent metadata.
    #[error("invalid client directory or record")]
    Invalid,
    /// Failed to encode or decode metadata.
    #[error("invalid client record")]
    Json(#[from] serde_json::Error),
    /// Certificate configuration or handshake failure, before HTTP data is sent.
    #[error("cannot verify TLS connection or certificate")]
    Tls(#[source] std::io::Error),
    /// Storage or stream failure.
    #[error("client I/O unavailable")]
    Io(#[from] std::io::Error),
}

impl std::fmt::Debug for Error {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        std::fmt::Display::fmt(self, f)
    }
}

/// Check a local HTTP endpoint without credentials, redirects or proxy discovery.
pub fn local_health(address: std::net::SocketAddr, server: &str) -> Result<(), Error> {
    let target = Target::new("local", &format!("http://{address}"), server, "admin")?;
    let body = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()?
        .block_on(wire::Wire::new(&target).request("health", None, None, 200))?;
    if body.as_slice() != br#"{"ready":true}"# {
        return Err(Error::Protocol);
    }
    Ok(())
}

/// Keep project access disjoint from the terminal credential store.
pub fn separate_projects(projects: &std::path::Path) -> Result<bool, Error> {
    let client = directory::Directory::private_root()?.canonicalize()?;
    let path = projects.canonicalize()?;
    Ok(!path.starts_with(&client) && !client.starts_with(path))
}

/// Only interactive clients without saved connections should start onboarding.
pub fn first_use() -> bool {
    use std::io::IsTerminal;
    std::io::stdin().is_terminal()
        && std::io::stdout().is_terminal()
        && directory::Directory::open()
            .and_then(|d| d.read())
            .is_ok_and(|b| b.targets().is_empty())
}

/// Connect by verified address or an independently supplied public connection file.
pub fn guided_connection(discover: quick::Discover) -> ExitCode {
    report(quick::guided(discover))
}

/// Open the owner-approved target after checking its live identity.
pub fn open_owner(
    address: std::net::SocketAddr,
    server: &str,
    ca: Option<&std::path::Path>,
    initial: Option<zeroize::Zeroizing<String>>,
    confirmed: bool,
    handoff: impl FnOnce(),
) -> ExitCode {
    let target = match ca {
        Some(ca) => Target::https("local", &format!("https://{address}"), server, "admin", ca),
        None => Target::new("local", &format!("http://{address}"), server, "admin"),
    };
    report(target.and_then(|t| quick::open_owner(t, initial, confirmed, handoff)))
}

/// Reuse the matching local connection or offer to register a new one.
pub fn setup_connection(instance: (std::net::SocketAddr, String, String)) -> ExitCode {
    report(quick::setup(instance))
}

/// Short interactive commands use the host's trusted local discovery callback.
pub fn quick_command(args: &[&str], discover: quick::Discover) -> ExitCode {
    report(quick::run(args, discover))
}

/// Current CLI language for the host's usage and version screens.
pub fn chinese() -> bool {
    presentation::current().chinese
}

/// Inspect the selected target without starting an interactive login.
pub fn status(args: impl Iterator<Item = OsString>) -> ExitCode {
    report(status::run(args))
}

/// Execute a local connection command. Persist changes before reporting
/// success so output failure may require rereading the directory.
pub fn connection(args: impl Iterator<Item = OsString>) -> ExitCode {
    report(run(args))
}

/// Authenticate on the selected registered connection. Secrets are
/// supplied through the controlling terminal. Only device credentials are saved.
pub fn login(args: impl Iterator<Item = OsString>) -> ExitCode {
    report(auth::run(args, false))
}

/// Remove the current shared terminal login.
pub fn logout(args: impl Iterator<Item = OsString>) -> ExitCode {
    report(auth::run(args, true))
}

/// Manage two-factor authentication using only the controlling terminal.
pub fn mfa(args: impl Iterator<Item = OsString>) -> ExitCode {
    report(auth::mfa(args))
}

/// Browse one authorized file, change or Git page.
pub fn file(args: impl Iterator<Item = OsString>) -> ExitCode {
    report(review::run(args))
}

/// List authorized projects or register a directory on the selected service.
pub fn project(args: impl Iterator<Item = OsString>) -> ExitCode {
    report(projects::run(args))
}

/// Browse authorized records or confirm an administrative change on the terminal.
pub fn administration(group: &str, args: impl Iterator<Item = OsString>) -> ExitCode {
    report(administration::interactive::run(group, args))
}

/// List personal alerts or mark one authorized alert read.
pub fn notifications(args: impl Iterator<Item = OsString>) -> ExitCode {
    report(notifications::run(args))
}

/// Read server policy with the selected terminal login.
pub fn settings(args: impl Iterator<Item = OsString>) -> ExitCode {
    report(settings::run(args))
}

/// Query or save a project profile with the selected terminal login.
/// Never request or retain native credentials.
pub fn profile(args: impl Iterator<Item = OsString>) -> ExitCode {
    report(profiles::run(args))
}

/// Execute one command with a verified terminal login.
pub fn session(args: impl Iterator<Item = OsString>) -> ExitCode {
    report(sessions::run(args))
}

/// Read one bounded request from a private pipe. The caller owns the
/// authenticated device and its logout. No credential is stored locally.
pub fn script(args: impl Iterator<Item = OsString>) -> ExitCode {
    match script::run(args) {
        Ok(code) => ExitCode::from(code),
        Err(error) => report(Err(error)),
    }
}

fn report(result: Result<(), Error>) -> ExitCode {
    match result {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            let _ = writeln!(std::io::stderr(), "{}", error.localized());
            let primary = match &error {
                Error::Cleanup(primary, _) | Error::TerminalCleanup(primary, _) => primary.as_ref(),
                other => other,
            };
            ExitCode::from(match primary {
                Error::TerminalUsage
                | Error::QuickUsage
                | Error::StatusUsage
                | Error::Usage
                | Error::LoginUsage
                | Error::FactorUsage
                | Error::FileUsage
                | Error::ProjectUsage
                | Error::NotificationUsage
                | Error::AdministrationUsage
                | Error::SettingsUsage
                | Error::ProfileUsage
                | Error::SessionUsage
                | Error::ScriptUsage => 2,
                Error::IdentityChanged
                | Error::Denied
                | Error::RateLimited
                | Error::Status(404)
                | Error::GitAccessLost(_) => 3,
                Error::Conflict
                | Error::Ambiguous
                | Error::Missing
                | Error::NoSelection
                | Error::NoRoot
                | Error::WorktreeConflict(_)
                | Error::PreviewExpired(_) => 4,
                _ => 5,
            })
        }
    }
}

fn run(args: impl Iterator<Item = OsString>) -> Result<(), Error> {
    let args = args
        .map(|s| s.into_string().map_err(|_| Error::Usage))
        .collect::<Result<Vec<_>, _>>()?;
    let args: Vec<_> = args.iter().map(String::as_str).collect();
    let json = args.last() == Some(&"--json");
    let args = args.strip_suffix(&["--json"]).unwrap_or(&args);
    let directory = directory::Directory::open()?;
    let mut records = directory.read()?;
    match args {
        ["list"] => (),
        ["add", name, url, server, user] => records.add(Target::new(name, url, server, user)?)?,
        ["add", name, url, server, user, "--ca-file", ca] => records.add(Target::https(
            name,
            url,
            server,
            user,
            std::path::Path::new(ca),
        )?)?,
        ["use", name, "--confirm", identity] => records.select(name, identity)?,
        ["remove", name, "--confirm", identity] => records.remove(name, identity)?,
        _ => return Err(Error::Usage),
    }
    if args != ["list"] {
        directory.write(&records)?;
    }
    drop(directory);

    let mut out = std::io::stdout().lock();
    let selected = records.selected().map(Target::name);
    if json {
        let connections: Vec<_> = records
            .targets()
            .iter()
            .map(|t| serde_json::json!({"name": t.name(), "identity": t.identity()}))
            .collect();
        writeln!(
            out,
            "{}",
            serde_json::json!({"selected": selected, "connections": connections})
        )?;
    } else {
        for t in records.targets() {
            let mark = if selected == Some(t.name()) { "*" } else { " " };
            writeln!(out, "{mark} {} {}", t.name(), t.identity())?;
        }
    }
    Ok(())
}

/// Open the interactive terminal workbench on a trusted local terminal.
pub fn terminal() -> ExitCode {
    report(tui::run(None))
}
