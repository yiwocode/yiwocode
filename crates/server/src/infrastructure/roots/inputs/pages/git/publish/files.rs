//! Resolve each public parent from the pinned workspace. All private names
//! are unique within a freshly created service-owned directory.
use super::{Workspace, invalid, io};
use std::{fs, path::Path};

pub(super) fn split(path: &str) -> (&str, &str) {
    path.rsplit_once('/').unwrap_or(("", path))
}

pub(super) fn ensure(ws: &Workspace, path: &str) -> io::Result<()> {
    if path.is_empty() {
        return Ok(());
    }
    match ws.open_node(path, true) {
        Ok(_) => return Ok(()),
        Err(e) if e.kind() == io::ErrorKind::NotFound => (),
        Err(e) => return Err(e),
    }
    let (parent, name) = split(path);
    ensure(ws, parent)?;
    let dir = ws.open_node(parent, true)?;
    #[cfg(unix)]
    rustix::fs::mkdirat(&dir.file, name, rustix::fs::Mode::RWXU)?;
    #[cfg(windows)]
    {
        let _held = &dir;
        fs::create_dir(ws.parent.location.join(&ws.root).join(parent).join(name))?;
    }
    ws.open_node(path, true)?;
    Ok(())
}

pub(super) enum Move<'a> {
    Install(&'a mut dyn FnMut()),
    Withdraw,
    Replace,
}

pub(super) fn transfer(
    ws: &Workspace,
    path: &str,
    area: &Path,
    item: &str,
    op: Move<'_>,
) -> io::Result<()> {
    let (parent, name) = split(path);
    let dir = ws.open_node(parent, true)?;
    #[cfg(unix)]
    {
        use rustix::fs::{RenameFlags, renameat_with};
        let private = fs::File::open(area)?;
        match op {
            Move::Install(installed) => {
                renameat_with(&private, item, &dir.file, name, RenameFlags::NOREPLACE)?;
                installed();
            }
            Move::Withdraw => {
                renameat_with(&dir.file, name, &private, item, RenameFlags::NOREPLACE)?
            }
            Move::Replace => renameat_with(&private, item, &dir.file, name, RenameFlags::EXCHANGE)?,
        }
    }
    #[cfg(windows)]
    {
        let live = ws.parent.location.join(&ws.root).join(parent).join(name);
        let private = area.join(item);
        let install = |installed: &mut dyn FnMut()| -> io::Result<()> {
            let linked = fs::hard_link(&private, &live);
            #[cfg(test)]
            if let Err(error) = &linked {
                eprintln!(
                    "Git hard link failed with OS code {:?}",
                    error.raw_os_error()
                );
            }
            linked?;
            installed();
            fs::remove_file(&private)
        };
        match op {
            Move::Install(installed) => install(installed)?,
            Move::Withdraw => fs::rename(live, private)?,
            Move::Replace => {
                // Private destinations are fresh. Never use a replacing
                // Windows rename to install onto a public name.
                let old = area.join(format!("old-{item}"));
                fs::rename(&live, &old)?;
                install(&mut || {})?;
                fs::rename(old, private)?;
            }
        }
    }
    if ws.open_node(parent, true)?.identity != dir.identity {
        return Err(invalid());
    }
    Ok(())
}

#[cfg(all(test, unix))]
#[test]
fn counts_public_lock_before_parent_recheck() {
    let (fixture, ws) = crate::infrastructure::roots::inputs::tests::setup("git-lock-parent");
    let area = fixture.0.join("data");
    let project = fixture.0.join("allowed/project");
    fs::write(area.join("lock"), b"test").unwrap();
    let mut held = 0;
    let result = transfer(
        &ws,
        "sub/HEAD.lock",
        &area,
        "lock",
        Move::Install(&mut || {
            held += 1;
            fs::rename(project.join("sub"), project.join("moved")).unwrap();
            fs::create_dir(project.join("sub")).unwrap();
            fs::write(project.join("sub/HEAD.lock"), b"external").unwrap();
        }),
    );
    assert!(result.is_err());
    assert_eq!(held, 1);
    assert_eq!(
        fs::read(project.join("sub/HEAD.lock")).unwrap(),
        b"external"
    );
    assert_eq!(fs::read(project.join("moved/HEAD.lock")).unwrap(), b"test");
}
