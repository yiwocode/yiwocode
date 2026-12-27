//! A fixed SDK worker gets a read-only project and the required search binary.
//! The native session's settings, authentication and extensions stay outside.
use crate::{domain::native::safe_label, infrastructure::pi::live};
use serde::{Deserialize, Serialize};
use std::{env, io, os::unix::fs::PermissionsExt, path::PathBuf, process::Command};

#[derive(Deserialize, Serialize)]
#[serde(tag = "tool", rename_all = "lowercase", deny_unknown_fields)]
pub(super) enum Search {
    Ls {
        path: String,
        limit: Option<u32>,
    },
    Find {
        path: String,
        pattern: String,
        limit: Option<u32>,
    },
    Grep {
        path: String,
        pattern: String,
        glob: Option<String>,
        #[serde(default, rename = "ignoreCase")]
        ignore_case: bool,
        #[serde(default)]
        literal: bool,
        #[serde(default)]
        context: u32,
        limit: Option<u32>,
    },
}

fn binary(name: &str) -> Option<PathBuf> {
    let path = env::var_os("PATH").unwrap_or_default();
    let dirs = std::iter::once(live::agent_dir()?.join("bin"))
        .chain(env::split_paths(&path).filter(|p| p.is_absolute()));
    dirs.map(|dir| dir.join(name)).find(|p| {
        p.metadata()
            .is_ok_and(|m| m.is_file() && m.permissions().mode() & 0o111 != 0)
    })
}

// Match the installer path selection in the SDK bridge. Only the path
// component is validated. Its spelling conveys no capability information.
fn release_dir(value: &str) -> Option<&str> {
    let component = value.trim_matches(|c: char| c.is_whitespace() || c == '\u{feff}');
    (!matches!(component, "" | "." | "..") && !component.contains(['/', '\\', ':', '\0']))
        .then_some(component)
}

fn modules() -> Option<PathBuf> {
    let install = live::agent_dir()?.join("install");
    let value = std::fs::read_to_string(install.join("current-version")).ok()?;
    let dir = install
        .join("releases")
        .join(release_dir(&value)?)
        .join("node_modules");
    dir.is_dir().then_some(dir)
}

pub(super) fn available() -> Vec<&'static str> {
    if super::node().is_none() || modules().is_none() {
        return vec![];
    }
    let mut names = vec!["ls"];
    if binary("fd").or_else(|| binary("fdfind")).is_some() {
        names.push("find");
    }
    if binary("rg").is_some() {
        names.push("grep");
    }
    names
}

impl Search {
    pub(super) fn preview(&self) -> Option<(&'static str, String)> {
        let valid = |s: &str| !s.is_empty() && s.len() <= 512 && safe_label(s);
        let (path, limit) = match self {
            Self::Ls { path, limit } => (path, limit),
            Self::Find {
                path,
                pattern,
                limit,
            } if valid(pattern) => (path, limit),
            Self::Grep {
                path,
                pattern,
                glob,
                context,
                limit,
                ..
            } if valid(pattern) && glob.as_deref().is_none_or(valid) && *context <= 20 => {
                (path, limit)
            }
            _ => return None,
        };
        if !valid(path)
            || path.starts_with('~')
            || path != "."
                && path
                    .split('/')
                    .any(|p| matches!(p, "" | "." | ".." | ".git") || p.trim() != p)
            || limit.is_some_and(|n| !(1..=1000).contains(&n))
        {
            return None;
        }
        let mut args = serde_json::to_value(self).ok()?;
        args.as_object_mut()?.retain(|_, v| !v.is_null());
        Some((
            "Search",
            format!("Search the workspace (read-only)\n{args}"),
        ))
    }

    pub(super) fn configure(&self, cmd: &mut Command) -> io::Result<Vec<u8>> {
        let missing = io::ErrorKind::NotFound;
        cmd.env("PI_CODING_AGENT_DIR", "/opt")
            .env("PI_OFFLINE", "1")
            .arg("--ro-bind")
            .arg(super::node().ok_or(missing)?)
            .arg("/opt/node")
            .arg("--ro-bind")
            .arg(modules().ok_or(missing)?)
            .arg("/opt/node_modules");
        match self {
            Self::Find { .. } => {
                cmd.arg("--ro-bind")
                    .arg(binary("fd").or_else(|| binary("fdfind")).ok_or(missing)?)
                    .arg("/opt/bin/fd");
            }
            Self::Grep { .. } => {
                cmd.arg("--ro-bind")
                    .arg(binary("rg").ok_or(missing)?)
                    .arg("/opt/bin/rg");
            }
            Self::Ls { .. } => {}
        }
        cmd.args([
            "--",
            "/usr/bin/python3",
            "-I",
            "-B",
            "-c",
            include_str!("run.py"),
            include_str!("search.mjs"),
        ]);
        Ok(serde_json::to_vec(self)?)
    }
}

#[test]
fn installer_selects_one_directory_without_release_comparisons() {
    for name in ["0.1", "next", "custom build", "99.1-beta"] {
        assert_eq!(release_dir(&format!(" {name}\n")), Some(name));
    }
    for invalid in [
        "",
        " ",
        ".",
        "..",
        "../elsewhere",
        "x\\dir",
        "X:dir",
        "x\0name",
    ] {
        assert!(release_dir(invalid).is_none());
    }
}
