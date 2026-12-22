//! Single-pass owner setup. Persist public launch settings separately from private keys.
use super::{Command, StartupError, StartupResult, ask, config, control, material, tr};
use crate::{
    application::{self, AdminError, AdminResult},
    infrastructure::{admin, data, roots},
    interfaces,
};
use std::{
    fs,
    io::{self, IsTerminal, Read},
    net::{IpAddr, Ipv4Addr, SocketAddr, TcpListener},
    path::{Path, PathBuf},
    process::{ExitCode, Stdio},
    time::Duration,
};
use zeroize::Zeroizing;

#[derive(Default)]
pub(in crate::bootstrap) struct Login {
    pub(in crate::bootstrap) server: String,
    password: Option<Zeroizing<String>>,
}

pub(in crate::bootstrap) async fn initialize(
    db: &mut sqlx::SqliteConnection,
    root: &Path,
    login: &mut Login,
) -> AdminResult<()> {
    if !login.server.is_empty() {
        return if admin::initialized_id(db).await?.as_deref() == Some(&login.server) {
            Ok(())
        } else {
            Err(AdminError::InvalidState)
        };
    }
    let mut store = admin::LocalStore { db, root };
    application::initialize(
        &mut store,
        || async {
            println!(
                "{}",
                tr(
                    "Use 15–128 characters. Paste is supported. Input is hidden.",
                    "请输入 15 至 128 个字符，支持粘贴，输入不回显。"
                )
            );
            let value = interfaces::local::read_guided().await?;
            let text = std::str::from_utf8(value.bytes()).map_err(|_| AdminError::InvalidState)?;
            login.password = Some(Zeroizing::new(text.to_owned()));
            Ok(value)
        },
        admin::hash,
    )
    .await?;
    login.server = admin::initialized_id(store.db)
        .await?
        .ok_or(AdminError::InvalidState)?;
    Ok(())
}

#[derive(serde::Serialize, serde::Deserialize)]
#[serde(deny_unknown_fields)]
struct Plan {
    server: String,
    address: SocketAddr,
    secure: bool,
    projects: PathBuf,
}

fn sibling(root: &Path, suffix: &str) -> StartupResult<PathBuf> {
    let mut name = root
        .file_name()
        .ok_or(StartupError::ServiceUsage)?
        .to_owned();
    name.push(suffix);
    Ok(root.with_file_name(name))
}

fn allowed(ip: IpAddr) -> bool {
    ip.is_loopback() || matches!(ip,IpAddr::V4(v) if v.is_private())
}

