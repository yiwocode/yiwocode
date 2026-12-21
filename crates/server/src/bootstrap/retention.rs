//! One explicitly reviewed batch under the offline data root lock.
use super::{
    StartupError::{self, RetentionUsage},
    StartupResult, data, database,
};
use std::{
    ffi::OsString,
    io::{self, Write},
    path::PathBuf,
};

pub(super) fn run(mut args: impl Iterator<Item = OsString>) -> StartupResult<()> {
    let mut pair = |name: &str| {
        if args.next().is_none_or(|s| s != name) {
            return Err(RetentionUsage);
        }
        args.next().ok_or(RetentionUsage)
    };
    let root = PathBuf::from(pair("--data-dir")?);
    let days = pair("--days")?
        .to_str()
        .and_then(|s| s.parse::<u16>().ok())
        .filter(|n| (1..=36500).contains(n))
        .ok_or(RetentionUsage)?;
    let confirm = match args.next() {
        None => None,
        Some(s) if s == "--confirm" => Some(
            args.next()
                .and_then(|s| s.into_string().ok())
                .filter(|s| {
                    s.len() == 64
                        && s.bytes()
                            .all(|b| b.is_ascii_hexdigit() && !b.is_ascii_uppercase())
                })
                .ok_or(RetentionUsage)?,
        ),
        _ => return Err(RetentionUsage),
    };
    if !root.is_absolute() || args.next().is_some() {
        return Err(RetentionUsage);
    }
    data::verify_owner(&root)?;
    let _lock = data::lock(&root)?;
    let path = database::existing(&root)?;
    let receipt = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .map_err(StartupError::Runtime)?
        .block_on(database::retention::run(path, days, confirm.as_deref()))?;
    writeln!(io::stdout(), "{receipt}").map_err(StartupError::Output)
}
