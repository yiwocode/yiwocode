//! The registered identity must still be the directory we open.
//! Only read through the validated handle. Never deliver by reopening a path.
mod pages;
pub(crate) mod setup;
use super::Parent;
use crate::application::login::preflight::{ProjectFile, WorkspaceReader};
use crate::domain::attachments::{MAX_BYTES, Object};
use crate::domain::workspace::valid_path;
pub(crate) use pages::{managed, preview};
use std::{
    fs::File,
    io::{self, Read},
    sync::Arc,
};
use zeroize::Zeroizing;

#[derive(Clone)]
pub(crate) struct Workspace {
    pub parent: Arc<Parent>,
    pub root: String,
    pub identity: String,
    pub managed: Option<managed::Link>,
}

fn invalid() -> io::Error {
    io::ErrorKind::InvalidInput.into()
}

impl WorkspaceReader for Workspace {
    fn read(&self, path: &str) -> io::Result<ProjectFile> {
        self.verify_managed()?;
        let file = self.open(path)?.read_input()?;
        self.verify_managed()?;
        Ok(file)
    }
}

// Keep the validated handle, name and registration inseparable. The second
// lookup only checks for substitution and never supplies the content.
struct OpenFile<'a> {
    workspace: &'a Workspace,
    path: &'a str,
    file: File,
    identity: String,
}

impl Workspace {
    fn visible(&self, path: &str) -> bool {
        self.managed.is_none()
            || !path
                .split('/')
                .any(|part| part.eq_ignore_ascii_case(".git"))
    }

    // Case folding and short names can give the pointer a second spelling.
    fn check_file(&self, path: &str, identity: &str) -> io::Result<()> {
        if self.managed.is_some()
            && !path.contains('/')
            && self.open_node(".git", false)?.identity == identity
        {
            return Err(invalid());
        }
        Ok(())
    }

    fn open<'a>(&'a self, path: &'a str) -> io::Result<OpenFile<'a>> {
        if !valid_path(&self.root) || !valid_path(path) || !self.visible(path) {
            return Err(invalid());
        }
        let (file, identity) = self.open_relative(path)?;
        self.check_file(path, &identity)?;
        Ok(OpenFile {
            workspace: self,
            path,
            file,
            identity,
        })
    }
}

impl OpenFile<'_> {
    fn read_input(self) -> io::Result<ProjectFile> {
        let Self {
            workspace,
            file,
            identity,
            path,
        } = self;
        let before = file.metadata()?;
        if !before.is_file() || before.len() > MAX_BYTES as u64 {
            return Err(invalid());
        }
        let mut data = Zeroizing::new(Vec::with_capacity(before.len() as usize));
        (&file).take(MAX_BYTES as u64 + 1).read_to_end(&mut data)?;
        let (current, new_identity) = workspace.open_relative(path)?;
        let after = current.metadata()?;
        if data.len() as u64 != before.len()
            || after.len() != before.len()
            || after.modified()? != before.modified()?
            || identity != new_identity
        {
            return Err(invalid());
        }
        let name = path.rsplit('/').next().ok_or_else(invalid)?;
        let object = Object::project(name.into(), data).ok_or_else(invalid)?;
        Ok(ProjectFile { object, identity })
    }
}

/// Hold the original handle until the adapter checks the native acknowledgement.
pub(crate) struct Subdirectory(Node);

impl Workspace {
    /// Compare the opened file, contents and timestamp through the same handle.
    pub(crate) fn read_stamp(&self, path: &str, identity: &str, bytes: &[u8]) -> io::Result<u64> {
        self.verify_managed()?;
        let file = self.open(path)?;
        let modified = file.file.metadata()?.modified()?;
        let current = file.read_input()?;
        if current.identity != identity || current.object.content() != bytes {
            return Err(invalid());
        }
        let second = self.open(path)?;
        if second.identity != identity || second.file.metadata()?.modified()? != modified {
            return Err(invalid());
        }
        self.verify_managed()?;
        modified
            .duration_since(std::time::UNIX_EPOCH)
            .map_err(|_| invalid())?
            .as_nanos()
            .try_into()
            .map_err(|_| invalid())
    }

    pub(crate) fn subdirectory(
        &self,
        name: &str,
        prior: Option<&Subdirectory>,
    ) -> io::Result<Subdirectory> {
        if !valid_path(name) || name.is_empty() || !self.visible(name) {
            return Err(invalid());
        }
        self.verify_checkout()?;
        let node = self.open_node(name, true)?;
        if prior.is_some_and(|expected| expected.0.identity != node.identity) {
            return Err(invalid());
        }
        Ok(Subdirectory(node))
    }
}

