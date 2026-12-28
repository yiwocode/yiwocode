//! Public session commands with a single bounded, explicit interpretation.
use serde_json::{Value, json};

/// A command is never reconstructed from an ordinary message.
#[derive(Clone, PartialEq, Eq)]
pub enum Local {
    /// A closed command on the bound Codex receiver.
    Codex(String),
    /// Mark only the selected Claude history archived.
    Archive,
    /// Clear the archive mark on that history.
    Unarchive,
    /// Set the bound history title using the opt-in SDK.
    Title(String),
    /// Assign a tag to an untagged history.
    Tag(String),
    /// Clear the existing tag.
    Untag,
    /// Set the native session title.
    Rename(String),
    /// Select the active branch in the current Pi history.
    Navigate(String),
    /// An explicit workspace command, excluded from model context.
    Bash(String),
    /// Generate a private draft from branch text without publishing.
    BugSummary(String),
    /// Discover or request an installed Pi extension command.
    Extension(String),
    /// Set the native session color.
    Color(String),
    /// User-directed, foreground Claude review of explicit inline text only.
    Review(String),
    /// Request a one-line account of the current work from the bound model.
    Recap,
    /// Inspect the native peer list without exposing other session names.
    ListAgents,
    /// Ask whether a goal exists.
    Goal,
    /// Explicit, bounded execution without writing the native transcript.
    RunGoal(String),
    /// Drop the active goal.
    ClearGoal,
}
pub(super) fn valid_line(command: &str) -> bool {
    !command.is_empty()
        && command.len() <= 4096
        && command.trim_matches(super::slash::space) == command
        && !command.chars().any(|c| {
            c.is_control() || matches!(c, '\u{2028}' | '\u{2029}' | '\u{061c}' | '\u{200e}'..='\u{200f}' | '\u{202a}'..='\u{202e}' | '\u{2066}'..='\u{2069}')
        })
}

impl Local {
    pub fn codex_local(&self) -> bool {
        matches!(self, Self::Codex(_))
    }
    pub fn claude_local(&self) -> bool {
        !self.pi_only() && !self.codex_local()
    }
    /// Operations that must never be dispatched to a different provider.
    pub fn pi_only(&self) -> bool {
        matches!(
            self,
            Self::Navigate(_) | Self::Extension(_) | Self::Bash(_) | Self::BugSummary(_)
        )
    }
    /// Explicit local actions supported by the Pi bridge.
    pub fn pi_local(&self) -> bool {
        self.pi_only() || matches!(self, Self::Rename(_))
    }

    /// Explicit RPC actions available for a saved RPi session.
    pub fn rpi_local(&self) -> bool {
        matches!(self, Self::Rename(_) | Self::Bash(_))
    }

