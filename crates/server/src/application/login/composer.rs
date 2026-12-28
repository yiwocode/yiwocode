//! A workspace version identifies the selected bytes and file identity. It
//! grants no access. Recheck the original grant when releasing any result.
use super::{
    Failure, LoginFlow, PasswordSession,
    commands::CommandStore,
    preflight::{ProjectFile, TOTAL, WorkspaceReader},
    projects::{Error, ProjectResult},
};
use crate::domain::{
    authorization::{AttachmentId, SessionId},
    workspace::valid_path,
};
use sha2::{Digest, Sha256};
use std::sync::Arc;
use tokio::sync::Semaphore;
use zeroize::Zeroizing;

static READERS: Semaphore = Semaphore::const_new(2);

#[derive(Clone, PartialEq, Eq)]
pub(crate) struct Scope {
    pub session_choice: bool,
    pub profile_revision: i64,
    pub provider: crate::domain::native::Provider,
    pub binding: String,
    pub root: String,
    pub identity: String,
    pub project_revision: i64,
    pub acl: i64,
    pub revision: i64,
    pub model: String,
    pub effort: String,
}

pub(crate) type PickerResult<'a, T> =
    std::pin::Pin<Box<dyn Future<Output = ProjectResult<T>> + Send + 'a>>;

/// A native suggestion is only a candidate. Only the authorized workspace
/// reader can supply a reference. The native viewer must agree byte for byte.
pub(crate) trait Picker: Send + Sync {
    fn suggest<'a>(&'a self, query: &'a str) -> PickerResult<'a, Vec<String>>;
    fn verify<'a>(&'a self, file: &'a Reference) -> PickerResult<'a, ()>;
}

pub(crate) struct Plan {
    pub picker: Option<Box<dyn Picker>>,
    pub scope: Scope,
    pub reader: Arc<dyn WorkspaceReader>,
}

pub(crate) struct Reference {
    pub path: String,
    pub version: [u8; 32],
    pub file: ProjectFile,
}

impl<S: CommandStore> LoginFlow<S> {
    pub(crate) async fn context_plan(
        &mut self,
        actor: &PasswordSession,
        session: SessionId,
    ) -> ProjectResult<Plan> {
        self.require_access(actor, actor.binding)?;
        self.store.context_plan(actor, session, &*self.clock).await
    }
}

fn visible(path: &str) -> bool {
    valid_path(path)
        && crate::domain::native::safe_label(path)
        && path
            .split('/')
            .all(|part| !part.starts_with('.') && part.trim() == part)
}

impl Plan {
    pub(crate) async fn suggestions(&self, query: &str) -> ProjectResult<Vec<String>> {
        if query.trim().is_empty()
            || query.chars().count() > 128
            || !crate::domain::native::safe_label(query)
        {
            return Err(Error::Invalid);
        }
        let candidates = self
            .picker
            .as_ref()
            .ok_or(Error::Unsupported)?
            .suggest(query)
            .await?;
        let mut paths = Vec::new();
        for path in candidates.into_iter().take(32) {
            if !visible(&path) || paths.contains(&path) {
                continue;
            }
            match self.inspect(vec![path.clone()]).await {
                Ok(_) => paths.push(path),
                Err(Error::Directory(_) | Error::Unsupported | Error::Invalid) => continue,
                Err(e) => return Err(e),
            }
            if paths.len() == 8 {
                break;
            }
        }
        Ok(paths)
    }
    pub(crate) async fn native_preview(&self, path: String) -> ProjectResult<Vec<Reference>> {
        let picker = self.picker.as_ref().ok_or(Error::Unsupported)?;
        if !visible(&path) {
            return Err(Error::Invalid);
        }
        let selected = self
            .inspect(vec![path.clone()])
            .await?
            .pop()
            .ok_or(Error::Expired)?;
        picker.verify(&selected).await?;
        let current = self.inspect(vec![path]).await?;
        if current
            .first()
            .is_none_or(|item| item.version != selected.version)
        {
            return Err(Error::Expired);
        }
        Ok(current)
    }

