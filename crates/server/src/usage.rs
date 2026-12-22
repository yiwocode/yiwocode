//! Side-effect-free help, before parsing paths or opening a terminal.
use std::{
    io::{self, Write},
    process::ExitCode,
};

const COMMANDS: &str = include_str!("usage.txt");
const OPTIONS: &str = include_str!("options.txt");

/// Respond to exact help and version requests on both executables.
pub fn usage(daemon: bool, args: &[&str]) -> Option<ExitCode> {
    let result = match args {
        ["-V" | "--version"] => writeln!(io::stdout(), "{}", crate::VERSION),
        ["help", rest @ ..] | [rest @ .., "-h" | "--help"] => {
            match render(daemon, rest, yiwocode_client::chinese()) {
                Some(output) => write!(io::stdout(), "{output}"),
                None => {
                    eprintln!("Unknown help topic. See --help");
                    return Some(ExitCode::from(2));
                }
            }
        }
        _ => return None,
    };
    Some(if result.is_ok() {
        ExitCode::SUCCESS
    } else {
        ExitCode::FAILURE
    })
}

fn render(daemon: bool, topic: &[&str], zh: bool) -> Option<String> {
    let text = |en: &'static str, cn: &'static str| if zh { cn } else { en };
    let program = if daemon { "yiwocoded" } else { "yiwo" };
    let mut output = format!("{program} {}\n", crate::VERSION);
    let group = topic.first().copied().unwrap_or("");
    if topic.len() > 2 || (!group.is_empty() && daemon != (group == "service")) {
        return None;
    }
    if topic.is_empty() {
        output += if daemon {
            text(
                "Run the server  •  yiwocoded [OPTIONS]\n",
                "启动服务  •  yiwocoded [选项]\n",
            )
        } else {
            text(
                "Open the workbench with yiwo or run yiwo COMMAND [OPTIONS]\n",
                "运行 yiwo 打开工作台，或使用 yiwo 命令 [选项]\n",
            )
        };
        output += text(
            "  -h, --help   Help     -V, --version   Version\n",
            "  -h, --help   帮助     -V, --version   版本\n",
        );
    }
    let mut found = false;
    for line in COMMANDS.lines() {
        let mut parts = line.split('|');
        let syntax = parts.next()?;
        let summary = text(parts.next()?, parts.next()?);
        let mut words = syntax.split_ascii_whitespace();
        let name = words.next()?;
        let leaf = words
            .next()
            .filter(|v| v.as_bytes()[0].is_ascii_lowercase());
        if daemon != (name == "service")
            || match topic {
                [] => leaf.is_some(),
                [g] => name != *g,
                [g, l] => name != *g || leaf != Some(*l),
                _ => true,
            }
        {
            continue;
        }
        found = true;
        if topic.is_empty() {
            output += &format!("  {name:16} {summary}\n");
        } else {
            output += &format!("  {program} {syntax}\n      {summary}\n");
        }
    }
    if !found {
        return None;
    }
    let option_group = if daemon && topic.is_empty() {
        "daemon"
    } else {
        group
    };
    for line in OPTIONS.lines() {
        let mut parts = line.split('|');
        let scope = parts.next()?;
        let syntax = parts.next()?;
        let summary = text(parts.next()?, parts.next()?);
        if scope == option_group {
            output += &format!("  {syntax:28} {summary}\n");
        }
    }
    if matches!(
        group,
        "project"
            | "file"
            | "profile"
            | "user"
            | "member"
            | "device"
            | "audit"
            | "session"
            | "notifications"
    ) {
        output += text(
            "Append [--server NAME] [--json] in this order. NAME must be selected.\n",
            "可按顺序追加 [--server NAME] [--json]，NAME 必须是当前连接。\n",
        );
    }
    if matches!(group, "project" | "session" | "file" | "profile") {
        output += text(
            "In an interactive terminal, omit --key to generate a request ID. File commands can omit the workspace ID after project use. Scripts keep explicit IDs and keys.\n",
            "交互终端中可省略 --key 自动生成请求号。用 project use 选择项目后，文件命令可省略工作区 ID。脚本继续使用明确的 ID 和请求号。\n",
        );
    }
    if group == "connection" {
        output += text(
            "Append --json for machine output.\n",
            "可追加 --json 输出机器可读结果。\n",
        );
    }
    if group == "script" {
        output += text(
            "Read a scoped JSON request from stdin. See docs/clients/cli.md.\n",
            "从标准输入读取限定范围的 JSON 请求。详见 docs/clients/cli.md。\n",
        );
    }
    if matches!(group, "server" | "admin" | "service" | "daemon" | "add") || daemon {
        output += text(
            "Installed defaults: <root>/config/server.toml and <root>/data. Use absolute paths.\n",
            "安装入口默认使用 <安装目录>/config/server.toml 和 <安装目录>/data。请使用绝对路径。\n",
        );
    }
    if group == "service" {
        output += text(
            "Linux: user systemd at login, system unit for root. Windows: elevated console and a service logon account owning the data.\n",
            "Linux 普通用户登录时启动，root 使用系统级服务。Windows 需要提升权限，服务账号须拥有数据目录和服务登录权限。\n",
        );
    }
    let examples = match (daemon, group) {
        (true, "") => "yiwocoded --listen 127.0.0.1:8000\n  yiwocoded service --help",
        (true, _) => {
            "yiwocoded service install --listen 127.0.0.1:8000 --now\n  yiwocoded service status"
        }
        (false, "setup") => {
            "yiwo setup  (127.0.0.1:8000)\n  yiwo setup --service\n  yiwo connect ./connect.json"
        }
        (false, "" | "add" | "connect") => {
            "yiwo\n  yiwo status\n  yiwo connect local\n  yiwo project list\n  yiwo help session create"
        }
        _ => "",
    };
    if !examples.is_empty() {
        output += text("\nExamples\n  ", "\n示例\n  ");
        output += examples;
        output.push('\n');
    }
    if topic.is_empty() {
        output += text(
            "Use COMMAND --help for details.\n",
            "使用 命令 --help 查看详细帮助。\n",
        );
    }
    Some(output)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn wait_only_for_supported_requests() {
        for zh in [true, false] {
            for verb in ["send", "interrupt", "watch", "create", "inspect"] {
                let help = render(false, &["script", verb], zh).unwrap();
                assert_eq!(
                    help.contains("--wait"),
                    matches!(verb, "send" | "interrupt" | "watch")
                );
            }
        }
    }

    #[test]
    fn all_topics_in_both_languages() {
        for line in COMMANDS.lines() {
            let syntax = line.split('|').next().unwrap();
            let topic = syntax
                .split_ascii_whitespace()
                .take(2)
                .take_while(|w| w.as_bytes()[0].is_ascii_lowercase())
                .collect::<Vec<_>>();
            for zh in [true, false] {
                let output = render(topic[0] == "service", &topic, zh).unwrap();
                assert!(output.contains(syntax));
            }
        }
        assert!(render(false, &["admin", "unknown"], true).is_none());
    }
}