    /// Exact built-in command name.
    pub fn name(&self) -> &'static str {
        match self {
            Self::Codex(_) => "codex",
            Self::Archive => "native-archive",
            Self::Unarchive => "native-unarchive",
            Self::Title(_) => "native-title",
            Self::Tag(_) => "native-tag",
            Self::Untag => "native-untag",
            Self::Review(_) => "code-review",
            Self::Recap => "recap",
            Self::ListAgents => "list-agents",
            Self::Rename(_) => "rename",
            Self::Bash(_) => "bash",
            Self::Extension(_) => "extension",
            Self::BugSummary(_) => "bug-summary",
            Self::Navigate(_) => "tree",
            Self::Color(_) => "color",
            Self::Goal | Self::RunGoal(_) | Self::ClearGoal => "goal",
        }
    }
    /// Distinct catalog requirements even for a shared name.
    pub fn feature(&self) -> &'static str {
        match self {
            Self::Codex(arg) => {
                super::shortcuts::codex_argument(arg).map_or("", |(entry, _)| entry.feature)
            }
            Self::Archive => "session.archive",
            Self::Unarchive => "session.unarchive",
            Self::Tag(_) | Self::Untag => "session.metadata.update",
            Self::Bash(_)
            | Self::Extension(_)
            | Self::BugSummary(_)
            | Self::Navigate(_)
            | Self::Rename(_) => super::shortcuts::pi_command(self.name())
                .expect("bundled Pi command")
                .required(self.argument()),
            Self::Title(_) => "session.name.set",
            Self::Color(_) => "display.theme",
            Self::Review(_) => "command.review",
            Self::Recap => "nativeCommands.invoke",
            Self::ListAgents => "agent.list",
            Self::Goal => "session.goal.get",
            Self::RunGoal(_) => "session.goal.set",
            Self::ClearGoal => "session.goal.clear",
        }
    }
    /// Canonical native argument.
    pub fn argument(&self) -> &str {
        match self {
            Self::Codex(s) => s,
            Self::Archive | Self::Unarchive | Self::Untag => "",
            Self::Review(s)
            | Self::Extension(s)
            | Self::BugSummary(s)
            | Self::Bash(s)
            | Self::Navigate(s) => s,
            Self::Title(s) | Self::Tag(s) | Self::Rename(s) | Self::Color(s) | Self::RunGoal(s) => {
                s
            }
            Self::Recap | Self::ListAgents | Self::Goal => "",
            Self::ClearGoal => "clear",
        }
    }
    /// SDK edits cannot be interpreted as slash commands by the CLI.
    pub fn history_edit(&self) -> bool {
        matches!(
            self,
            Self::Archive | Self::Unarchive | Self::Title(_) | Self::Tag(_) | Self::Untag
        )
    }
    /// Require a fresh listing from the selected native history.
    pub fn applicable(&self, listing: &super::listing::Listing) -> bool {
        let super::listing::Listing::History {
            archived,
            tagged: Some(tagged),
            ..
        } = listing
        else {
            return false;
        };
        match self {
            Self::Archive => !archived,
            Self::Unarchive => *archived,
            Self::Title(_) => true,
            Self::Tag(_) => !tagged,
            Self::Untag => *tagged,
            _ => false,
        }
    }
    /// Require an explicit title to avoid native automatic generation.
    pub fn valid(&self) -> bool {
        match self {
            Self::Codex(arg) => super::shortcuts::codex_argument(arg).is_some(),
            Self::Archive | Self::Unarchive | Self::Untag => true,
            Self::Extension(command) => {
                let name = command.split(' ').next().and_then(|s| s.strip_prefix('/'));
                command == "list"
                    || (valid_line(command)
                        && name.is_some_and(|s| {
                            (1..=128).contains(&s.len())
                                && s.bytes()
                                    .all(|b| b.is_ascii_alphanumeric() || b".:_-".contains(&b))
                        }))
            }
            Self::Bash(command) | Self::BugSummary(command) => valid_line(command),
            Self::Navigate(argument) => super::tree::Navigation::parse(argument).is_some(),
            Self::Title(title) | Self::Tag(title) | Self::Rename(title) => {
                !title.is_empty()
                    && title.chars().count() <= 80
                    && !title.ends_with(' ')
                    && title.chars().enumerate().all(|(i, c)| {
                        c.is_ascii_alphanumeric()
                            || ('一'..='鿿').contains(&c)
                            || i > 0 && " _-".contains(c)
                    })
            }
            Self::Color(color) => matches!(
                color.as_str(),
                "red" | "blue" | "green" | "yellow" | "purple" | "orange" | "pink" | "cyan"
            ),
            Self::Review(value) => value.strip_prefix("text ").is_some_and(|text| {
                text.chars().count() <= 2000
                    && text
                        .chars()
                        .next()
                        .is_some_and(|c| c.is_ascii_alphanumeric() || ('一'..='鿿').contains(&c))
                    && !text.ends_with(' ')
                    && !text.contains("  ")
                    && text.chars().all(|c| {
                        c == ' '
                            || ('一'..='鿿').contains(&c)
                            || c.is_ascii_graphic() && !matches!(c, '`' | '@')
                    })
            }),
            Self::RunGoal(condition) => {
                !condition.is_empty()
                    && condition.chars().count() <= 4000
                    && !condition.ends_with(' ')
                    && !condition.eq_ignore_ascii_case("clear")
                    && condition.chars().enumerate().all(|(i, c)| {
                        c.is_ascii_alphanumeric()
                            || ('一'..='鿿').contains(&c)
                            || i > 0 && " _.,!?，。！？-".contains(c)
                    })
            }
            Self::Recap | Self::ListAgents | Self::Goal | Self::ClearGoal => true,
        }
    }
    /// Decode only a closed native_command part.
    pub fn part(value: &Value) -> Option<Self> {
        if value["type"] != "native_command"
            || value.as_object()?.len() != 2 + usize::from(value.get("argument").is_some())
        {
            return None;
        }
        let arg = match value.get("argument") {
            Some(v) => Some(v.as_str()?),
            None => None,
        };
        Self::parse(value["name"].as_str()?, arg)
    }
    /// Parse exact tokens from a selected action.
    pub fn parse(name: &str, arg: Option<&str>) -> Option<Self> {
        let op = match (name, arg) {
            ("codex", Some(arg)) => Self::Codex(arg.into()),
            ("native-archive", None) => Self::Archive,
            ("native-unarchive", None) => Self::Unarchive,
            ("native-title", Some(s)) => Self::Title(s.into()),
            ("native-tag", Some(s)) => Self::Tag(s.into()),
            ("native-untag", None) => Self::Untag,
            ("color", Some(s)) => Self::Color(s.into()),
            ("code-review", Some(s)) => Self::Review(s.into()),
            ("recap", None) => Self::Recap,
            ("list-agents", None) => Self::ListAgents,
            ("goal", None) => Self::Goal,
            ("goal", Some("clear")) => Self::ClearGoal,
            ("goal", Some(s)) => Self::RunGoal(s.strip_prefix("run ")?.into()),
            (name, Some(s)) => {
                use super::shortcuts::{PiAction, pi_command};
                match pi_command(name)?.action? {
                    PiAction::Navigate => Self::Navigate(s.into()),
                    PiAction::Extension => Self::Extension(s.into()),
                    PiAction::BugSummary => Self::BugSummary(s.into()),
                    PiAction::Bash => Self::Bash(s.into()),
                    PiAction::Rename => Self::Rename(s.into()),
                }
            }
            _ => return None,
        };
        op.valid().then_some(op)
    }
    /// Serialize without a redundant parameter for status.
    pub fn payload(&self) -> Value {
        let mut part = json!({"type":"native_command","name":self.name()});
        if let Self::RunGoal(condition) = self {
            part["argument"] = json!(format!("run {condition}"));
        } else if !self.argument().is_empty() {
            part["argument"] = json!(self.argument());
        }
        json!({"content":[part]})
    }
    /// Native spelling for a verified selection, also used in private history.
    pub fn line(&self) -> String {
        if let Self::Codex(arg) = self {
            return format!("/{arg}");
        }
        if self.argument().is_empty() {
            return format!("/{}", self.name());
        }
        format!("/{} {}", self.name(), self.argument())
    }
}
#[test]
fn only_explicit_valid_commands_round_trip() {
    for (name, arg) in [
        ("code-review", Some("text Python: n = 3 - 1")),
        ("recap", None),
        ("list-agents", None),
        ("goal", None),
        ("goal", Some("run Reply only READY")),
        ("goal", Some("clear")),
        ("color", Some("blue")),
        ("rename", Some("测试 Atlas")),
    ] {
        let op = Local::parse(name, arg).unwrap();
        assert!(Local::part(&op.payload()["content"][0]) == Some(op));
    }
    for s in ["", " bad", "bad\n", "/command", "-flag", "title\u{202e}"] {
        assert!(Local::parse("rename", Some(s)).is_none());
    }
    for text in [
        "text ",
        "other",
        "text  two",
        "text /goal",
        "text a @example.txt",
        "text a  b",
        "text a`b",
        "text a\nb",
        "text a ",
    ] {
        assert!(Local::parse("code-review", Some(text)).is_none());
    }
    assert!(Local::parse("goal", Some("set")).is_none());
    assert!(Local::part(&json!({"type":"native_command","name":"goal","argument":null})).is_none());
}

