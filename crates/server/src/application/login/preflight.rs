//! Inspect a bounded ordered selection. A digest is a comparison value,
//! never a grant. Nothing here creates an outbox or invokes an agent.
use super::{
    Failure, LoginFlow, PasswordSession,
    projects::{Error, ProjectResult},
    sessions::SessionStore,
};
use crate::domain::{
    attachments::Object,
    authorization::{AttachmentId, SessionId},
    profiles::{Launch, Overrides},
};
use sha2::{Digest, Sha256};
use std::sync::Arc;
use tokio::sync::Semaphore;

pub(crate) const TOTAL: usize = 512 * 1024;
static READERS: Semaphore = Semaphore::const_new(2);

#[derive(Clone, PartialEq, Eq)]
pub(crate) enum Source {
    Upload(AttachmentId, bool),
    Project(String),
}

#[derive(Clone)]
pub(crate) struct Query {
    pub session: SessionId,
    pub sources: Vec<Source>,
    pub settings: Overrides,
    pub expected: Option<[u8; 32]>,
}

#[derive(PartialEq, Eq)]
pub(crate) struct Target {
    pub binding: String,
    pub profile: String,
    pub profile_revision: i64,
    pub revision: i64,
    pub launch: Launch,
    pub scope: [u8; 32],
}

pub(crate) struct ProjectFile {
    pub object: Object,
    pub identity: String,
}

pub(crate) trait WorkspaceReader: Send + Sync {
    fn read(&self, path: &str) -> std::io::Result<ProjectFile>;
}

pub(crate) struct Plan {
    pub target: Target,
    pub reader: Option<Arc<dyn WorkspaceReader>>,
    pub uploads: Vec<Object>,
}

pub(crate) struct Preview {
    pub session: SessionId,
    pub target: Target,
    pub parts: Vec<(Source, Object)>,
    pub digest: [u8; 32],
    pub verified: bool,
    pub total: usize,
}

pub(super) fn valid_path(path: &str) -> bool {
    super::projects::valid_root(path)
        && path.split('/').all(|part| {
            let stem = part
                .split('.')
                .next()
                .unwrap_or_default()
                .trim_end()
                .to_ascii_uppercase();
            !matches!(
                stem.as_str(),
                "NUL" | "CON" | "PRN" | "AUX" | "CONIN$" | "CONOUT$"
            ) && !["COM", "LPT"].iter().any(|prefix| {
                stem.strip_prefix(prefix).is_some_and(|s| {
                    matches!(
                        s,
                        "1" | "2" | "3" | "4" | "5" | "6" | "7" | "8" | "9" | "¹" | "²" | "³"
                    )
                })
            }) && !part.contains(['*', '?', '"', '<', '>', '|'])
                && !part
                    .chars()
                    .any(|c| matches!(c,'\u{202a}'..='\u{202e}'|'\u{2066}'..='\u{2069}'))
        })
}

impl<S: SessionStore> LoginFlow<S> {
    pub(crate) async fn input_plan(
        &mut self,
        actor: &PasswordSession,
        query: &Query,
    ) -> ProjectResult<Plan> {
        self.require_access(actor, actor.binding)?;
        if !(1..=8).contains(&query.sources.len()) {
            return Err(Error::Invalid);
        }
        for (i, source) in query.sources.iter().enumerate() {
            if matches!(source,Source::Project(path) if !valid_path(path))
                || query.sources[..i].contains(source)
            {
                return Err(Error::Invalid);
            }
        }
        self.store.input_plan(actor, query, &*self.clock).await
    }
}

fn field(hash: &mut Sha256, value: &str) {
    hash.update((value.len() as u64).to_be_bytes());
    hash.update(value.as_bytes());
}

impl Plan {
    // Release the service lock before touching the workspace. A cancelled
    // request cannot give its blocking I/O slot to another caller early.
    pub(crate) async fn inspect(&self, query: &Query) -> ProjectResult<Vec<ProjectFile>> {
        let paths: Vec<_> = query
            .sources
            .iter()
            .filter_map(|s| match s {
                Source::Project(path) => Some(path.clone()),
                _ => None,
            })
            .collect();
        if paths.is_empty() {
            return Ok(Vec::new());
        }
        let reader = self.reader.clone().ok_or(Error::Forbidden)?;
        let permit = READERS.try_acquire().map_err(|_| Failure::Busy)?;
        let mut total: usize = self.uploads.iter().map(|item| item.content().len()).sum();
        tokio::task::spawn_blocking(move || {
            let _permit = permit;
            let mut files = Vec::new();
            for path in paths {
                let file = reader.read(&path).map_err(Error::Directory)?;
                total += file.object.content().len();
                if total > TOTAL {
                    return Err(Error::Invalid);
                }
                files.push(file);
            }
            Ok(files)
        })
        .await
        .map_err(|e| Failure::Storage(Box::new(e)))?
    }

