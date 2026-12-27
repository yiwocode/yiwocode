//! Match the first token only. These functions never expand arguments.

/// Who handles a visible command.
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Source {
    /// YiwoCode action.
    Platform,
    /// Native handler or negotiated ACP operation.
    Native,
    /// Discovered skill in the active scope.
    Skill,
}

/// One current, effective item. The caller supplies one authorized catalog.
pub struct Entry<'a> {
    /// Opaque operation identifier, unique within the generation.
    pub id: &'a str,
    /// Invalidated by any change in scope.
    pub generation: &'a str,
    /// Exact name without a leading slash.
    pub name: &'a str,
    /// Display and disambiguation source.
    pub source: Source,
}

/// Only Text can enter the ordinary prompt path directly.
pub enum Route<'a> {
    /// No control prefix.
    Text(&'a str),
    /// Explicit literal or path. Require a transport that guarantees literal delivery.
    Literal(String),
    /// A menu prefix, never a submission.
    Menu,
    /// No exact match.
    Unknown,
    /// Select a specific source.
    Ambiguous,
    /// Refresh the menu. Never reinterpret an old choice.
    Stale,
    /// Check the input against the selected typed handler before dispatch.
    Action {
        /// Current operation.
        entry: &'a Entry<'a>,
        /// Everything after the name, including separators.
        arguments: &'a str,
    },
}

pub(super) fn space(c: char) -> bool {
    c.is_whitespace() || c == '\u{feff}'
}

/// Validate the existing explicit Pi delegation envelope before admission
/// and again when consuming a persisted draft. Preserve the original task.
pub fn delegation(text: &str) -> bool {
    text.len() <= 65_536
        && !text.contains('\0')
        && text
            .strip_prefix("/subagent ")
            .is_some_and(|task| !task.trim_matches(space).is_empty())
}

/// Return the completion query only for a caret inside the leading command
/// token. The offset is a byte index. Do not call during IME composition.
pub fn query(text: &str, caret: usize) -> Option<&str> {
    let raw = text.trim_start_matches(space).strip_prefix('/')?;
    let end = caret.checked_sub(text.len() - raw.len())?;
    let prefix = raw.get(..end)?;
    (!raw.split(space).next()?.contains('/')).then_some(())?;
    (!prefix.contains(space)).then_some(prefix)
}

/// Resolve a typed draft or an explicit (generation, operation) choice.
/// Duplicate or stale identifiers fail closed even if a name still matches.
pub fn resolve<'a>(
    text: &'a str,
    entries: &'a [Entry<'a>],
    choice: Option<(&str, &str)>,
) -> Route<'a> {
    let Some(raw) = text.trim_start_matches(space).strip_prefix('/') else {
        return if choice.is_some() {
            Route::Stale
        } else {
            Route::Text(text)
        };
    };
    let end = raw.find(space).unwrap_or(raw.len());
    let (name, arguments) = raw.split_at(end);
    if let Some((generation, id)) = choice {
        let mut found = entries.iter().filter(|e| e.id == id);
        return match (found.next(), found.next()) {
            (Some(entry), None)
                if !generation.is_empty()
                    && !id.is_empty()
                    && !name.is_empty()
                    && !name.contains('/')
                    && entry.generation == generation
                    && entry.name == name =>
            {
                Route::Action { entry, arguments }
            }
            _ => Route::Stale,
        };
    }
    if raw.starts_with('/') {
        let mut literal = text.to_owned();
        literal.remove(text.len() - raw.len());
        return Route::Literal(literal);
    }
    if name.contains('/') {
        return Route::Literal(text.to_owned());
    }
    if name.is_empty() {
        return Route::Menu;
    }
    let mut found = entries.iter().filter(|e| e.name == name);
    match (found.next(), found.next()) {
        (None, _) => Route::Unknown,
        (Some(entry), None) => resolve(text, entries, Some((entry.generation, entry.id))),
        _ => Route::Ambiguous,
    }
}

