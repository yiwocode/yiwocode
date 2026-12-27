//! Only enumerate explicit grants. Never scan a host account for transcripts.
use super::{Error, Result, process, text::transcript};
use crate::{
    domain::{
        history::{Metadata, Preview, State},
        native::safe_label,
    },
    infrastructure::{
        data,
        history::{Grant, History, Offer, Scope, file, hex},
    },
};
use sha2::{Digest, Sha256};
use std::{
    fs::{self, File, TryLockError},
    io::Read,
};
use zeroize::Zeroizing;

pub(crate) fn account() -> Option<String> {
    std::env::var("YIWOCODE_CLAUDE_HISTORY_ACCOUNT")
        .ok()
        .filter(|v| !v.trim().is_empty() && v.len() <= 128 && safe_label(v))
}

pub(crate) fn scan(scope: &Scope, selected: Option<&str>) -> Result<Vec<Offer>> {
    let mut offers = Vec::new();
    let Some(account) = account() else {
        return Ok(offers);
    };
    let project = scope.root.join(scope.project.encode());
    if !scope.root.try_exists()? || !project.try_exists()? {
        return Ok(offers);
    }
    data::verify_owner(&scope.root)?;
    data::verify_owner(&project)?;
    for (i, entry) in fs::read_dir(project)?.enumerate() {
        if i >= 16 {
            return Err(Error::Identity);
        }
        let name = entry?.file_name();
        let Some(native) = name.to_str() else {
            continue;
        };
        // Invalid grants confer no visibility.
        match read(scope, native, selected, &account) {
            Ok(Some(offer)) => offers.push(offer),
            Ok(None) => (),
            Err(e) if invalid_source(&e) => (),
            Err(e) => return Err(e),
        }
    }
    offers.sort_by(|a, b| a.metadata.id.cmp(&b.metadata.id));
    Ok(offers)
}

pub(crate) fn resume(scope: &Scope, binding: &str, selector: &str, digest: &[u8]) -> Result<File> {
    let native = process::session(binding)?;
    let project = scope.root.join(scope.project.encode());
    data::verify_owner(&scope.root)?;
    data::verify_owner(&project)?;
    let offer = read(
        scope,
        native,
        Some(selector),
        &account().ok_or(Error::Identity)?,
    )?
    .ok_or(Error::Identity)?;
    let history = offer
        .history
        .filter(|h| h.digest == digest && offer.native == binding)
        .ok_or(Error::Identity)?;
    Ok(history.writer)
}

fn read(
    scope: &Scope,
    native: &str,
    selected: Option<&str>,
    account: &str,
) -> Result<Option<Offer>> {
    if !super::super::uuid(native) || native.bytes().any(|c| c.is_ascii_uppercase()) {
        return Err(Error::Identity);
    }
    let directory = scope.root.join(scope.project.encode()).join(native);
    data::verify_owner(&directory)?;
    let writer = file(&directory.join("writer.lock"), true)?;
    let busy = match writer.try_lock() {
        Ok(()) => false,
        Err(TryLockError::WouldBlock) => true,
        Err(TryLockError::Error(e)) => return Err(e.into()),
    };
    let mut manifest = Zeroizing::new(Vec::new());
    file(&directory.join("handoff.json"), false)?
        .take(4097)
        .read_to_end(&mut manifest)?;
    if manifest.len() > 4096 {
        return Err(Error::Identity);
    }
    let grant: Grant = serde_json::from_slice(&manifest).map_err(Error::Transcript)?;
    if grant.version != 1
        || grant.access != "exclusive"
        || grant.account != account
        || grant.owner_id != scope.owner
        || grant.workspace_id != scope.workspace
        || grant.title.trim().is_empty()
        || grant.title.len() > 128
        || grant.note.len() > 256
        || !safe_label(&grant.title)
        || !safe_label(&grant.note)
        || !(1..=8 * 1024 * 1024).contains(&grant.bytes)
        || grant.sha256.len() != 64
        || !grant.sha256.bytes().all(|c| c.is_ascii_hexdigit())
    {
        return Err(Error::Identity);
    }
    let id = hex(&Sha256::new()
        .chain_update(b"yiwo/claude/handoff/v1")
        .chain_update(scope.project.encode())
        .chain_update(native)
        .chain_update(&*manifest)
        .finalize());
    if selected.is_some_and(|key| key != id) {
        return Ok(None);
    }
    let mut preview = Preview {
        root: String::new(),
        note: grant.note,
        title: grant.title,
        updated: 0,
        model: String::new(),
        session: None,
    };
    let (state, history) = if busy {
        (State::External, None)
    } else {
        match contents(
            scope,
            native,
            writer,
            grant.bytes,
            &grant.sha256,
            &mut preview,
        ) {
            Ok(h) => (State::Available, Some(h)),
            Err(e) if invalid_source(&e) => (State::Unverified, None),
            Err(e) => return Err(e),
        }
    };
    let native = format!("{}/{native}", process::instance()?);
    Ok(Some(Offer {
        metadata: Metadata {
            id,
            source: "claude",
            state,
            preview: Some(preview),
        },
        native,
        history,
    }))
}

