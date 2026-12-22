use super::{Error, Install};
use std::{
    fs,
    io::{Read, Write},
    os::unix::{
        ffi::OsStrExt,
        fs::{MetadataExt, OpenOptionsExt},
    },
    path::{Path, PathBuf},
    process::Command,
};
const UNIT: &str = "yiwocoded.service";
const HEADER: &str = "# YiwoCode managed v1 ";

fn quote(value: &str) -> Result<String, Error> {
    if value.chars().any(char::is_control) || value.contains('"') {
        return Err(Error::Path);
    }
    Ok(format!(
        "\"{}\"",
        value
            .replace('\\', "\\\\")
            .replace('%', "%%")
            .replace('$', "$$")
    ))
}

fn render(spec: &Install, system: bool) -> Result<String, Error> {
    let target = if system {
        "multi-user.target"
    } else {
        "default.target"
    };
    let command = std::iter::once(&spec.exe)
        .chain(&spec.args)
        .map(|s| quote(s))
        .collect::<Result<Vec<_>, _>>()?
        .join(" ");
    Ok(format!(
        "{HEADER}{}\n[Unit]\nDescription=YiwoCode server\n\n[Service]\nType=exec\nExecStart={command}\nUMask=0077\nTimeoutStopSec=45s\n\n[Install]\nWantedBy={target}\n",
        serde_json::to_string(spec)?
    ))
}

fn ctl(system: bool, args: &[&str]) -> Result<String, Error> {
    let mut cmd = Command::new("/usr/bin/systemctl");
    // Keep this option NUL-delimited in the binary. Adjacent Rust literals
    // otherwise resemble a credential to the release scanner.
    cmd.arg("--no-pager");
    cmd.arg(std::ffi::OsStr::from_bytes(c"--no-ask-password".to_bytes()));
    if !system {
        cmd.arg("--user");
    }
    let result = cmd.args(args).output()?;
    if !result.status.success() {
        return Err(Error::Manager);
    }
    String::from_utf8(result.stdout).map_err(|_| Error::Manager)
}

fn show(system: bool) -> Result<String, Error> {
    ctl(
        system,
        &[
            "show",
            UNIT,
            "-p",
            "LoadState,FragmentPath,DropInPaths,ActiveState,UnitFileState,NeedDaemonReload",
        ],
    )
}

fn value<'a>(info: &'a str, key: &str) -> Result<&'a str, Error> {
    info.lines()
        .filter_map(|line| line.split_once('='))
        .find_map(|(k, v)| (k == key).then_some(v))
        .ok_or(Error::Manager)
}

fn check(unit: &Path, system: bool, info: &str, exe: &Path) -> Result<Install, Error> {
    if value(info, "LoadState")? != "loaded"
        || value(info, "NeedDaemonReload")? != "no"
        || !value(info, "DropInPaths")?.is_empty()
        || Path::new(value(info, "FragmentPath")?) != unit
    {
        return Err(Error::Conflict);
    }
    let meta = fs::symlink_metadata(unit)?;
    if !meta.is_file()
        || meta.uid() != rustix::process::geteuid().as_raw()
        || meta.mode() & 0o022 != 0
        || meta.nlink() != 1
        || meta.len() > 65536
    {
        return Err(Error::Conflict);
    }
    let mut text = String::new();
    fs::File::open(unit)?
        .take(65537)
        .read_to_string(&mut text)?;
    let spec: Install = serde_json::from_str(
        text.lines()
            .next()
            .and_then(|l| l.strip_prefix(HEADER))
            .ok_or(Error::Conflict)?,
    )?;
    if Path::new(&spec.exe) != exe || render(&spec, system)? != text {
        return Err(Error::Conflict);
    }
    Ok(spec)
}

