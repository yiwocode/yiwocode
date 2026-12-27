//! Public session commands with a single bounded, explicit interpretation.
use serde_json::{Value, json};

/// A command is never reconstructed from an ordinary message.
#[derive(Clone, PartialEq, Eq)]
pub enum Local {
    /// Set the native session title.
    Rename(String),
    /// Set the native session color.
    Color(String),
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
impl Local {
    /// Exact built-in command name.
    pub fn name(&self) -> &'static str {
        match self {
            Self::Recap => "recap",
            Self::ListAgents => "list-agents",
            Self::Rename(_) => "rename",
            Self::Color(_) => "color",
            Self::Goal | Self::RunGoal(_) | Self::ClearGoal => "goal",
        }
    }
    /// Distinct catalog requirements even for a shared name.
    pub fn feature(&self) -> &'static str {
        match self {
            Self::Rename(_) => "session.name.set",
            Self::Color(_) => "display.theme",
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
            Self::Rename(s) | Self::Color(s) | Self::RunGoal(s) => s,
            Self::Recap | Self::ListAgents | Self::Goal => "",
            Self::ClearGoal => "clear",
        }
    }
    /// Require an explicit title to avoid native automatic generation.
    pub fn valid(&self) -> bool {
        match self {
            Self::Rename(title) => {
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
            ("rename", Some(s)) => Self::Rename(s.into()),
            ("color", Some(s)) => Self::Color(s.into()),
            ("recap", None) => Self::Recap,
            ("list-agents", None) => Self::ListAgents,
            ("goal", None) => Self::Goal,
            ("goal", Some("clear")) => Self::ClearGoal,
            ("goal", Some(s)) => Self::RunGoal(s.strip_prefix("run ")?.into()),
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
        if self.argument().is_empty() {
            return format!("/{}", self.name());
        }
        format!("/{} {}", self.name(), self.argument())
    }
}
#[test]
fn only_explicit_valid_commands_round_trip() {
    for (name, arg) in [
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
    assert!(Local::parse("goal", Some("set")).is_none());
    assert!(Local::part(&json!({"type":"native_command","name":"goal","argument":null})).is_none());
}
