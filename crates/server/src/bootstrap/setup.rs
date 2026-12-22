//! Interactive owner setup. Recheck the running instance before saving anything.
mod material;
mod wizard;
use super::{Command, StartupError, StartupResult, config, control};
use std::io::{self, BufRead, IsTerminal, Read, Write};
use std::net::{SocketAddr, TcpListener};
use std::path::Path;
use std::process::ExitCode;
pub(crate) use wizard::guided;
pub(super) use wizard::{Login, initialize};

type Instance = (SocketAddr, String, String);

fn tr(en: &'static str, zh: &'static str) -> &'static str {
    if yiwocode_client::chinese() { zh } else { en }
}

fn ask(prompt: &str) -> StartupResult<String> {
    print!("{prompt}");
    io::stdout().flush().map_err(StartupError::Output)?;
    let mut answer = String::new();
    io::stdin()
        .lock()
        .take(4097)
        .read_line(&mut answer)
        .map_err(StartupError::SetupInput)?;
    if !answer.ends_with('\n') || answer.trim().chars().any(char::is_control) {
        return Err(StartupError::SetupInput(
            io::ErrorKind::UnexpectedEof.into(),
        ));
    }
    Ok(answer.trim().into())
}

fn address(mut default: SocketAddr) -> StartupResult<SocketAddr> {
    if default.port() == 0
        || (std::env::var_os("YIWO_CONFIG").is_none() && std::env::var_os("YIWO_LISTEN").is_none())
    {
        default.set_port(8000);
    }
    loop {
        let label = tr("Listen address", "监听地址");
        let answer = ask(&format!("{label} [{default}]: "))?;
        let parsed = if answer.is_empty() {
            Ok(default)
        } else {
            answer.parse::<SocketAddr>()
        };
        if let Ok(addr) = parsed
            && addr.ip().is_loopback()
            && addr.port() != 0
        {
            if TcpListener::bind(addr).is_ok() {
                return Ok(addr);
            }
            println!(
                "{}",
                tr(
                    "Port unavailable. Choose another port.",
                    "端口不可用，请选择其他端口。"
                )
            );
        } else {
            println!(
                "{}",
                tr(
                    "Enter a loopback address and port, e.g. 127.0.0.1:8000.",
                    "请输入回环地址和端口，例如 127.0.0.1:8000。"
                )
            );
        }
    }
}

fn foreground(addr: SocketAddr) {
    println!(
        "{}\n  yiwocoded --listen {addr}\n{}\n  yiwo setup",
        tr("Start in a terminal:", "在终端启动："),
        tr("Then in a second terminal:", "然后在另一个终端运行：")
    );
}

#[cfg(any(target_os = "linux", windows))]
fn start(default: SocketAddr, root: &Path) -> StartupResult<bool> {
    use super::service;
    let exists = match service::wizard("probe", default, root) {
        Ok(found) => found,
        Err(err) => {
            eprintln!(
                "{}",
                tr(
                    "Cannot verify the service manager. Registration unchanged.",
                    "无法核实系统服务状态，未更改注册。"
                )
            );
            eprintln!("{err}");
            println!(
                "{}",
                tr(
                    "Only proceed if no service is installed, running or starting.",
                    "请先确认未注册、未运行且未启动服务。"
                )
            );
            foreground(address(default)?);
            return Ok(false);
        }
    };
    let (op, addr, prompt) = if exists {
        (
            "resume",
            default,
            tr(
                "Start the existing service without changing its settings? [y/N] ",
                "使用原配置启动现有服务？[y/N] ",
            ),
        )
    } else {
        (
            "register",
            address(default)?,
            tr(
                "Install, enable and start the system service? [y/N] ",
                "注册、启用并启动系统服务？[y/N] ",
            ),
        )
    };
    #[cfg(target_os = "linux")]
    if rustix::process::geteuid().is_root() {
        println!(
            "{}",
            tr(
                "Warning: the service and agents will run as root.",
                "警告：服务和 Agent 将以 root 权限运行。"
            )
        );
    }
    #[cfg(windows)]
    println!(
        "{}",
        tr(
            "Windows requires elevation and a data owner with service logon rights.",
            "Windows 需要提升权限，并由具备服务登录权限的数据所有者运行。"
        )
    );
    if !matches!(ask(prompt)?.to_ascii_lowercase().as_str(), "y" | "yes") {
        if exists {
            println!("yiwocoded service start\nyiwo setup");
        } else {
            foreground(addr);
        }
        return Ok(false);
    }
    service::wizard(op, addr, root).inspect_err(|_| {
        if !exists {
            eprintln!("{}", tr("Registration may be partial. Only if no service is installed, running or starting, use foreground mode:", "注册可能只完成了一部分。仅在确认未注册、未运行且未启动服务时，才可使用前台模式："));
            eprintln!("  yiwocoded --listen {addr}");
        }
        eprintln!(
            "{}",
            tr(
                "Service startup failed. Check yiwocoded service status before retrying.",
                "启动服务失败。请先用 yiwocoded service status 检查。"
            )
        );
    })
}

