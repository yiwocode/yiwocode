//! Static native composer entries shared with Web. These describe client
//! input only. The current catalog and server still decide every request.
use super::{inspection::ClaudeSession, listing::Listing, turn::Choice};
use serde::Deserialize;
use std::sync::LazyLock;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Inspection {
    pub name: &'static str,
    pub feature: &'static str,
    pub query: &'static str,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
enum Gate {
    Available,
    Title,
    Tagged,
    Untagged,
    Guide,
    Session,
    Resumed,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Action {
    pub name: &'static str,
    pub feature: &'static str,
    gate: Gate,
    #[serde(default)]
    pub(super) presets: Vec<Preset>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Preset {
    pub(super) argument: &'static str,
    pub(super) choice: Choice,
}

impl Action {
    /// Extra visibility checks beyond the effective feature flag.
    pub fn offered(&self, info: &ClaudeSession, has: impl Fn(&str) -> bool) -> bool {
        if !has(self.feature) {
            return false;
        }
        match self.gate {
            Gate::Available => true,
            Gate::Title => has("session.metadata.update"),
            Gate::Tagged | Gate::Untagged => matches!(
                &info.listing,
                Some(Listing::History { tagged: Some(tagged), .. })
                    if *tagged == matches!(self.gate, Gate::Tagged)
            ),
            Gate::Guide => info.project_guide,
            Gate::Session => info.session_actions.iter().any(|name| name == self.name),
            Gate::Resumed => info.resumed,
        }
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Notice {
    name: &'static str,
    pub en: &'static str,
    pub zh: &'static str,
}

/// Explain a listed name without granting it a route or permission.
pub fn command_notice(name: &str) -> Option<&'static Notice> {
    CATALOG.notices.iter().find(|item| item.name == name)
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields, bound(deserialize = "'de: 'static"))]
struct Catalog {
    pi: Vec<PiShortcut>,
    notices: Vec<Notice>,
    inspections: Vec<Inspection>,
    actions: Vec<Action>,
}

// The bundled constant is checked by the catalog test. Never parse a
// provider response or a user-controlled file into client operations.
static CATALOG: LazyLock<Catalog> = LazyLock::new(|| {
    serde_json::from_str(include_str!("shortcuts.json")).expect("invalid bundled shortcuts")
});

/// Pi commands are scoped to one private session. These describe the UI
/// route. The server checks the effective feature again at submission.
#[derive(Deserialize, Clone, Copy, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub enum PiKind {
    Cycle,
    Tree,
    Local,
    Export,
    Resource,
    Delegate,
}

#[derive(Deserialize, Clone, Copy, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub enum PiAction {
    Navigate,
    Extension,
    BugSummary,
    Bash,
    Rename,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Hint {
    pub en: &'static str,
    pub zh: &'static str,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PiShortcut {
    pub name: &'static str,
    pub feature: &'static str,
    pub kind: PiKind,
    pub action: Option<PiAction>,
    pub invoke: Option<&'static str>,
    pub hint: Option<Hint>,
}

impl PiShortcut {
    pub fn required(&self, argument: &str) -> &'static str {
        if self.action == Some(PiAction::Extension) && argument == "list" {
            self.feature
        } else {
            self.invoke.unwrap_or(self.feature)
        }
    }
}

pub fn pi_commands() -> &'static [PiShortcut] {
    &CATALOG.pi
}
pub fn pi_command(name: &str) -> Option<&'static PiShortcut> {
    pi_commands().iter().find(|item| item.name == name)
}
pub fn pi_arguments(line: &str) -> Option<(&'static PiShortcut, &str)> {
    let (name, argument) = line.trim_start().strip_prefix('/')?.split_once(' ')?;
    Some((pi_command(name)?, argument))
}

#[test]
fn pi_command_routes_are_unique_and_match_the_wire() {
    use super::local::Local;
    use crate::capabilities::FEATURES;
    let mut names = std::collections::BTreeSet::new();
    for entry in pi_commands() {
        assert!(names.insert(entry.name));
        assert!(FEATURES.contains(&entry.feature));
        if let Some(name) = entry.invoke {
            assert!(FEATURES.contains(&name));
        }
        assert_eq!(
            entry.action.is_some(),
            matches!(entry.kind, PiKind::Tree | PiKind::Local)
        );
        if entry.action.is_some() {
            let arg = if entry.kind == PiKind::Tree {
                "3"
            } else {
                "list"
            };
            let cmd = Local::parse(entry.name, Some(arg)).unwrap();
            assert_eq!(cmd.name(), entry.name);
            assert_eq!(cmd.feature(), entry.required(arg));
            assert_eq!(pi_arguments(&cmd.line()).unwrap().1, arg);
            assert!(Local::parse(entry.name, None).is_none());
            assert!(Local::parse(entry.name, Some("")).is_none());
        }
    }
    assert_eq!(names.len(), 10);
    assert_eq!(
        Local::Extension("/demo".into()).feature(),
        "extension.invoke"
    );
}

pub fn inspections() -> &'static [Inspection] {
    &CATALOG.inspections
}
pub fn actions() -> &'static [Action] {
    &CATALOG.actions
}
pub fn action(name: &str) -> Option<&'static Action> {
    actions().iter().find(|item| item.name == name)
}

#[test]
fn bundled_shortcuts_have_unique_routes_and_typed_presets() {
    use super::{listing::Lookup, turn};
    use crate::capabilities::FEATURES;
    let mut seen = std::collections::BTreeSet::new();
    for notice in &CATALOG.notices {
        assert!(seen.insert(notice.name));
        assert!(!notice.en.is_empty() && !notice.zh.is_empty());
    }
    for (name, feature) in inspections()
        .iter()
        .map(|i| (i.name, i.feature))
        .chain(actions().iter().map(|a| (a.name, a.feature)))
    {
        assert!(seen.insert(name), "{name}");
        assert!(FEATURES.contains(&feature), "{feature}");
    }
    for i in inspections() {
        let expected = match i.name {
            "model" | "agents" => String::new(),
            "context" => "?context=1".into(),
            name => format!("?inspect={name}"),
        };
        assert_eq!(i.query, expected);
        assert_eq!(i.query, Lookup::shortcut(i.name).suffix());
        assert!(Lookup::decode(i.query.strip_prefix('?')) == Some(Lookup::shortcut(i.name)));
    }
    for a in actions().iter().filter(|a| !a.presets.is_empty()) {
        let mut arguments = std::collections::BTreeSet::new();
        for p in &a.presets {
            assert!(arguments.insert(p.argument));
            let text = format!("/{} {} task", a.name, p.argument);
            let (choice, prompt) = turn::parse(&text).unwrap();
            assert_eq!(choice.feature(), a.feature);
            assert!(choice == p.choice);
            assert_eq!(prompt, "task");
        }
        assert!(turn::parse(&format!("/{} invalid task", a.name)).is_none());
    }
}