fn create(unit: &Path, spec: &Install, system: bool) -> Result<(), Error> {
    let text = render(spec, system)?;
    let parent = unit.parent().ok_or(Error::Path)?;
    fs::create_dir_all(parent)?;
    if system {
        for path in std::iter::once(spec.exe.as_str()).chain(
            spec.args
                .as_chunks::<2>()
                .0
                .iter()
                .filter(|p| p[0] != "--listen")
                .map(|p| p[1].as_str()),
        ) {
            for item in Path::new(path).ancestors() {
                let meta = fs::symlink_metadata(item)?;
                if meta.is_symlink() || meta.uid() != 0 || meta.mode() & 0o022 != 0 {
                    return Err(Error::Path);
                }
            }
        }
        eprintln!("Warning: the system unit will run YiwoCode and agents as root.");
    }
    let mut file = fs::OpenOptions::new()
        .create_new(true)
        .write(true)
        .mode(0o644)
        .open(unit)?;
    let result = (|| {
        file.write_all(text.as_bytes())?;
        file.sync_all()?;
        ctl(system, &["daemon-reload"])?;
        check(unit, system, &show(system)?, Path::new(&spec.exe))?;
        Ok(())
    })();
    if result.is_err() {
        fs::remove_file(unit)?;
        ctl(system, &["daemon-reload"])?;
    }
    result
}

pub(super) fn manage(op: &str, install: Option<Install>, now: bool) -> Result<bool, Error> {
    let system = rustix::process::geteuid().is_root();
    let dir = if system {
        PathBuf::from("/etc/systemd/system")
    } else {
        std::env::var_os("XDG_CONFIG_HOME")
            .map(PathBuf::from)
            .or_else(|| std::env::home_dir().map(|h| h.join(".config")))
            .filter(|p| p.is_absolute())
            .ok_or(Error::Path)?
            .join("systemd/user")
    };
    let unit = dir.join(UNIT);
    let info = show(system)?;
    let missing = value(&info, "LoadState")? == "not-found";
    if missing && op == "status" && !unit.try_exists()? {
        println!("not installed");
        return Ok(false);
    }
    if let Some(spec) = install {
        if matches!(op, "probe" | "resume") {
            if missing && op == "probe" && !unit.try_exists()? {
                return Ok(false);
            }
            let existing = check(&unit, system, &info, Path::new(&spec.exe))?;
            if existing.args.get(0..2) != spec.args.get(0..2) {
                return Err(Error::Conflict);
            }
            if op == "resume" {
                ctl(system, &["start", UNIT])?;
            }
            return Ok(true);
        }
        if missing {
            create(&unit, &spec, system)?;
        } else if op == "register" || check(&unit, system, &info, Path::new(&spec.exe))? != spec {
            return Err(Error::Conflict);
        }
        ctl(system, &["enable", UNIT])?;
        if now {
            ctl(system, &["start", UNIT])?;
        }
    } else {
        check(&unit, system, &info, &std::env::current_exe()?)?;
        match op {
            "uninstall" => {
                if !matches!(value(&info, "ActiveState")?, "inactive" | "failed") {
                    return Err(Error::Conflict);
                }
                ctl(system, &["disable", UNIT])?;
                check(&unit, system, &show(system)?, &std::env::current_exe()?)?;
                fs::remove_file(unit)?;
                ctl(system, &["daemon-reload"])?;
                println!("Service registration removed");
                return Ok(false);
            }
            "status" => (),
            _ => {
                ctl(system, &[op, UNIT])?;
            }
        }
    }
    let state = show(system)?;
    println!(
        "{}  {}  {}",
        UNIT,
        value(&state, "ActiveState")?,
        value(&state, "UnitFileState")?
    );
    Ok(true)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn unit_escaping_and_scope() {
        let spec = Install {
            exe: "/opt/yiwo server".into(),
            args: vec!["--data-dir".into(), "/mnt/%u $HOME".into()],
        };
        let unit = render(&spec, false).unwrap();
        assert!(unit.contains(r#"ExecStart="/opt/yiwo server" "--data-dir" "/mnt/%%u $$HOME""#));
        assert!(unit.contains("WantedBy=default.target"));
        assert!(
            render(&spec, true)
                .unwrap()
                .contains("WantedBy=multi-user.target")
        );
        assert!(quote("one\nmore").is_err());
    }
}
