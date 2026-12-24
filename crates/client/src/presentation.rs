//! Presentation on the current-thread terminal runtime. Never translate wire data.
use crate::Error;
use std::{cell::Cell, env};
use time::{OffsetDateTime, UtcOffset, format_description::well_known::Rfc3339};

#[derive(Clone, Copy, PartialEq, serde::Deserialize, serde::Serialize)]
pub(crate) enum Theme {
    System,
    Light,
    Dark,
}

#[derive(Default, Clone, Copy, PartialEq, serde::Deserialize, serde::Serialize)]
pub(crate) enum ThinkingMode {
    #[default]
    Compact,
    Fixed,
    Status,
}
impl ThinkingMode {
    pub fn label(self) -> &'static str {
        match self {
            Self::Compact => text("Compact", "精简"),
            Self::Fixed => text("Fixed", "固定区域"),
            Self::Status => text("Status only", "只显示状态"),
        }
    }
}
#[derive(Clone, Copy, serde::Deserialize, serde::Serialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Preferences {
    pub chinese: bool,
    pub theme: Theme,
    pub plain: bool,
    #[serde(default)]
    pub thinking: ThinkingMode,
    #[serde(skip)]
    force_plain: bool,
}

fn is_chinese(tag: &str) -> bool {
    tag.split(['-', '_', '.', '@'])
        .next()
        .is_some_and(|s| s.eq_ignore_ascii_case("zh"))
}

impl Preferences {
    fn system() -> Self {
        let chinese = ["YIWO_LOCALE", "LC_ALL", "LC_MESSAGES", "LANG"]
            .into_iter()
            .filter_map(|key| env::var(key).ok())
            .find(|value| !value.is_empty() && value != "system")
            .is_some_and(|value| is_chinese(&value));
        let theme = match env::var("YIWO_THEME").as_deref() {
            Ok("light") => Theme::Light,
            Ok("dark") => Theme::Dark,
            _ => Theme::System,
        };
        let force_plain = env::var_os("NO_COLOR").is_some_and(|s| !s.is_empty());
        Self {
            chinese,
            thinking: Default::default(),
            theme,
            plain: force_plain,
            force_plain,
        }
    }

    pub fn restore(mut self, saved: Self) -> Self {
        self.theme = saved.theme;
        self.thinking = saved.thinking;
        self.chinese = saved.chinese;
        self.plain = self.force_plain || saved.plain;
        self
    }

    pub fn effective_theme(self) -> Theme {
        if self.theme != Theme::System {
            return self.theme;
        }
        // Use the terminal hint without injecting a query into the input stream.
        match env::var("COLORFGBG")
            .ok()
            .and_then(|v| v.rsplit(';').next()?.parse::<u8>().ok())
        {
            Some(7 | 10..=15) => Theme::Light,
            _ => Theme::Dark,
        }
    }

    pub fn cycle(&mut self, key: u8) {
        match key {
            2 => self.chinese = !self.chinese,
            3 => {
                self.theme = match self.theme {
                    Theme::System => Theme::Light,
                    Theme::Light => Theme::Dark,
                    Theme::Dark => Theme::System,
                }
            }
            5 => {
                self.thinking = match self.thinking {
                    ThinkingMode::Compact => ThinkingMode::Fixed,
                    ThinkingMode::Fixed => ThinkingMode::Status,
                    ThinkingMode::Status => ThinkingMode::Compact,
                }
            }
            4 if !self.force_plain => self.plain = !self.plain,
            _ => (),
        }
    }

    pub fn fields(self) -> [&'static str; 3] {
        let language = text("English", "中文");
        let theme = match self.theme {
            Theme::System => text("System", "跟随系统"),
            Theme::Light => text("Light", "浅色"),
            Theme::Dark => text("Dark", "深色"),
        };
        let color = match (self.force_plain, self.plain) {
            (true, _) => text("No color (NO_COLOR)", "无色 (NO_COLOR)"),
            (_, true) => text("No color", "无色"),
            _ => text("Color", "彩色"),
        };
        [language, theme, color]
    }

    pub fn labels(self) -> String {
        let [language, theme, color] = self.fields();
        format!("F2 {language}   F3 {theme}   F4 {color}")
    }
}

thread_local! {
    static ACTIVE: Cell<Preferences> = Cell::new(Preferences::system());
}

pub(crate) fn current() -> Preferences {
    ACTIVE.get()
}

/// Restore the caller's settings on every return, including terminal errors.
pub(crate) struct Scope(Preferences);

impl Scope {
    pub fn enter() -> Self {
        Self(current())
    }

    pub fn apply(&self, preferences: Preferences) {
        ACTIVE.set(preferences);
    }
}

impl Drop for Scope {
    fn drop(&mut self) {
        ACTIVE.set(self.0);
    }
}

pub(crate) fn text(english: &'static str, chinese: &'static str) -> &'static str {
    if current().chinese { chinese } else { english }
}