/// Next step after routing. No result is a dispatch permission.
pub enum Preparation<'a> {
    /// Client-owned action. Follow the existing typed platform flow.
    Platform(&'a str),
    /// Complete input for a fresh server check.
    Ready(super::Input),
    /// A parameter or proposal must be supplied in the scoped UI.
    Complete,
}

/// Convert a resolved entry into its advertised argument shape. Supply the
/// matching trusted descriptor for native operations. Platform actions only
/// resolve locally without a native descriptor. Missing arguments stay drafts.
pub fn prepare<'a>(
    route: Route<'a>,
    definition: Option<&super::Definition<'_>>,
) -> Result<Preparation<'a>, crate::error::ErrorCode> {
    use super::{Family, Input, Parameters, family};
    use crate::error::ErrorCode::{BindingChanged, InvalidArgument, UnsupportedCapability};
    let Route::Action { entry, arguments } = route else {
        return Err(InvalidArgument);
    };
    if entry.source == Source::Platform
        && definition.is_none()
        && arguments.trim_matches(space).is_empty()
    {
        return Ok(Preparation::Platform(entry.id));
    }
    let def = definition.ok_or(UnsupportedCapability)?;
    if def.operation != entry.id || def.generation != entry.generation {
        return Err(BindingChanged);
    }
    let blank = arguments.trim_matches(space).is_empty();
    let selected = family(def.feature).ok_or(UnsupportedCapability)?;
    let input = match (entry.source, selected, &def.parameters) {
        (Source::Native, Family::Activate, Parameters::None) if blank => Input::Activate {},
        (Source::Native, Family::Inspect, Parameters::None) if blank => Input::Inspect {},
        (Source::Native, Family::Configure, Parameters::Options(_))
        | (Source::Native, Family::Resource, Parameters::Resource { .. })
        | (Source::Native, Family::Tool, Parameters::Tool(_))
            if blank =>
        {
            return Ok(Preparation::Complete);
        }
        (
            Source::Native,
            Family::Command | Family::Prompt | Family::Delegate,
            Parameters::Text {
                required,
                max_bytes,
            },
        )
        | (
            Source::Skill,
            Family::Skill,
            Parameters::Text {
                required,
                max_bytes,
            },
        ) => {
            if blank && (*required || matches!(selected, Family::Prompt | Family::Delegate)) {
                return Ok(Preparation::Complete);
            }
            if !super::text_ok(arguments, *required, *max_bytes) {
                return Err(InvalidArgument);
            }
            match selected {
                Family::Command => Input::Command {
                    arguments: arguments.into(),
                },
                Family::Skill => Input::Skill {
                    arguments: arguments.into(),
                },
                Family::Prompt => Input::Prompt {
                    text: arguments
                        .to_owned()
                        .try_into()
                        .map_err(|_| InvalidArgument)?,
                },
                Family::Delegate => Input::Delegate {
                    task: arguments
                        .to_owned()
                        .try_into()
                        .map_err(|_| InvalidArgument)?,
                },
                _ => return Err(UnsupportedCapability),
            }
        }
        _ => return Err(InvalidArgument),
    };
    if !def.accepts(&input) {
        return Err(InvalidArgument);
    }
    Ok(Preparation::Ready(input))
}

/// Escape leading slash commands when copying untrusted text into a draft.
pub fn literal_draft(text: &str) -> String {
    let mut draft = text.to_owned();
    let start = text.trim_start_matches(space);
    if start.starts_with('/') {
        draft.insert(text.len() - start.len(), '/');
    }
    draft
}

#[test]
fn suggested_text_round_trips_as_literal_even_with_a_bom() {
    for prefix in ["", "  ", "\u{feff}", " \u{feff}\t"] {
        for line in ["/tree 2", "//tree 2"] {
            let text = format!("{prefix}{line}");
            let draft = literal_draft(&text);
            assert!(matches!(resolve(&draft, &[], None), Route::Literal(s) if s == text));
        }
    }
    assert_eq!(literal_draft("plain"), "plain");
}
