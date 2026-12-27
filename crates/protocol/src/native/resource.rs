//! A named host resource in the current native command catalog.
//! A selection is never a filesystem path or executable command.
use serde::{Deserialize, Serialize};

/// Which host content the recipient should receive.
#[derive(Clone, Copy, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum Kind {
    /// Expand arguments with the native prompt template.
    Template,
    /// Include a specific skill with a task.
    Skill,
}

/// Public identity. Contents and absolute paths stay out of discovery.
#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct Resource {
    /// Expansion mode.
    pub kind: Kind,
    /// Host-enrolled name, scoped by kind.
    pub name: String,
    /// SHA-256 of the pinned native input, rechecked before dispatch.
    pub revision: String,
}

impl Resource {
    /// Canonical slash spelling, without arguments.
    pub fn command(&self) -> String {
        let kind = match self.kind {
            Kind::Template => "template",
            Kind::Skill => "skill",
        };
        format!("/{kind} {}", self.name)
    }

    /// Match a complete selection and leave all argument bytes intact.
    pub fn matches(&self, text: &str) -> bool {
        self.valid()
            && text
                .strip_prefix(&self.command())
                .is_some_and(|s| s.is_empty() || s.starts_with(' '))
    }

    /// Bound and reject path syntax, invisible names and invalid seals.
    pub fn valid(&self) -> bool {
        self.name.len() <= 64
            && self
                .name
                .as_bytes()
                .first()
                .is_some_and(u8::is_ascii_alphanumeric)
            && self
                .name
                .bytes()
                .all(|c| c.is_ascii_alphanumeric() || b"._-".contains(&c))
            && self.revision.len() == 64
            && self
                .revision
                .bytes()
                .all(|c| c.is_ascii_hexdigit() && !c.is_ascii_uppercase())
    }

    /// A name must resolve to exactly one revision within its kind.
    pub fn catalog(entries: &[Self]) -> bool {
        entries.len() <= 128
            && entries.iter().enumerate().all(|(i, e)| {
                e.valid()
                    && !entries[..i]
                        .iter()
                        .any(|p| p.kind == e.kind && p.name == e.name)
            })
    }
}

#[test]
fn resources_are_scoped_and_preserve_the_argument_tail() {
    let template = Resource {
        kind: Kind::Template,
        name: "atlas".into(),
        revision: "1".repeat(64),
    };
    let skill = Resource {
        kind: Kind::Skill,
        ..template.clone()
    };
    assert!(Resource::catalog(&[template.clone(), skill.clone()]));
    assert!(!Resource::catalog(&[skill.clone(), skill.clone()]));
    assert!(template.matches("/template atlas \"a b\"  蓝\nmore"));
    assert!(!template.matches("/template atlas2"));
    assert!(!template.matches("/skill atlas"));
    assert!(
        !Resource {
            name: "../file".into(),
            ..skill
        }
        .valid()
    );
}
