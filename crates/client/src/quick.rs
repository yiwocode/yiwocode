//! Interactive shortcuts. Never hold the connection file lock across user input or I/O.
use crate::{
    Connections, Error, Target, directory::Directory, presentation::text as tr, tui, wire::Wire,
};
use std::{
    io::{self, BufRead, IsTerminal, Read, Write},
    net::SocketAddr,
    path::Path,
};

pub type Discover = fn(Option<&Path>) -> Option<(SocketAddr, String, String)>;

fn ask(prompt: &str, default: &str) -> Result<String, Error> {
    if !io::stdin().is_terminal() || !io::stdout().is_terminal() {
        return Err(Error::TerminalUsage);
    }
    print!("{prompt}");
    io::stdout().flush()?;
    let mut value = String::new();
    io::stdin().lock().take(4097).read_line(&mut value)?;
    if !value.ends_with('\n') || value.len() > 4096 {
        return Err(Error::Cancelled);
    }
    let value = value.trim();
    if value.chars().any(char::is_control) {
        return Err(Error::QuickUsage);
    }
    Ok(if value.is_empty() { default } else { value }.into())
}

fn confirm(prompt: &str, default: bool) -> Result<(), Error> {
    let response = ask(prompt, if default { "y" } else { "n" })?;
    if !matches!(response.to_ascii_lowercase().as_str(), "y" | "yes") {
        return Err(Error::Cancelled);
    }
    Ok(())
}

#[derive(Default)]
struct Options<'a> {
    endpoint: Option<&'a str>,
    name: Option<&'a str>,
    user: Option<&'a str>,
    server: Option<&'a str>,
    ca: Option<&'a str>,
    data: Option<&'a str>,
    no_default: bool,
    preserve_default: bool,
}

