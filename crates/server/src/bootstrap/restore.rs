//! Explicit host paths only. Never select a live connection or start a listener.
use super::{
    StartupError::{self, RestoreUsage},
    StartupResult, data,
    database::restore::{self, Mode},
};
use crate::infrastructure::login::Protection;
use std::{
    ffi::OsString,
    io::{self, Write},
    path::PathBuf,
};

pub(super) fn run(mut args: impl Iterator<Item = OsString>) -> StartupResult<()> {
    let mut pair = |name: &str| {
        if args.next().as_deref().and_then(|s| s.to_str()) != Some(name) {
            return Err(RestoreUsage);
        }
        args.next().ok_or(RestoreUsage)
    };
    let source = PathBuf::from(pair("--backup")?);
    let digest = pair("--sha256")?.into_string().map_err(|_| RestoreUsage)?;
    let parent = PathBuf::from(pair("--into")?);
    let mode = match pair("--mode")?.to_str() {
        Some("recover") => Mode::Recover,
        Some("clone") => Mode::Clone,
        _ => return Err(RestoreUsage),
    };
    if !source.is_absolute()
        || !parent.is_absolute()
        || digest.len() != 64
        || !digest
            .bytes()
            .all(|c| c.is_ascii_hexdigit() && !c.is_ascii_uppercase())
    {
        return Err(RestoreUsage);
    }
    let folder = source.parent().ok_or(RestoreUsage)?;
    data::verify_owner(folder)?;
    data::verify_owner(&parent)?;
    let mut args = args.peekable();
    let key = if args.peek().is_some_and(|s| s == "--mfa-key-file") {
        args.next();
        let path = PathBuf::from(args.next().ok_or(RestoreUsage)?);
        Some(Protection {
            exposure: crate::Exposure::Local,
            key: data::factor_key(&path, folder, None).map_err(StartupError::FactorKey)?,
        })
    } else {
        None
    };
    let fenced = match args.next().as_deref() {
        None => None,
        Some(s) if s == "--fenced-backup" => {
            let path = PathBuf::from(args.next().ok_or(RestoreUsage)?);
            if !path.is_absolute() || args.next().is_none_or(|s| s != "--fenced-sha256") {
                return Err(RestoreUsage);
            }
            let sum = args
                .next()
                .and_then(|s| s.into_string().ok())
                .ok_or(RestoreUsage)?;
            if args.next().is_some()
                || sum.len() != 64
                || !sum
                    .bytes()
                    .all(|c| c.is_ascii_hexdigit() && !c.is_ascii_uppercase())
            {
                return Err(RestoreUsage);
            }
            Some((path, sum))
        }
        _ => return Err(RestoreUsage),
    };
    let receipt = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .map_err(StartupError::Runtime)?
        .block_on(restore::create(
            &source,
            &digest,
            &parent,
            mode,
            key.as_ref(),
            fenced
                .as_ref()
                .map(|(path, sum)| (path.as_path(), sum.as_str())),
        ))?;
    writeln!(io::stdout(), "{receipt}").map_err(StartupError::Output)
}