    pub(crate) fn release(
        self,
        current: Self,
        query: Query,
        files: Vec<ProjectFile>,
    ) -> ProjectResult<Preview> {
        let receiver = self.target.launch;
        self.release_for(&current, query, files, receiver, false)
    }

    // The source remains pinned. A handoff reviews a separate receiver
    // whose capabilities have been checked in both authorized reads.
    pub(super) fn release_for(
        mut self,
        current: &Self,
        query: Query,
        files: Vec<ProjectFile>,
        receiver: Launch,
        reserve: bool,
    ) -> ProjectResult<Preview> {
        if self.target != current.target || self.uploads != current.uploads {
            return Err(Error::Conflict);
        }
        // The reservation CAS commits the next revision. Compute its
        // projection only after matching both actual source reads.
        if reserve {
            self.target.revision = self
                .target
                .revision
                .checked_add(1)
                .filter(|v| *v < 9_007_199_254_740_991)
                .ok_or(Error::Conflict)?;
        }
        let mut hash = Sha256::new();
        hash.update(self.target.scope);
        field(&mut hash, &self.target.binding);
        field(&mut hash, &self.target.profile);
        hash.update(self.target.profile_revision.to_be_bytes());
        hash.update(self.target.revision.to_be_bytes());
        field(&mut hash, self.target.launch.model());
        field(&mut hash, self.target.launch.reasoning());
        let mut uploads = self.uploads.into_iter();
        let mut files = files.into_iter();
        let mut parts = Vec::new();
        let mut total = 0;
        for source in query.sources {
            let object = match &source {
                Source::Project(path) => {
                    let file = files.next().ok_or(Failure::InvalidState)?;
                    hash.update([0]);
                    field(&mut hash, path);
                    field(&mut hash, &file.identity);
                    file.object
                }
                Source::Upload(id, image) => {
                    let upload = uploads.next().ok_or(Failure::InvalidState)?;
                    if *image != (upload.media() == "image/png") {
                        return Err(Error::Invalid);
                    }
                    hash.update([if *image { 2 } else { 1 }]);
                    field(&mut hash, &id.encode());
                    upload
                }
            };
            total += object.content().len();
            if total > TOTAL {
                return Err(Error::Invalid);
            }
            if receiver.model() == "compact" && object.media() != "text/plain" {
                return Err(Error::Unsupported);
            }
            field(&mut hash, object.name());
            field(&mut hash, object.media());
            hash.update(object.digest());
            parts.push((source, object));
        }
        if uploads.next().is_some() || files.next().is_some() {
            return Err(Failure::InvalidState.into());
        }
        let digest = hash.finalize().into();
        if query.expected.is_some_and(|v| v != digest) {
            return Err(Error::Conflict);
        }
        Ok(Preview {
            session: query.session,
            target: self.target,
            parts,
            digest,
            total,
            verified: query.expected.is_some(),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use zeroize::Zeroizing;
    fn plan(revision: i64) -> Plan {
        Plan {
            target: Target {
                binding: "binding".into(),
                profile: "mock".into(),
                profile_revision: 1,
                revision,
                launch: Launch::default(),
                scope: [1; 32],
            },
            reader: None,
            uploads: vec![],
        }
    }
    fn query(expected: Option<[u8; 32]>) -> Query {
        Query {
            session: SessionId::from(1),
            sources: vec![Source::Project("item".into())],
            settings: Overrides::default(),
            expected,
        }
    }
    fn file() -> ProjectFile {
        ProjectFile {
            identity: "fixture".into(),
            object: Object::project("item".into(), Zeroizing::new(vec![42])).unwrap(),
        }
    }
    #[test]
    fn changed_authority_or_binding_during_io_never_releases_a_preview() {
        let mut revised = plan(1);
        revised.target.scope = [2; 32];
        let mut rebound = plan(1);
        rebound.target.binding = "new".into();
        for current in [revised, rebound, plan(2)] {
            assert!(matches!(
                plan(1).release(current, query(None), vec![file()]),
                Err(Error::Conflict)
            ));
        }
        let first = plan(1).release(plan(1), query(None), vec![file()]).unwrap();
        let checked = plan(1)
            .release(plan(1), query(Some(first.digest)), vec![file()])
            .unwrap();
        assert!(checked.verified);
        assert_eq!(checked.parts[0].1.content(), [42]);
    }
    #[test]
    fn portable_relative_names_only() {
        for path in [
            "../other",
            "/absolute",
            "CON.txt",
            "lpt9",
            "sub/COM¹.bin",
            "foo:bar",
            "bad.",
            "bad ",
            "a//b",
            "a\\b",
            "dir/a\u{202e}b",
        ] {
            assert!(!valid_path(path));
        }
        assert!(valid_path("folder/test file.txt"));
    }
}