fn plan(cfg: &config::Config, keys: &Path) -> StartupResult<Plan> {
    let default = match &cfg.project_root {
        Some(path) => path.clone(),
        None => sibling(&cfg.data_dir, "-projects")?,
    };
    if default.to_string_lossy().chars().any(char::is_control) {
        return Err(StartupError::ServiceUsage);
    }
    let projects = loop {
        let question = tr("Project directory", "项目目录");
        let input = ask(&format!("{question} [{}]: ", default.display()))?;
        let path = if input.is_empty() {
            default.clone()
        } else {
            PathBuf::from(input)
        };
        let valid = path.is_absolute() && (path.is_dir() || (path == default && !path.exists()));
        if valid
            && !path.to_string_lossy().chars().any(char::is_control)
            && (!path.exists()
                || yiwocode_client::separate_projects(&path)
                    .map_err(|e| StartupError::SetupClient(Box::new(e)))?)
            && !path.starts_with(keys)
            && !keys.starts_with(&path)
            && !path.starts_with(&cfg.data_dir)
            && !cfg.data_dir.starts_with(&path)
        {
            break path;
        }
        println!(
            "{}",
            tr(
                "Choose an existing absolute directory separate from data and keys, or press Enter to use the default.",
                "请选择与数据、密钥分开的现有绝对目录，或按回车使用默认目录。"
            )
        );
    };
    let secure = loop {
        match ask(tr(
            "Access  [1] Local only   2 LAN HTTPS: ",
            "访问范围  [1] 仅本机   2 内网 HTTPS：",
        ))?
        .as_str()
        {
            "" | "1" => break false,
            "2" => break true,
            _ => continue,
        }
    };
    let address = if secure {
        loop {
            let raw = ask(tr("Private IPv4 of this host: ", "本机内网 IPv4 地址："))?;
            if let Ok(ip) = raw.parse::<Ipv4Addr>()
                && allowed(ip.into())
                && TcpListener::bind((ip, 0)).is_ok()
            {
                break SocketAddr::new(ip.into(), 8443);
            }
            println!(
                "{}",
                tr(
                    "Use an assigned private address, e.g. 192.168.1.23.",
                    "请输入本机已有的内网地址，例如 192.168.1.23。"
                )
            );
        }
    } else if std::env::var_os("YIWO_LISTEN").is_some() || std::env::var_os("YIWO_CONFIG").is_some()
    {
        cfg.listen
    } else {
        SocketAddr::from((Ipv4Addr::LOCALHOST, 8000))
    };
    let address = match TcpListener::bind(address) {
        Ok(socket) => socket.local_addr().map_err(StartupError::Wizard)?,
        Err(_) => {
            println!(
                "{}",
                tr(
                    "Port unavailable. Selecting a free port.",
                    "端口不可用，自动选择空闲端口。"
                )
            );
            TcpListener::bind((address.ip(), 0))
                .and_then(|s| s.local_addr())
                .map_err(StartupError::Wizard)?
        }
    };
    Ok(Plan {
        server: String::new(),
        address,
        secure,
        projects,
    })
}

fn read(path: &Path) -> StartupResult<Option<Plan>> {
    let meta = match fs::symlink_metadata(path) {
        Ok(m) => m,
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(None),
        Err(e) => return Err(StartupError::Wizard(e)),
    };
    if !meta.is_file() || data::redirected(&meta) || meta.len() > 16384 {
        return Err(StartupError::SetupState);
    }
    let value: Plan = serde_json::from_reader(
        fs::File::open(path)
            .map_err(StartupError::Wizard)?
            .take(16385),
    )
    .map_err(|e| StartupError::Wizard(e.into()))?;
    if value.server.len() != 32
        || !value
            .server
            .bytes()
            .all(|b| b.is_ascii_hexdigit() && !b.is_ascii_uppercase())
        || value
            .projects
            .to_string_lossy()
            .chars()
            .any(char::is_control)
        || !value.projects.is_absolute()
        || !allowed(value.address.ip())
        || (!value.secure && !value.address.ip().is_loopback())
        || value.address.port() == 0
    {
        return Err(StartupError::SetupState);
    }
    Ok(Some(value))
}

// Stop only this invocation's unverified child. Never stop a pre-existing listener.
#[derive(Default)]
struct Launch(Option<std::process::Child>);

impl Launch {
    fn handoff(&mut self) {
        if let Some(mut child) = self.0.take() {
            // Reap a background child that exits while the TUI remains open.
            let _ = std::thread::Builder::new().spawn(move || {
                let _ = child.wait();
            });
        }
    }

    fn stop(&mut self) -> io::Result<()> {
        if let Some(child) = &mut self.0
            && child.try_wait()?.is_none()
        {
            #[cfg(unix)]
            if rustix::process::kill_process(
                rustix::process::Pid::from_child(child),
                rustix::process::Signal::TERM,
            )
            .is_ok()
            {
                for _ in 0..100 {
                    if child.try_wait()?.is_some() {
                        return Ok(());
                    }
                    std::thread::sleep(Duration::from_millis(20));
                }
            }
            child.kill()?;
            for _ in 0..100 {
                if child.try_wait()?.is_some() {
                    return Ok(());
                }
                std::thread::sleep(Duration::from_millis(20));
            }
            return Err(io::ErrorKind::TimedOut.into());
        }
        Ok(())
    }
}

