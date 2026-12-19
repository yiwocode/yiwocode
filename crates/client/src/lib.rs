//! Rust client shared by command-line and terminal front ends.

mod connections;
mod directory;
#[cfg(test)]
mod tests;

pub use connections::{Connections, Session, Target, View};
use std::{ffi::OsString, io::Write, process::ExitCode};

/// Redacted CLI diagnostics. Do not print underlying data-dependent causes.
#[derive(thiserror::Error)]
pub enum Error {
    #[error(
        "usage: yiwo connection <list|add NAME URL SERVER_ID ACCOUNT|use NAME --confirm IDENTITY|remove NAME --confirm IDENTITY> [--json]"
    )]
    Usage,
    /// Duplicate or unconfirmed target.
    #[error("connection conflict or identity mismatch")]
    Conflict,
    /// Unsafe directory or inconsistent metadata.
    #[error("invalid client directory or record")]
    Invalid,
    /// Failed to encode or decode metadata.
    #[error("invalid client record")]
    Json(#[from] serde_json::Error),
    /// Storage or stream failure.
    #[error("client I/O unavailable")]
    Io(#[from] std::io::Error),
}

impl std::fmt::Debug for Error {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        std::fmt::Display::fmt(self, f)
    }
}

/// Execute a local connection command. Persist changes before reporting
/// success so output failure may require rereading the directory.
pub fn connection(args: impl Iterator<Item = OsString>) -> ExitCode {
    match run(args) {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            let _ = writeln!(std::io::stderr(), "{error}");
            ExitCode::from(match error {
                Error::Usage => 2,
                Error::Conflict => 4,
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
