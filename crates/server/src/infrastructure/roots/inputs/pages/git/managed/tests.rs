//! Only service-created sibling trees may use the linked read path.
use super::*;
use crate::application::login::workspace::{GitSelection, Page, Query, Reader};
use crate::infrastructure::roots::inputs::tests::{Fixture, setup};

const NAME: &str = "yiwo-00000000000000000000000000000002";

fn git(root: &Path, args: &[&str]) -> String {
    let budget = Budget {
        start: Instant::now(),
        cancelled: &|| false,
    };
    let data = process::run(root, args, false, budget).unwrap();
    String::from_utf8(data).unwrap().trim_end().to_owned()
}

fn linked(label: &str) -> (Fixture, Workspace) {
    let (fixture, ws) = setup(label);
    let project = ws.parent.location.join(&ws.root);
    git(&project, &["init", "--initial-branch=main"]);
    git(&project, &["add", "sub/file"]);
    let tree = git(&project, &["write-tree"]);
    let oid = git(
        &project,
        &[
            "-c",
            "user.name=Fixture",
            "-c",
            "user.email=fixture@example.invalid",
            "commit-tree",
            &tree,
            "-m",
            "fixture",
        ],
    );
    for branch in ["main", "linked", "ready"] {
        git(
            &project,
            &["update-ref", &format!("refs/heads/{branch}"), &oid],
        );
    }
    git(&project, &["pack-refs", "--all"]);
    let prepared = prepare(ws, NAME.into(), "linked".into(), oid, None, &|| false).unwrap();
    prepared.publish(&|| false).unwrap();
    let mut linked = live_tree(&prepared.source, NAME).unwrap();
    linked.managed = Some(Link {
        root: prepared.source.root.clone(),
        identity: prepared.source.identity.clone(),
        repository: prepared.proof.repository.clone(),
        admin: prepared.proof.admin.clone(),
        branch: prepared.branch.clone(),
    });
    (fixture, linked)
}

#[test]
fn managed_snapshot_uses_linked_head_index_and_files() {
    let (_fixture, ws) = linked("managed-read");
    let project = ws.parent.location.join("project");
    let working = ws.parent.location.join(NAME);
    fs::write(project.join("sub/file"), "only default\n").unwrap();
    git(&project, &["add", "sub/file"]);
    fs::write(working.join("sub/file"), "only linked index\n").unwrap();
    git(&working, &["add", "sub/file"]);
    fs::write(working.join("sub/file"), "only linked tree\n").unwrap();
    let main_index = project.join(".git/index");
    let linked_index = project.join(".git/worktrees").join(NAME).join("index");
    let indexes = || {
        (
            fs::read(&main_index).unwrap(),
            fs::read(&linked_index).unwrap(),
        )
    };
    let before = indexes();
    // A live config would stop Git from even parsing this repository.
    fs::write(project.join(".git/config"), "[invalid").unwrap();
    let Page::GitStatus {
        branch,
        staged,
        changes,
        ..
    } = ws.page(Query::Git(None), &|| false).unwrap()
    else {
        panic!("missing status")
    };
    assert_eq!(branch.as_deref(), Some("linked"));
    assert_eq!(staged.len(), 1);
    assert_eq!(changes.len(), 1);
    for staged in [true, false] {
        let query = Query::Git(Some(GitSelection {
            staged,
            path: "sub/file".into(),
        }));
        let Page::GitDiff {
            patch: Some(patch), ..
        } = ws.page(query, &|| false).unwrap()
        else {
            panic!("missing patch")
        };
        assert!(!patch.contains("only default"));
        assert!(patch.contains("only linked index"));
        assert_eq!(patch.contains("only linked tree"), !staged);
    }
    assert_eq!(indexes(), before);
}

#[test]
fn local_branches_mark_busy_trees_and_omit_aliases() {
    let (_fixture, ws) = linked("managed-branches");
    let project = live_tree(&ws, "project").unwrap();
    let root = ws.parent.location.join("project");
    let oid = git(&root, &["rev-parse", "HEAD"]);
    git(&root, &["update-ref", "refs/heads/new/topic", &oid]);
    git(
        &root,
        &["symbolic-ref", "refs/heads/alias", "refs/heads/ready"],
    );
    for reader in [&ws, &project] {
        let Page::Branches(branches) = reader.page(Query::Branches, &|| false).unwrap() else {
            panic!("missing local branches")
        };
        assert_eq!(
            branches,
            [
                ("linked".into(), oid.clone(), true),
                ("main".into(), oid.clone(), true),
                ("new/topic".into(), oid.clone(), false),
                ("ready".into(), oid.clone(), false),
            ]
        );
    }
    for i in 0..253 {
        fs::write(
            root.join(format!(".git/refs/heads/other-{i}")),
            format!("{oid}\n"),
        )
        .unwrap();
    }
    assert!(ws.page(Query::Branches, &|| false).is_err());
}

fn file(path: &str) -> Query {
    Query::File {
        path: path.into(),
        offset: 0,
        limit: 128,
    }
}