fn contents(
    scope: &Scope,
    native: &str,
    writer: File,
    bytes: usize,
    sha: &str,
    preview: &mut Preview,
) -> Result<History> {
    let model = process::model()?.ok_or(Error::Identity)?;
    let root = super::history::config().ok_or(Error::Identity)?;
    if !root.is_absolute() || fs::canonicalize(&root)? != root {
        return Err(Error::Identity);
    }
    let slug: String = scope
        .cwd
        .to_str()
        .ok_or(Error::Identity)?
        .chars()
        .map(|c| if c.is_ascii_alphanumeric() { c } else { '-' })
        .collect();
    let projects = root.join("projects");
    let directory = projects.join(slug);
    for path in [&root, &projects, &directory] {
        data::verify_owner(path)?
    }
    let path = directory.join(format!("{native}.jsonl"));
    let input = file(&path, false)?;
    let meta = input.metadata()?;
    let modified = meta
        .modified()?
        .duration_since(std::time::UNIX_EPOCH)
        .map_err(|_| Error::Identity)?;
    let mut data = Zeroizing::new(Vec::new());
    input.take(bytes as u64 + 1).read_to_end(&mut data)?;
    let prefix = data.get(..bytes).ok_or(Error::Identity)?;
    let digest = Sha256::digest(prefix);
    if hex(&digest) != sha {
        return Err(Error::Identity);
    }
    let messages = transcript(prefix, &scope.cwd, native, model)?;
    preview.model = model.to_owned();
    preview.updated = i64::try_from(modified.as_millis()).map_err(|_| Error::Identity)?;
    Ok(History {
        writer,
        directory,
        digest: digest.into(),
        appended: data.len() > bytes,
        effort: "default".to_owned(),
        messages,
    })
}

// Capture the approved project before a timer substitutes its private
// launch directory. A launch path cannot select a history location.
pub(crate) struct Custody {
    pub scope: Scope,
    pub binding: String,
    pub selector: String,
    pub digest: Vec<u8>,
}
pub(super) async fn acquire(grant: Option<Custody>) -> Result<Option<File>> {
    let Some(grant) = grant else { return Ok(None) };
    tokio::task::spawn_blocking(move || {
        resume(&grant.scope, &grant.binding, &grant.selector, &grant.digest).map(Some)
    })
    .await?
}

fn invalid_source(error: &Error) -> bool {
    use data::DirectoryError;
    match error {
        Error::Identity
        | Error::Transcript(_)
        | Error::Custody(DirectoryError::NotDirectory | DirectoryError::Ownership) => true,
        Error::Io(e) | Error::Custody(DirectoryError::Inspect(e)) => matches!(
            e.kind(),
            std::io::ErrorKind::NotFound | std::io::ErrorKind::InvalidData
        ),
        _ => false,
    }
}

#[test]
fn claude_handoff_does_not_mask_operational_failures() {
    use std::io::ErrorKind;
    assert!(invalid_source(&Error::Identity));
    assert!(invalid_source(&Error::Io(ErrorKind::NotFound.into())));
    assert!(!invalid_source(&Error::Io(
        ErrorKind::PermissionDenied.into()
    )));
    assert!(!invalid_source(&Error::Custody(
        data::DirectoryError::Inspect(ErrorKind::TimedOut.into())
    )));
}