struct Node {
    file: File,
    identity: String,
    #[cfg(windows)]
    _guards: Vec<File>,
}

impl Workspace {
    fn open_relative(&self, path: &str) -> io::Result<(File, String)> {
        let node = self.open_node(path, false)?;
        Ok((node.file, node.identity))
    }
}

#[cfg(unix)]
impl Workspace {
    fn open_node(&self, path: &str, directory: bool) -> io::Result<Node> {
        use rustix::fs::{Mode, OFlags};
        use std::os::unix::fs::MetadataExt;
        fn child(dir: &File, path: &str, flags: OFlags) -> io::Result<File> {
            let flags = flags | OFlags::CLOEXEC | OFlags::NOFOLLOW;
            #[cfg(target_os = "linux")]
            {
                use rustix::fs::{ResolveFlags, openat2};
                Ok(File::from(openat2(
                    dir,
                    path,
                    flags,
                    Mode::empty(),
                    ResolveFlags::BENEATH | ResolveFlags::NO_SYMLINKS | ResolveFlags::NO_XDEV,
                )?))
            }
            #[cfg(not(target_os = "linux"))]
            {
                use rustix::fs::openat;
                let volume = dir.metadata()?.dev();
                let mut parent = dir.try_clone()?;
                let mut parts = path.split('/').peekable();
                while let Some(part) = parts.next() {
                    let mode = if parts.peek().is_some() {
                        OFlags::DIRECTORY | OFlags::RDONLY | OFlags::CLOEXEC | OFlags::NOFOLLOW
                    } else {
                        flags
                    };
                    parent = File::from(openat(&parent, part, mode, Mode::empty())?);
                    if parent.metadata()?.dev() != volume {
                        return Err(invalid());
                    }
                }
                Ok(parent)
            }
        }
        // The administrator's registration picker starts at the pinned parent.
        let root = if self.root.is_empty() && self.identity == self.parent.identity {
            self.parent.directory.try_clone()?
        } else {
            child(
                &self.parent.directory,
                &self.root,
                OFlags::RDONLY | OFlags::DIRECTORY,
            )?
        };
        if super::identity(&root)? != self.identity {
            return Err(invalid());
        }
        if directory {
            let file = if path.is_empty() {
                root
            } else {
                child(&root, path, OFlags::RDONLY | OFlags::DIRECTORY)?
            };
            return Ok(Node {
                identity: super::identity(&file)?,
                file,
            });
        }
        let file = child(
            &root,
            path,
            OFlags::RDONLY | OFlags::NONBLOCK | OFlags::NOCTTY,
        )?;
        let meta = file.metadata()?;
        if !meta.is_file() || meta.nlink() != 1 {
            return Err(invalid());
        }
        Ok(Node {
            file,
            identity: format!(
                "{}:{}:{}:{}",
                meta.dev(),
                meta.ino(),
                meta.ctime(),
                meta.ctime_nsec()
            ),
        })
    }
}

#[cfg(windows)]
impl Workspace {
    fn open_node(&self, path: &str, directory: bool) -> io::Result<Node> {
        self.open_guarded(path, directory, false)
    }

    fn open_install_parent(&self, path: &str) -> io::Result<Node> {
        self.open_guarded(path, true, true)
    }

    fn open_guarded(&self, path: &str, directory: bool, install: bool) -> io::Result<Node> {
        use std::{fs::OpenOptions, os::windows::fs::OpenOptionsExt};
        const SHARE_READ: u32 = 1;
        const SHARE_WRITE: u32 = 2;
        let mut guards = Vec::new();
        let mut absolute = self.parent.directory.clone();
        let mut add = |part: &str, dir: bool, destination: bool| -> io::Result<(File, String)> {
            if !part.is_empty() {
                absolute.push(part);
            }
            let file = OpenOptions::new()
                .read(true)
                // Hard-link creation opens its destination directory for writing.
                // Keep delete sharing disabled on it and all ancestors.
                .share_mode(if destination {
                    SHARE_READ | SHARE_WRITE
                } else {
                    SHARE_READ
                })
                .custom_flags(0x0200_0000 | 0x0020_0000)
                .open(&absolute)?;
            let meta = file.metadata()?;
            if super::super::data::redirected(&meta)
                || (if dir { !meta.is_dir() } else { !meta.is_file() })
            {
                return Err(invalid());
            }
            let id = super::windows_info(&absolute, !dir)?;
            Ok((file, id))
        };
        let (parent, base) = add("", true, false)?;
        if base != self.parent.identity {
            return Err(invalid());
        }
        guards.push(parent);
        let mut root = String::new();
        let mut roots = self.root.split('/').peekable();
        while let Some(part) = roots.next() {
            let destination = install && path.is_empty() && roots.peek().is_none();
            let (file, id) = add(part, true, destination)?;
            guards.push(file);
            root = id;
        }
        if root != self.identity {
            return Err(invalid());
        }
        if directory && path.is_empty() {
            return Ok(Node {
                file: guards.pop().ok_or_else(invalid)?,
                identity: root,
                _guards: guards,
            });
        }
        let mut components = path.split('/').peekable();
        while let Some(part) = components.next() {
            if components.peek().is_none() {
                let (file, identity) = add(part, directory, install)?;
                return Ok(Node {
                    file,
                    identity,
                    _guards: guards,
                });
            }
            guards.push(add(part, true, false)?.0);
        }
        Err(invalid())
    }
}