impl Drop for Launch {
    fn drop(&mut self) {
        if self.stop().is_err() {
            eprintln!(
                "{}",
                tr(
                    "Could not confirm shutdown. Check yiwo server status.",
                    "未能确认后台服务已停止，请检查 yiwo server status。"
                )
            );
        }
    }
}

impl Plan {
    fn url(&self) -> String {
        format!(
            "{}://{}/",
            if self.secure { "https" } else { "http" },
            self.address
        )
    }

    fn start(&self, root: &Path, keys: &Path, launch: &mut Launch) -> StartupResult<()> {
        let exe = std::env::current_exe()
            .map_err(StartupError::Wizard)?
            .with_file_name(format!("yiwocoded{}", std::env::consts::EXE_SUFFIX));
        let meta = exe.symlink_metadata().map_err(StartupError::Wizard)?;
        if !meta.is_file() || data::redirected(&meta) {
            return Err(StartupError::ServiceUsage);
        }
        let mut command = std::process::Command::new(exe);
        command
            .arg("--data-dir")
            .arg(root)
            .arg("--project-root")
            .arg(&self.projects)
            .arg("--listen")
            .arg(self.address.to_string())
            .arg("--mfa-key-file")
            .arg(keys.join("factor.key"));
        if self.secure {
            command
                .arg("--allow-non-loopback")
                .arg("--tls-host")
                .arg(self.address.ip().to_string())
                .arg("--tls-ca-file")
                .arg(keys.join("ca.pem"))
                .arg("--tls-key-file")
                .arg(keys.join("server.key"))
                .arg("--tls-cert-file")
                .arg(keys.join("server.pem"));
        }
        #[cfg(unix)]
        {
            use std::os::unix::process::CommandExt;
            command.process_group(0);
        }
        #[cfg(windows)]
        {
            use std::os::windows::process::CommandExt;
            // DETACHED_PROCESS and CREATE_NEW_PROCESS_GROUP.
            command.creation_flags(0x208);
        }
        let child = command
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .map_err(StartupError::Wizard)?;
        let child = launch.0.insert(child);
        for _ in 0..100 {
            if child.try_wait().map_err(StartupError::Wizard)?.is_some() {
                return Err(StartupError::Wizard(io::Error::other("startup failed")));
            }
            if self.check(root).is_ok() {
                return Ok(());
            }
            std::thread::sleep(Duration::from_millis(100));
        }
        Err(StartupError::Wizard(io::ErrorKind::TimedOut.into()))
    }

    fn check(&self, root: &Path) -> StartupResult<()> {
        let (address, server, _) = control::endpoint(root, self.secure)?;
        if address != self.address || server != self.server {
            return Err(StartupError::SetupState);
        }
        Ok(())
    }
}