fn local(value: OffsetDateTime) -> String {
    let date = UtcOffset::local_offset_at(value)
        .ok()
        .and_then(|offset| value.checked_to_offset(offset))
        .unwrap_or(value);
    let offset = date.offset().whole_seconds();
    let sign = if offset < 0 { '-' } else { '+' };
    let absolute = offset.unsigned_abs();
    let mut line = format!(
        "{} {:02}:{:02}:{:02} {sign}{:02}:{:02}",
        date.date(),
        date.hour(),
        date.minute(),
        date.second(),
        absolute / 3600,
        absolute / 60 % 60
    );
    if !absolute.is_multiple_of(60) {
        line.push_str(&format!(":{:02}", absolute % 60));
    }
    line
}

pub(crate) fn event_time(timestamp: &str) -> Result<String, Error> {
    OffsetDateTime::parse(timestamp, &Rfc3339)
        .map(local)
        .map_err(|_| Error::Protocol)
}

pub(crate) fn recorded(seconds: u64) -> String {
    i64::try_from(seconds)
        .ok()
        .and_then(|s| OffsetDateTime::from_unix_timestamp(s).ok())
        .map_or_else(|| format!("Unix {seconds}"), local)
}

impl Error {
    // Match typed errors only. The original redacted diagnostic is retained for
    // usage syntax and operations that need an exact reference for recovery.
    pub(crate) fn localized(&self) -> String {
        if !current().chinese {
            return self.to_string();
        }
        match self {
            Self::Ambiguous => "有多个同名结果，请用列表中的准确 ID",
            Self::Missing => "找不到可访问的目标，请核对列表与当前选择",
            Self::NoRoot => "尚未配置项目目录，请联系服务所有者用 --project-root 指定目录后启动",
            Self::NoSelection => "未选择连接，请运行 yiwo 或 yiwo use 名称",
            Self::Cancelled => "操作已取消",
            Self::NotRunning => {
                "未发现已初始化的本机 HTTP 服务，请运行 yiwo setup 或检查 --data-dir"
            }
            Self::IdentityChanged => "服务身份不匹配，请核对后移除旧连接并重新添加",
            Self::Denied => "认证或目标核验失败",
            Self::Conflict => "发生冲突，请核对身份、版本及其他操作",
            Self::Status(404) => "记录不存在或不可见",
            Self::Status(code) => return format!("服务返回 HTTP {code}"),
            Self::Protocol | Self::Decode(_) => "服务响应无效",
            Self::Recovery(_) => "会话恢复失败",
            Self::CursorExpired => "游标已过期",
            Self::PreviewExpired(_) => "预览已过期，请重新复核",
            Self::TransferSize(_) => "超过容量，请缩短文本或减少所选项目",
            Self::TransferContent(_) => "内容或附件不受支持，请检查隐私数据并调整选择",
            Self::RateLimited => "登录过于频繁，请稍后再试",
            Self::ReadUnknown(_) => "已读状态未知。请重新查看通知后再决定是否重试",
            Self::AdministrationUnknown(_) => "变更结果未知。请先核对目录与审计记录",
            Self::PolicyUnknown(_) => "保存结果未知。请先重新读取设置",
            Self::Timeout(_) => "请求超时，请先核对状态再重试",
            Self::Transport(_) => "连接中断，请先核对状态再重试",
            Self::Tls(_) => "无法验证 TLS 连接或证书",
            Self::Io(_) => "客户端输入或输出失败",
            Self::Invalid | Self::Json(_) => "客户端目录或记录无效",
            Self::Restore(_) => "终端恢复失败",
            Self::TerminalCleanup(primary, _) => {
                return format!("{}。终端恢复失败", primary.localized());
            }
            Self::Cleanup(primary, _) => {
                return format!("{}。注销失败，请检查设备权限", primary.localized());
            }
            Self::DraftStorage(_) => "未能保存本地草稿，请检查受保护存储或其他打开的终端",
            Self::Vault => {
                "无法读取受保护的登录，请检查客户端目录权限，或执行 yiwo logout 后重新登录"
            }
            Self::LocalLogout(_) => {
                "命令行和工作台已在本机退出，远端撤销尚未确认，请从其他登录检查设备"
            }
            Self::Logout(_) => "注销失败，请检查设备权限和操作状态",
            Self::WorktreeConflict(_) => {
                "工作树冲突。可能已部分生效，请保留并核对仓库、目录和登记记录"
            }
            Self::GitAccessLost(_) => {
                "派发后失去 Git 访问权限。写入可能已生效，请保留原请求 ID 并先核实"
            }
            _ => return self.to_string(),
        }
        .to_owned()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn localized_without_modifying_original_data() {
        assert!(is_chinese("zh_CN.UTF-8"));
        assert!(is_chinese("zh-Hant"));
        assert!(!is_chinese("zho"));
        assert!(event_time("2026-02-29T12:00:00Z").is_err());
        assert_eq!(
            event_time("2024-01-01T08:00:00+08:00").unwrap(),
            recorded(1704067200)
        );
        assert_eq!(recorded(u64::MAX), format!("Unix {}", u64::MAX));
        let initial = current().chinese;
        {
            let scope = Scope::enter();
            let mut preferences = current();
            preferences.chinese = true;
            preferences.force_plain = true;
            preferences.plain = true;
            preferences.cycle(4);
            scope.apply(preferences);
            assert!(current().plain);
            assert_eq!(text("Draft", "草稿"), "草稿");
        }
        assert_eq!(current().chinese, initial);
    }
}