#[test]
fn claude_history_writes_are_distinct_exact_commands() {
    for (name, arg, feature) in [
        ("native-archive", None, "session.archive"),
        ("native-unarchive", None, "session.unarchive"),
        ("native-title", Some("Atlas 2"), "session.name.set"),
        ("native-tag", Some("Atlas 1"), "session.metadata.update"),
        ("native-untag", None, "session.metadata.update"),
    ] {
        let op = Local::parse(name, arg).expect("explicit history edit");
        assert_eq!(op.feature(), feature);
        assert!(Local::part(&op.payload()["content"][0]) == Some(op));
    }
    for (name, arg) in [
        ("native-archive", Some("other")),
        ("native-title", None),
        ("native-title", Some(" /reset")),
        ("native-tag", None),
        ("native-tag", Some("bad\nlabel")),
        ("native-untag", Some("id")),
        ("native-delete", None),
    ] {
        assert!(Local::parse(name, arg).is_none());
    }
}

#[test]
fn direct_bash_requires_an_exact_explicit_command() {
    let command = Local::parse("bash", Some("printf hello")).unwrap();
    assert!(command.pi_only());
    assert!(Local::part(&command.payload()["content"][0]) == Some(command));
    for text in [
        "",
        " hi",
        "ls ",
        "echo\ncmd",
        "\u{feff}printf hello",
        "pwd\u{feff}",
        "printf\u{2028}hello",
        "printf\u{2029}hello",
        "h\u{202e}i",
        &"字".repeat(1366),
    ] {
        assert!(Local::parse("bash", Some(text)).is_none());
        assert!(Local::parse("bug-summary", Some(text)).is_none());
        assert!(Local::parse("extension", Some(text)).is_none());
    }
}