#[cfg(not(any(target_os = "linux", windows)))]
fn start(default: SocketAddr, _root: &Path) -> StartupResult<bool> {
    foreground(address(default)?);
    Ok(false)
}

fn prepare() -> StartupResult<Option<Instance>> {
    let cfg = config::load(std::iter::empty())?;
    let root = cfg.data_dir.clone();
    if !root.is_absolute() {
        return Err(StartupError::ServiceUsage);
    }
    if root
        .join("wizard.json")
        .try_exists()
        .map_err(StartupError::Wizard)?
    {
        eprintln!(
            "{}",
            tr(
                "Existing background setup. Use yiwo setup to preserve its project and key settings.",
                "检测到后台配置，请用 yiwo setup 保留项目目录与密钥设置。"
            )
        );
        return Err(StartupError::SetupState);
    }
    if root.exists() {
        match control::inspect(&root, false)? {
            control::State::Ready {
                initialized: true,
                tls: false,
            } => return Ok(Some(control::discover(&root)?)),
            control::State::Stopped => (),
            _ => return Err(StartupError::SetupState),
        }
    }
    let default = cfg.listen;
    println!(
        "{}",
        tr(
            "Checking administrator. New passwords require 15–128 characters.",
            "检查管理员。新密码需要 15 至 128 个字符。"
        )
    );
    super::run(cfg, Command::Setup)?;
    println!("{}", tr("Administrator ready.", "管理员已就绪。"));
    if !start(default, &root)? {
        return Ok(None);
    }
    for _ in 0..100 {
        match control::discover(&root) {
            Ok(instance) => return Ok(Some(instance)),
            Err(control::Error::NotReady) => {
                std::thread::sleep(std::time::Duration::from_millis(100))
            }
            Err(e) => return Err(e.into()),
        }
    }
    Err(StartupError::SetupState)
}

pub(super) fn show_health(root: &Path, state: &control::State) {
    if !matches!(
        state,
        control::State::Ready {
            initialized: true,
            tls: false
        }
    ) {
        eprintln!(
            "{}",
            tr(
                "HTTP not checked (requires an initialized local HTTP service).",
                "未检查 HTTP（需要已初始化的本机 HTTP 服务）。"
            )
        );
        return;
    }
    match control::discover(root) {
        Ok((addr, server, _)) => match yiwocode_client::local_health(addr, &server) {
            Ok(()) => eprintln!("HTTP {addr} OK"),
            Err(e) => eprintln!("HTTP {addr} {} {e}", tr("failed:", "失败：")),
        },
        Err(e) => eprintln!("HTTP: {e}"),
    }
}

pub(crate) fn run() -> ExitCode {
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
    let instance = match prepare() {
        Ok(Some(instance)) => instance,
        Ok(None) => return ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("{e}");
            return ExitCode::FAILURE;
        }
    };
    if let Err(e) = yiwocode_client::local_health(instance.0, &instance.1) {
        eprintln!(
            "HTTP {}: {e}. {}",
            instance.0,
            tr(
                "Health check failed. Connection not saved. Run yiwo server status.",
                "健康检查失败，未保存连接。请运行 yiwo server status。"
            )
        );
        return ExitCode::FAILURE;
    }
    println!("HTTP {} OK", instance.0);
    yiwocode_client::setup_connection(instance)
}