#[test]
fn managed_files_and_search_keep_git_metadata_private() {
    use crate::application::login::preflight::WorkspaceReader;
    let (_fixture, ws) = linked("managed-files");
    fs::write(
        ws.parent.location.join(NAME).join("sub/file"),
        "linked only",
    )
    .unwrap();
    assert_eq!(
        ws.read("sub/file").unwrap().object.content(),
        b"linked only"
    );
    assert!(
        matches!(ws.page(file("sub/file"), &||false), Ok(Page::Text { text, .. }) if text=="linked only")
    );
    assert!(ws.page(file(".git"), &|| false).is_err());
    assert!(ws.read(".git").is_err());
    let tree = Query::Tree {
        path: String::new(),
        after: None,
        limit: 50,
    };
    assert!(
        matches!(ws.page(tree, &|| false), Ok(Page::Tree{entries, ..}) if entries == [("sub".to_owned(),true)])
    );
    let search = Query::Search {
        mode: crate::application::login::workspace::SearchMode::Content,
        path: String::new(),
        needle: "gitdir".into(),
        after: None,
        limit: 50,
    };
    assert!(matches!(ws.page(search, &|| false), Ok(Page::Matches {hits,..}) if hits.is_empty()));
}

#[test]
fn managed_refuses_substitution_until_the_registration_is_restored() {
    use crate::application::login::preflight::WorkspaceReader;
    let (_fixture, ws) = linked("managed-substitution");
    let tree = ws.parent.location.join(NAME);
    let repo = ws.parent.location.join("project/.git");
    let admin = repo.join("worktrees").join(NAME);
    for (file_name, other) in [
        (tree.join(".git"), "gitdir: ../project/.git\n"),
        (admin.join("gitdir"), "../project/.git\n"),
        (admin.join("commondir"), "../../..\n"),
        (admin.join("HEAD"), "ref: refs/heads/main\n"),
    ] {
        let original = fs::read(&file_name).unwrap();
        fs::write(&file_name, other).unwrap();
        assert!(ws.verify_checkout().is_err());
        assert!(ws.verify_managed().is_err());
        assert!(ws.page(Query::Git(None), &|| false).is_err());
        assert!(ws.page(file("sub/file"), &|| false).is_err());
        assert!(ws.read("sub/file").is_err());
        fs::write(file_name, original).unwrap();
        ws.verify_managed().unwrap();
    }
    let packed = repo.join("packed-refs");
    let saved = repo.join("packed-refs.saved");
    fs::rename(&packed, &saved).unwrap();
    ws.verify_checkout().unwrap();
    assert!(ws.verify_managed().is_err());
    fs::rename(saved, packed).unwrap();

    let prior = admin.with_extension("saved");
    fs::rename(&admin, &prior).unwrap();
    fs::create_dir(&admin).unwrap();
    for name in ["HEAD", "index", "commondir", "gitdir"] {
        fs::copy(prior.join(name), admin.join(name)).unwrap();
    }
    assert!(ws.verify_checkout().is_err());
    assert!(ws.page(Query::Git(None), &|| false).is_err());
    fs::remove_dir_all(&admin).unwrap();
    fs::rename(prior, &admin).unwrap();
    for path in [admin.join("index"), admin, repo, tree] {
        let saved = path.with_extension("original");
        fs::rename(&path, &saved).unwrap();
        assert!(ws.verify_checkout().is_err());
        assert!(ws.page(Query::Git(None), &|| false).is_err());
        fs::rename(&saved, &path).unwrap();
    }
    assert!(ws.page(Query::Git(None), &|| false).is_ok());
}

#[test]
fn rename_expired_before_publication_preserves_refs() {
    let (_fixture, ws) = linked("rename-expiry");
    let project = live_tree(&ws, "project").unwrap();
    let root = ws.parent.location.join("project");
    let oid = git(&root, &["rev-parse", "HEAD"]);
    git(
        &root,
        &[
            "-c",
            "core.logAllRefUpdates=false",
            "update-ref",
            "refs/heads/fresh",
            &oid,
        ],
    );
    let name = "yiwo-00000000000000000000000000000003";
    let created = prepare(
        project,
        name.into(),
        "fresh".into(),
        oid.clone(),
        None,
        &|| false,
    )
    .unwrap();
    created.publish(&|| false).unwrap();
    let mut ready = prepare(
        created.source,
        name.into(),
        "fresh".into(),
        oid.clone(),
        Some(created.proof),
        &|| false,
    )
    .unwrap()
    .with_destination(Some("target".into()), &|| false)
    .unwrap();
    ready.start -= std::time::Duration::from_secs(3);
    let result = ready.apply(&[3; 16], &|| false);
    assert_eq!(git(&root, &["branch", "--list", "target"]), "");
    assert_eq!(git(&root, &["rev-parse", "fresh"]), oid);
    assert_eq!(
        fs::read_to_string(root.join(".git/worktrees").join(name).join("HEAD")).unwrap(),
        "ref: refs/heads/fresh\n"
    );
    assert!(!result.unwrap());
}