#[test]
fn extension_commands_preserve_explicit_arguments_and_scope() {
    for (arg, feature) in [
        ("list", "extension.list"),
        ("/note:2 \"two words\" 中文", "extension.invoke"),
        ("/list", "extension.invoke"),
    ] {
        let cmd = Local::parse("extension", Some(arg)).unwrap();
        assert!(cmd.pi_only());
        assert_eq!(cmd.feature(), feature);
        assert_eq!(cmd.argument(), arg);
        assert!(Local::part(&cmd.payload()["content"][0]) == Some(cmd));
    }
    for invalid in [
        "list now",
        "/",
        "//note",
        "/note\targ",
        "/note \u{2066}",
        "/note ",
        &format!("/{}", "a".repeat(129)),
    ] {
        assert!(Local::parse("extension", Some(invalid)).is_none());
    }
}

#[test]
fn codex_operations_are_closed_and_separate() {
    for query in [
        "history",
        "rename Atlas",
        "goal set Check logs",
        "goal",
        "goal clear",
        "review",
        "review Focus tests",
        "memory off",
    ] {
        let op = Local::parse("codex", Some(query)).unwrap();
        assert!(!op.pi_local() && !op.rpi_local());
        assert!(Local::part(&op.payload()["content"][0]) == Some(op));
    }
    for query in [
        "",
        "history extra",
        "rename",
        "goal set ",
        "rename a\nb",
        "memory on extra",
        "review  ",
        "thread/delete",
    ] {
        assert!(Local::parse("codex", Some(query)).is_none());
    }
}