fn run() -> StartupResult<ExitCode> {
    let cfg = config::load(std::iter::empty())?;
    let root = cfg.data_dir.clone();
    if !root.is_absolute() || root.to_string_lossy().chars().any(char::is_control) {
        return Err(StartupError::ServiceUsage);
    }
    let keys = sibling(&root, "-keys")?;
    let profile = root.join("wizard.json");
    let state = if root.exists() {
        control::inspect(&root, false)?
    } else {
        control::State::Stopped
    };
    let saved = read(&profile)?;
    let mut login = Login::default();
    let mut launch = Launch::default();
    let plan = match state {
        control::State::Ready {
            initialized: true,
            tls,
        } => {
            if let Some(plan) = saved {
                plan
            } else if !tls {
                return Ok(super::run());
            } else {
                return Err(StartupError::SetupState);
            }
        }
        control::State::Stopped => {
            let fresh = saved.is_none();
            if crate::infrastructure::database::present(&root)? == fresh {
                return Err(StartupError::SetupExisting);
            }
            let mut plan = if let Some(saved) = saved {
                saved
            } else {
                if yiwocode_client::first_use() {
                    match ask(tr(
                        "[1] Create locally   2 Connect to a service: ",
                        "[1] 本机新建   2 连接已有服务：",
                    ))?
                    .as_str()
                    {
                        "" | "1" => (),
                        "2" => {
                            return Ok(yiwocode_client::guided_connection(crate::local_instance));
                        }
                        _ => return Ok(ExitCode::SUCCESS),
                    }
                }
                if keys.try_exists().map_err(StartupError::Wizard)? {
                    eprintln!(
                        "{}",
                        tr(
                            "Existing keys found. Check the original configuration before starting.",
                            "发现原有密钥，请核对原配置后启动。"
                        )
                    );
                    return Err(StartupError::SetupState);
                }
                plan(&cfg, &keys)?
            };
            println!(
                "{}  {}\n{}  {}\n{}",
                tr("Projects", "项目目录"),
                plan.projects.display(),
                tr("Web", "网页"),
                plan.url(),
                tr(
                    "Background process, no system registration. Save the local admin connection. To stop:",
                    "后台运行，不注册系统服务。保存本机管理员连接。停止命令："
                )
            );
            println!("yiwo server stop --data-dir {:?}", root);
            if !matches!(
                ask(tr("Start and open? [y/N] ", "确认启动并进入工作台？[y/N] "))?
                    .to_ascii_lowercase()
                    .as_str(),
                "y" | "yes"
            ) {
                return Ok(ExitCode::SUCCESS);
            }
            if fresh && !plan.projects.exists() {
                fs::create_dir(&plan.projects).map_err(StartupError::ProjectRoot)?;
            }
            drop(data::lock(&root)?);
            roots::Parent::open(&plan.projects, &root).map_err(StartupError::ProjectRoot)?;
            let projects = plan
                .projects
                .canonicalize()
                .map_err(StartupError::ProjectRoot)?;
            let parent = root
                .parent()
                .ok_or(StartupError::ServiceUsage)?
                .canonicalize()
                .map_err(StartupError::Wizard)?;
            if parent.starts_with(&projects)
                || !yiwocode_client::separate_projects(&projects)
                    .map_err(|e| StartupError::SetupClient(Box::new(e)))?
            {
                return Err(StartupError::ProjectRoot(
                    io::ErrorKind::PermissionDenied.into(),
                ));
            }
            login.server.clone_from(&plan.server);
            crate::bootstrap::run(cfg, Command::Wizard(&mut login))?;
            if fresh {
                plan.server = login.server;
                let _guard = data::lock(&root)?;
                material::create(&keys, plan.address, &plan.server, plan.secure)?;
                material::write(
                    &profile,
                    &serde_json::to_vec(&plan).map_err(|e| StartupError::Wizard(e.into()))?,
                )
                .map_err(StartupError::Wizard)?;
            } else if login.server != plan.server {
                return Err(StartupError::SetupState);
            }
            plan.start(&root, &keys, &mut launch)?;
            plan
        }
        _ => return Err(StartupError::SetupState),
    };
    plan.check(&root)?;
    println!("Web  {}", plan.url());
    if plan.secure {
        println!(
            "{} {}\n{} {}",
            tr(
                "Verify and trust only this public CA in the browser:",
                "请核对并在浏览器中信任此公用 CA 证书："
            ),
            keys.join("ca.pem").display(),
            tr(
                "Share only this connection file over a trusted channel:",
                "仅通过可信渠道分享此连接文件："
            ),
            keys.join("connect.json").display()
        );
    }
    Ok(yiwocode_client::open_owner(
        plan.address,
        &plan.server,
        plan.secure.then(|| keys.join("ca.pem")).as_deref(),
        login.password,
        launch.0.is_some(),
        || launch.handoff(),
    ))
}

pub(crate) fn guided() -> ExitCode {
    if !io::stdin().is_terminal() || !io::stdout().is_terminal() {
        eprintln!(
            "{}",
            tr(
                "Run yiwo setup in an interactive terminal.",
                "请在交互终端中运行 yiwo setup。"
            )
        );
        return ExitCode::from(2);
    }
    match run() {
        Ok(status) => status,
        Err(e) => {
            eprintln!("{e}");
            ExitCode::FAILURE
        }
    }
}
