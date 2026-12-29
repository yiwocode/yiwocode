//! A page is delivered only under the original, still-current project grant.
use super::{
    Failure, LoginFlow, PasswordSession,
    projects::{Error, ProjectResult, ProjectStore},
};
use crate::domain::authorization::{ProjectId, WorkspaceId};
use std::{io, sync::Arc};
use tokio::sync::Semaphore;

static READERS: Semaphore = Semaphore::const_new(2);

#[derive(PartialEq, Eq)]
pub(crate) struct Scope {
    pub server: String,
    pub project: ProjectId,
    pub workspace: WorkspaceId,
    pub parent: String,
    pub root: String,
    pub identity: String,
    pub revision: i64,
    pub acl: i64,
}

#[derive(Clone)]
pub(crate) struct GitChange {
    pub path: String,
    pub original: Option<String>,
    pub change: char,
    pub digest: String,
}

pub(crate) struct GitSelection {
    pub staged: bool,
    pub path: String,
}

#[derive(Clone, Copy)]
pub(crate) enum SearchMode {
    Content,
    Path,
    Name,
}

pub(crate) enum Query {
    Branches,
    Git(Option<GitSelection>),
    Search {
        mode: SearchMode,
        path: String,
        needle: String,
        after: Option<String>,
        limit: usize,
    },
    Tree {
        path: String,
        after: Option<String>,
        limit: usize,
    },
    File {
        path: String,
        offset: u64,
        limit: usize,
    },
}

pub(crate) enum Page {
    Branches(Vec<(String, String, bool)>),
    GitStatus {
        revision: u64,
        head: Option<String>,
        branch: Option<String>,
        staged: Vec<GitChange>,
        changes: Vec<GitChange>,
    },
    GitDiff {
        revision: u64,
        selected: GitSelection,
        patch: Option<String>,
    },
    Matches {
        hits: Vec<(String, usize)>,
        next: Option<String>,
    },
    Tree {
        entries: Vec<(String, bool)>,
        next: Option<String>,
    },
    Text {
        first_line: u64,
        previous_offset: Option<u64>,
        size: u64,
        offset: u64,
        text: String,
    },
    Binary {
        size: u64,
    },
}

pub(crate) trait Reader: Send + Sync {
    fn page(&self, query: Query, cancelled: &dyn Fn() -> bool) -> io::Result<Page>;
}

pub(crate) struct Plan {
    pub scope: Scope,
    pub reader: Arc<dyn Reader>,
}

impl<S: ProjectStore> LoginFlow<S> {
    pub(crate) async fn workspace_plan(
        &mut self,
        actor: &PasswordSession,
        workspace: WorkspaceId,
    ) -> ProjectResult<Plan> {
        self.require_access(actor, actor.binding)?;
        self.store
            .workspace_plan(actor, workspace, &*self.clock)
            .await
    }
}

impl Plan {
    pub(crate) async fn inspect(&self, query: Query) -> ProjectResult<Page> {
        let permit = READERS.try_acquire().map_err(|_| Failure::Busy)?;
        let reader = self.reader.clone();
        // Dropping the request closes the receiver. The worker keeps its
        // permit until it observes cancellation and actually exits.
        let (signal, _owner) = tokio::sync::oneshot::channel::<()>();
        tokio::task::spawn_blocking(move || {
            let _permit = permit;
            reader.page(query, &|| signal.is_closed()).map_err(|e| {
                if e.kind() == io::ErrorKind::Unsupported {
                    Error::Unsupported
                } else {
                    Error::Directory(e)
                }
            })
        })
        .await
        .map_err(|e| Failure::Storage(Box::new(e)))?
    }

    pub(crate) fn release(self, current: Self, page: ProjectResult<Page>) -> ProjectResult<Page> {
        if self.scope != current.scope {
            return Err(Error::Conflict);
        }
        page
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    struct Fixture;

    impl Reader for Fixture {
        fn page(&self, _: Query, _: &dyn Fn() -> bool) -> io::Result<Page> {
            Ok(Page::Binary { size: 42 })
        }
    }

    #[test]
    fn workspace_pages_reject_regranted_access_before_release() {
        let grant = |acl| Plan {
            scope: Scope {
                server: "local".into(),
                project: ProjectId::decode("00000000000000000000000000000001").unwrap(),
                workspace: WorkspaceId::decode("00000000000000000000000000000002").unwrap(),
                parent: "parent".into(),
                root: "project".into(),
                identity: "directory".into(),
                revision: 1,
                acl,
            },
            reader: Arc::new(Fixture),
        };
        let plan = grant(2);
        let page = plan
            .reader
            .page(
                Query::File {
                    path: "text".into(),
                    offset: 0,
                    limit: 4,
                },
                &|| false,
            )
            .map_err(Error::Directory);
        assert!(matches!(plan.release(grant(4), page), Err(Error::Conflict)));
    }
}