    pub(crate) async fn inspect(&self, paths: Vec<String>) -> ProjectResult<Vec<Reference>> {
        if paths.len() > 8
            || paths.iter().enumerate().any(|(i, p)| {
                !valid_path(p)
                    || p.split('/').any(|name| name.eq_ignore_ascii_case(".git"))
                    || paths[..i].contains(p)
            })
        {
            return Err(Error::Invalid);
        }
        if paths.is_empty() {
            return Ok(Vec::new());
        }
        let reader = self.reader.clone();
        let binding = self.scope.binding.clone();
        let permit = READERS.try_acquire().map_err(|_| Failure::Busy)?;
        tokio::task::spawn_blocking(move || {
            let _permit = permit;
            let mut total = 0;
            paths
                .into_iter()
                .map(|path| {
                    let file = reader.read(&path).map_err(Error::Directory)?;
                    total += file.object.content().len();
                    if file.object.media() != "text/plain" || total > TOTAL {
                        return Err(Error::Unsupported);
                    }
                    let mut hash = Sha256::new();
                    for value in [&binding, &path, &file.identity] {
                        hash.update((value.len() as u64).to_be_bytes());
                        hash.update(value.as_bytes());
                    }
                    hash.update(file.object.digest());
                    Ok(Reference {
                        path,
                        version: hash.finalize().into(),
                        file,
                    })
                })
                .collect()
        })
        .await
        .map_err(|e| Failure::Storage(Box::new(e)))?
    }
}

/// Byte-preserving selection. A trailing newline belongs to the preceding line.
#[derive(Clone, Copy)]
pub(crate) struct Lines {
    pub start: usize,
    pub end: usize,
}

impl Lines {
    pub fn select(self, bytes: &[u8]) -> ProjectResult<&[u8]> {
        if self.start == 0 || self.end < self.start || self.end > 262144 {
            return Err(Error::Invalid);
        }
        let mut start = 0;
        let mut end = 0;
        for (i, line) in bytes.split_inclusive(|byte| *byte == b'\n').enumerate() {
            if i + 1 == self.start {
                start = end;
            }
            end += line.len();
            if i + 1 == self.end {
                return Ok(&bytes[start..end]);
            }
        }
        Err(Error::Invalid)
    }
}

/// Only the metadata needed to locate already-authorized input objects.
pub(crate) enum Selection {
    Project {
        path: String,
        version: [u8; 32],
        lines: Option<Lines>,
    },
    Upload {
        id: AttachmentId,
        image: bool,
    },
}

pub(crate) enum Action {
    Compact,
    Message {
        prompt: Zeroizing<String>,
        parts: Vec<Selection>,
        resource: Option<yiwocode_protocol::native::resource::Resource>,
        model: Option<String>,
        effort: Option<String>,
    },
}

impl Action {
    pub(crate) fn paths(&self) -> Vec<String> {
        let Self::Message { parts, .. } = self else {
            return vec![];
        };
        parts
            .iter()
            .filter_map(|p| match p {
                Selection::Project { path, .. } => Some(path.clone()),
                _ => None,
            })
            .collect()
    }

    pub(crate) fn verify(&self, files: &[Reference]) -> ProjectResult<()> {
        let mut actual = files.iter();
        if let Self::Message { parts, .. } = self {
            for p in parts {
                if let Selection::Project {
                    path,
                    version,
                    lines,
                } = p
                {
                    let file = actual
                        .next()
                        .filter(|f| f.path == *path && f.version == *version)
                        .ok_or(Error::Expired)?;
                    if let Some(range) = lines {
                        range.select(file.file.object.content())?;
                    }
                }
            }
        }
        if actual.next().is_some() {
            return Err(Error::Invalid);
        }
        Ok(())
    }
}