impl<'a> Options<'a> {
    fn parse(words: &[&'a str]) -> Result<Self, Error> {
        let mut options = Self::default();
        let mut iter = words.iter().copied();
        while let Some(word) = iter.next() {
            let slot = match word {
                "--name" | "-n" => &mut options.name,
                "--user" | "-u" => &mut options.user,
                "--server-id" => &mut options.server,
                "--ca-file" => &mut options.ca,
                "--data-dir" => &mut options.data,
                "--no-default" if !options.no_default => {
                    options.no_default = true;
                    continue;
                }
                value if !value.starts_with('-') && options.endpoint.is_none() => {
                    options.endpoint = Some(value);
                    continue;
                }
                _ => return Err(Error::QuickUsage),
            };
            if slot.is_some() {
                return Err(Error::QuickUsage);
            }
            *slot = Some(
                iter.next()
                    .filter(|v| !v.is_empty() && !v.starts_with('-'))
                    .ok_or(Error::QuickUsage)?,
            );
        }
        if options.data.is_some_and(|v| !Path::new(v).is_absolute()) {
            return Err(Error::QuickUsage);
        }
        Ok(options)
    }
}

fn endpoint(raw: &str) -> Result<(SocketAddr, bool), Error> {
    let raw = raw.strip_suffix('/').unwrap_or(raw);
    let (ip, secure) = if let Some(v) = raw.strip_prefix("https://") {
        (v, Some(true))
    } else if let Some(v) = raw.strip_prefix("http://") {
        (v, Some(false))
    } else {
        (raw, None)
    };
    let addr: SocketAddr = ip.parse().map_err(|_| Error::QuickUsage)?;
    let tls = secure.unwrap_or(!addr.ip().is_loopback());
    if addr.port() == 0 || (!tls && !addr.ip().is_loopback()) {
        return Err(Error::QuickUsage);
    }
    Ok((addr, tls))
}

fn describe(target: &Target) {
    println!(
        "{}  {}  {}",
        target.name(),
        if target.tls.is_some() {
            "HTTPS"
        } else {
            "HTTP"
        },
        target.identity()
    );
}

fn register(
    options: Options<'_>,
    discover: impl FnOnce(Option<&Path>) -> Option<(SocketAddr, String, String)>,
    first: bool,
) -> Result<(String, String), Error> {
    let local = discover(options.data.map(Path::new));
    let (addr, tls) = match options.endpoint {
        Some(raw) => endpoint(raw)?,
        None => match &local {
            Some((addr, ..)) => (*addr, false),
            None if first => endpoint(&ask(
                tr(
                    "No local service found. Server IP:PORT or URL: ",
                    "未发现本机服务。请输入地址或 URL：",
                ),
                "",
            )?)?,
            None => return Err(Error::NotRunning),
        },
    };
    let instance = local.filter(|(ip, ..)| *ip == addr && !tls);
    if options.data.is_some() && instance.is_none() {
        return Err(Error::NotRunning);
    }
    let scheme = if tls { "https" } else { "http" };
    let url = format!("{scheme}://{addr}");
    if !tls && options.ca.is_some() {
        return Err(Error::QuickUsage);
    }
    println!("YiwoCode  {url}");
    let server = match (instance, options.server) {
        (Some((_, id, version)), pin) => {
            if pin.is_some_and(|p| p != id) {
                return Err(Error::IdentityChanged);
            }
            println!("v{version}  ID {id}");
            id
        }
        (None, Some(pin)) => pin.into(),
        (None, None) => ask(tr("Trusted server ID: ", "可信服务 ID："), "")?,
    };
    let name = match options.name {
        Some(value) => value.to_owned(),
        None if addr.ip().is_loopback() => {
            ask(tr("Name [local]: ", "连接名称 [local]："), "local")?
        }
        None => ask(tr("Name [remote]: ", "连接名称 [remote]："), "remote")?,
    };
    let user = match options.user {
        Some(value) => value.to_owned(),
        None => ask(tr("Account [admin]: ", "登录账号 [admin]："), "admin")?,
    };
    let target = if tls {
        let ca = match options.ca {
            Some(path) => path.to_owned(),
            None => ask(tr("Trusted CA file: ", "可信 CA 文件："), "")?,
        };
        Target::https(&name, &url, &server, &user, Path::new(&ca))?
    } else {
        Target::new(&name, &url, &server, &user)?
    };
    let identity = target.identity();
    describe(&target);
    if options.no_default {
        confirm(tr("Save connection? [Y/n] ", "保存连接？[Y/n] "), true)?;
    } else {
        confirm(
            tr(
                "Save and select as default? [Y/n] ",
                "保存并设为默认连接？[Y/n] ",
            ),
            true,
        )?;
    }
    save(target, &options)?;
    println!("{}", tr("Connection saved", "连接已保存"));
    Ok((name, identity))
}

fn verify(target: &Target) -> Result<(), Error> {
    // This probe is credential-free and only checks the confirmed identity.
    let wire = Wire::new(target);
    tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()?
        .block_on(wire.verify_target())
}

fn save(target: Target, options: &Options<'_>) -> Result<(), Error> {
    verify(&target).inspect_err(|_| {
        eprintln!("{}", tr("Service verification failed. Connection not saved. For a local service run yiwo server status.", "服务核验失败，连接未保存。本机服务可运行 yiwo server status 检查。"));
    })?;
    let (directory, latest) = (|| {
        let directory = Directory::open()?;
        let mut latest = directory.read()?;
        let name = target.name().to_owned();
        let identity = target.identity();
        latest.add(target)?;
        if !options.no_default {
            if options.preserve_default && latest.selected().is_some() {
                return Err(Error::Conflict);
            }
            latest.select(&name, &identity)?;
        }
        Ok::<_, Error>((directory, latest))
    })()
    .inspect_err(|_| {
        eprintln!(
            "{}",
            tr(
                "Connection not saved. Check yiwo list for conflicts.",
                "连接未保存，请使用 yiwo list 检查冲突。"
            )
        );
    })?;
    directory.write(&latest).inspect_err(|_| {
        eprintln!(
            "{}",
            tr(
                "Save failed. Check yiwo list before retrying.",
                "写入失败，请先用 yiwo list 确认保存结果。"
            )
        );
    })
}

fn local_registration(
    book: &Connections,
    instance: (SocketAddr, String, String),
) -> Result<(String, String), Error> {
    if let Some(t) = book
        .targets()
        .iter()
        .find(|t| t.server_id() == instance.1 && t.account() == "admin")
    {
        if t.address() != instance.0 || t.tls.is_some() {
            return Err(Error::IdentityChanged);
        }
        verify(t)?;
        println!("{}", tr("Already saved.", "连接已保存。"));
        return Ok((t.name().into(), t.identity()));
    }
    if book.targets().iter().any(|t| t.name() == "local") {
        eprintln!(
            "{}",
            tr(
                "The name local is in use. Choose another with yiwo add -n NAME.",
                "local 名称已使用，请通过 yiwo add -n NAME 选择其他名称。"
            )
        );
        return Err(Error::Conflict);
    }
    register(
        Options {
            name: Some("local"),
            user: Some("admin"),
            no_default: book.selected().is_some(),
            preserve_default: true,
            ..Options::default()
        },
        |_| Some(instance),
        false,
    )
}

pub(super) fn setup(instance: (SocketAddr, String, String)) -> Result<(), Error> {
    let book = Directory::open()?.read()?;
    println!("Web  http://{}/", instance.0);
    let (name, identity) = local_registration(&book, instance)?;
    if !crate::vault::temporary() {
        return tui::launch(Some((&name, &identity)), true, None);
    }
    println!(
        "{} yiwo connect {name}",
        tr("Open with", "运行以下命令打开")
    );
    Ok(())
}

pub(super) fn open_owner(
    target: Target,
    password: Option<zeroize::Zeroizing<String>>,
    confirmed: bool,
    handoff: impl FnOnce(),
) -> Result<(), Error> {
    let book = Directory::open()?.read()?;
    let identity = target.identity();
    let name = if let Some(saved) = book
        .targets()
        .iter()
        .find(|t| t.server_id() == target.server_id() && t.account() == target.account())
    {
        if saved.identity() != identity {
            return Err(Error::IdentityChanged);
        }
        verify(saved)?;
        saved.name().to_owned()
    } else {
        if !confirmed {
            describe(&target);
            confirm(
                if book.selected().is_some() {
                    tr("Save connection? [Y/n] ", "保存连接？[Y/n] ")
                } else {
                    tr(
                        "Save and select as default? [Y/n] ",
                        "保存并设为默认连接？[Y/n] ",
                    )
                },
                true,
            )?;
        }
        let name = target.name().to_owned();
        save(
            target,
            &Options {
                preserve_default: true,
                no_default: book.selected().is_some(),
                ..Options::default()
            },
        )?;
        name
    };
    handoff();
    tui::launch(Some((&name, &identity)), true, password)
}

pub(super) fn trusted_record(path: &Path) -> Result<Target, Error> {
    let meta = path.symlink_metadata()?;
    if !meta.is_file() || meta.len() > 24576 {
        return Err(Error::Invalid);
    }
    Ok(serde_json::from_reader(
        std::fs::File::open(path)?.take(24577),
    )?)
}

fn import(path: &Path) -> Result<(), Error> {
    let target = trusted_record(path)?;
    let book = Directory::open()?.read()?;
    let alias = (1..=65)
        .map(|i| {
            if i == 1 {
                "remote".to_owned()
            } else {
                format!("remote-{i}")
            }
        })
        .find(|name| book.targets().iter().all(|t| t.name() != name))
        .ok_or(Error::Conflict)?;
    let target = target.imported(
        ask(tr("Account [admin]: ", "账号 [admin]："), "admin")?,
        alias,
    )?;
    open_owner(target, None, false, || {})
}

pub(super) fn guided(discover: Discover) -> Result<(), Error> {
    let raw = ask(
        tr(
            "URL or trusted connect.json path: ",
            "服务地址或可信的 connect.json 路径：",
        ),
        "",
    )?;
    if raw.ends_with(".json") {
        return import(Path::new(&raw));
    }
    let book = Directory::open()?.read()?;
    connect(&book, &raw, discover)
}

fn change(book: &Connections, name: &str, remove: bool) -> Result<(), Error> {
    let target = book
        .targets()
        .iter()
        .find(|t| t.name() == name)
        .ok_or(Error::Conflict)?;
    let id = target.identity();
    describe(target);
    let question = if remove {
        tr("Remove local record? [y/N] ", "删除本地连接记录？[y/N] ")
    } else {
        tr("Use as default? [y/N] ", "设为默认连接？[y/N] ")
    };
    confirm(question, false)?;
    let directory = Directory::open()?;
    let mut latest = directory.read()?;
    if remove {
        latest.remove(name, &id)?;
    } else {
        latest.select(name, &id)?;
    }
    directory.write(&latest)?;
    println!("{}", tr("Connections updated", "连接已更新"));
    Ok(())
}

fn connect(book: &Connections, raw: &str, discover: Discover) -> Result<(), Error> {
    if let Some(target) = book.targets().iter().find(|t| t.name() == raw) {
        return tui::run(Some((raw, &target.identity())));
    }
    if raw == "local" {
        let (name, id) = local_registration(book, discover(None).ok_or(Error::NotRunning)?)?;
        return tui::run(Some((&name, &id)));
    }
    if raw.ends_with(".json") {
        return import(Path::new(raw));
    }
    let (addr, tls) = endpoint(raw)?;
    let mut matches = book
        .targets()
        .iter()
        .filter(|t| t.address() == addr && t.tls.is_some() == tls);
    if let Some(t) = matches.next() {
        if matches.next().is_some() {
            return Err(Error::Conflict);
        }
        return tui::run(Some((t.name(), &t.identity())));
    }
    let (name, id) = register(
        Options {
            endpoint: Some(raw),
            preserve_default: true,
            no_default: book.selected().is_some(),
            ..Options::default()
        },
        discover,
        false,
    )?;
    tui::launch(Some((&name, &id)), true, None)
}

pub(super) fn run(args: &[&str], discover: Discover) -> Result<(), Error> {
    if args == ["list", "--json"] {
        return crate::run(["list".into(), "--json".into()].into_iter());
    }
    if args != ["list"] && (!io::stdin().is_terminal() || !io::stdout().is_terminal()) {
        return Err(Error::TerminalUsage);
    }
    let book = Directory::open()?.read()?;
    match args {
        [] if book.targets().is_empty() => {
            let (name, id) = register(Options::default(), discover, true)?;
            tui::launch(Some((&name, &id)), !crate::vault::temporary(), None)
        }
        [] | ["connect"] => tui::run(
            book.selected()
                .map(|t| (t.name(), t.identity()))
                .as_ref()
                .map(|(a, b)| (*a, b.as_str())),
        ),
        ["list"] => {
            println!("{}", tr("  NAME  ADDRESS  USER", "  名称  地址  账号"));
            for t in book.targets() {
                let marker = if book.selected().is_some_and(|s| s.name() == t.name()) {
                    "*"
                } else {
                    " "
                };
                let scheme = if t.tls.is_some() { "https" } else { "http" };
                println!(
                    "{marker} {}  {scheme}://{}  {}",
                    t.name(),
                    t.address(),
                    t.account()
                );
            }
            Ok(())
        }
        ["add", words @ ..] => register(Options::parse(words)?, discover, false).map(|_| ()),
        ["use" | "remove", name] => change(&book, name, args[0] == "remove"),
        ["connect", raw] => connect(&book, raw, discover),
        _ => Err(Error::QuickUsage),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn scheme_and_options() {
        assert!(matches!(endpoint("127.0.0.8:8000"), Ok((_, false))));
        assert!(matches!(endpoint("192.0.2.1:8000"), Ok((_, true))));
        assert!(endpoint("http://192.0.2.1:8000").is_err());
        assert!(endpoint("http://127.0.0.1:0").is_err());
        assert!(Options::parse(&["-n", "a", "--name", "b"]).is_err());
        assert!(Options::parse(&["--data-dir", "relative"]).is_err());
    }
}