impl Workspace {
    /// Bind a native approval to a checked file or to absence under a
    /// particular parent. A failed lookup never authorizes replacement.
    pub(crate) fn approval_source(
        &self,
        path: &str,
    ) -> io::Result<(String, Option<Zeroizing<String>>)> {
        self.verify_managed()?;
        if !valid_path(path) || !self.visible(path) {
            return Err(invalid());
        }
        let (directory, _) = path.rsplit_once('/').unwrap_or(("", ""));
        let parent = self.open_node(directory, true)?;
        let result = match self.open(path) {
            Ok(file) => {
                let file = file.read_input()?;
                let text = std::str::from_utf8(file.object.content()).map_err(|_| invalid())?;
                (file.identity, Some(Zeroizing::new(text.to_owned())))
            }
            Err(e) if e.kind() == io::ErrorKind::NotFound => (parent.identity, None),
            Err(e) => return Err(e),
        };
        self.verify_managed()?;
        Ok(result)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{fs, path::PathBuf};

    pub(super) struct Fixture(pub(super) PathBuf);

    impl Drop for Fixture {
        fn drop(&mut self) {
            fs::remove_dir_all(&self.0).unwrap();
        }
    }

    pub(super) fn setup(label: &str) -> (Fixture, Workspace) {
        let path = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("../../build/tmp")
            .join(format!("workspace-{label}-{}", std::process::id()));
        fs::create_dir(&path).unwrap();
        let fixture = Fixture(path.clone());
        let parent = path.join("allowed");
        let data = path.join("data");
        fs::create_dir(&data).unwrap();
        fs::create_dir_all(parent.join("project/sub")).unwrap();
        fs::write(parent.join("project/sub/file"), b"inside").unwrap();
        let parent = Parent::open(&parent, &data).unwrap();
        let identity = parent.identify("project").unwrap();
        (
            fixture,
            Workspace {
                parent,
                managed: None,
                root: "project".into(),
                identity,
            },
        )
    }

    #[test]
    fn claude_registration_requires_the_same_strict_project_directory() {
        let (_fixture, workspace) = setup("root-check");
        let first = workspace.subdirectory("sub", None).unwrap();
        workspace.subdirectory("sub", Some(&first)).unwrap();
        for path in ["", "..", "/sub", "sub/file"] {
            assert!(workspace.subdirectory(path, None).is_err());
        }
        #[cfg(unix)]
        {
            let project = _fixture.0.join("allowed/project");
            std::os::unix::fs::symlink("sub", project.join("alias")).unwrap();
            assert!(workspace.subdirectory("alias", None).is_err());
            std::fs::rename(project.join("sub"), project.join("other")).unwrap();
            std::fs::create_dir(project.join("sub")).unwrap();
            assert!(workspace.subdirectory("sub", Some(&first)).is_err());
        }
    }

    #[cfg(unix)]
    #[test]
    fn workspace_pages_unknown_entry_type() {
        use rustix::fs::FileType;
        let (fixture, workspace) = setup("unknown-type");
        let project = fixture.0.join("allowed/project");
        std::os::unix::fs::symlink("sub/file", project.join("link")).unwrap();
        let root = workspace.open_node("", true).unwrap();
        let sub = workspace.open_node("sub", true).unwrap();
        let lookup =
            |node: &Node, name: &str| pages::entry_type(node, name, FileType::Unknown).unwrap();
        assert_eq!(lookup(&root, "sub"), Some(FileType::Directory));
        assert_eq!(lookup(&sub, "file"), Some(FileType::RegularFile));
        assert_eq!(lookup(&root, "link"), Some(FileType::Symlink));
        assert_eq!(lookup(&root, "."), None);
        assert_eq!(lookup(&root, ".."), None);
    }

    #[tokio::test]
    async fn workspace_search_cancellation_reaches_the_running_scan() {
        use crate::application::login::workspace::{Page, Plan, Query, Reader, Scope};
        use crate::domain::authorization::{ProjectId, WorkspaceId};
        use std::{
            cell::Cell,
            time::{Duration, Instant},
        };
        use tokio::{sync::mpsc, time::timeout};

        struct Observed {
            workspace: Workspace,
            events: mpsc::Sender<&'static str>,
        }

        impl Reader for Observed {
            fn page(&self, query: Query, cancelled: &dyn Fn() -> bool) -> io::Result<Page> {
                let count = Cell::new(0);
                let result = self.workspace.page(query, &|| {
                    count.set(count.get() + 1);
                    if count.get() == 100 {
                        self.events.try_send("scanning").unwrap();
                        let start = Instant::now();
                        while !cancelled() && start.elapsed() < Duration::from_secs(1) {
                            std::thread::sleep(Duration::from_millis(1));
                        }
                    }
                    cancelled()
                });
                let interrupted =
                    matches!(&result, Err(e) if e.kind() == io::ErrorKind::Interrupted);
                self.events
                    .try_send(if interrupted {
                        "stopped"
                    } else {
                        "unexpected result"
                    })
                    .unwrap();
                result
            }
        }

        let (fixture, workspace) = setup("search-cancel");
        for i in 0..256 {
            fs::write(
                fixture.0.join(format!("allowed/project/file-{i}")),
                b"needle",
            )
            .unwrap();
        }
        let (events, mut observed) = mpsc::channel(2);
        let plan = Plan {
            scope: Scope {
                server: "fixture".into(),
                project: ProjectId::decode("00000000000000000000000000000001").unwrap(),
                workspace: WorkspaceId::decode("00000000000000000000000000000002").unwrap(),
                parent: workspace.parent.identity.clone(),
                root: workspace.root.clone(),
                identity: workspace.identity.clone(),
                revision: 1,
                acl: 1,
            },
            reader: Arc::new(Observed { workspace, events }),
        };
        let owner = tokio::spawn(async move {
            plan.inspect(Query::Search {
                mode: crate::application::login::workspace::SearchMode::Content,
                path: String::new(),
                needle: "needle".into(),
                after: None,
                limit: 5,
            })
            .await
        });
        let wait = Duration::from_secs(3);
        assert_eq!(
            timeout(wait, observed.recv()).await.unwrap(),
            Some("scanning")
        );
        owner.abort();
        assert!(matches!(owner.await,Err(e) if e.is_cancelled()));
        assert_eq!(
            timeout(wait, observed.recv()).await.unwrap(),
            Some("stopped")
        );
        // Both the request and the worker released their last reader references.
        assert_eq!(timeout(wait, observed.recv()).await.unwrap(), None);
    }

    #[test]
    fn workspace_rejects_unsafe_paths_at_open() {
        let (_fixture, mut workspace) = setup("validation");
        assert_eq!(
            workspace.read("sub/file").unwrap().object.content(),
            b"inside"
        );
        for path in [
            "sub//file",
            "sub/./file",
            "sub/../sub/file",
            "/sub/file",
            "../file",
            "C:relative",
            "a\\b",
            "CON.txt",
            "bad.",
            "sub/file:stream",
        ] {
            assert!(
                matches!(workspace.open(path), Err(e) if e.kind()==io::ErrorKind::InvalidInput),
                "{path}"
            );
        }
        workspace.root = "./project".into();
        assert!(workspace.open("sub/file").is_err());
    }

    #[cfg(unix)]
    #[test]
    fn workspace_substitution_before_and_after_open_fails_closed() {
        use std::os::unix::fs::symlink;
        let (fixture, workspace) = setup("substitution");
        let project = fixture.0.join("allowed/project");
        let outside = fixture.0.join("outside");
        fs::create_dir(&outside).unwrap();
        fs::write(outside.join("file"), b"outside sentinel").unwrap();
        let path = "sub/file";
        let mut opened = workspace.open(path).unwrap();
        assert!(valid_path(path));
        std::thread::scope(|scope| {
            scope.spawn(|| {
                fs::rename(project.join("sub"), project.join("prior")).unwrap();
                symlink(&outside, project.join("sub")).unwrap();
            });
        });
        assert!(workspace.open(path).is_err());
        let mut bytes = [0; 6];
        opened.file.read_exact(&mut bytes).unwrap();
        assert_eq!(&bytes, b"inside");
        std::io::Seek::rewind(&mut opened.file).unwrap();
        assert!(opened.read_input().is_err());
        assert_eq!(fs::read(outside.join("file")).unwrap(), b"outside sentinel");
    }
}
