//! Observations describe an edit at one point in time. No inference from the
//! active provider, current bytes, timestamps or an otherwise successful tool.
use super::workspace::valid_path;
use std::collections::BTreeMap;

#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Debug)]
pub(crate) enum Evidence {
    ToolReport,
    External,
    Workspace,
}

impl Evidence {
    pub(crate) fn label(self) -> &'static str {
        match self {
            Self::ToolReport => "toolReport",
            Self::External => "external",
            Self::Workspace => "workspace",
        }
    }

    pub(crate) fn decode(raw: &str) -> Option<Self> {
        [Self::ToolReport, Self::External, Self::Workspace]
            .into_iter()
            .find(|item| item.label() == raw)
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) enum Source {
    ToolReported,
    External,
    Unknown,
}

pub(crate) struct Change {
    pub path: String,
    pub evidence: Vec<Evidence>,
}

impl Change {
    pub(crate) fn source(&self) -> Source {
        match (
            self.evidence.contains(&Evidence::ToolReport),
            self.evidence.contains(&Evidence::External),
        ) {
            (true, false) => Source::ToolReported,
            (false, true) => Source::External,
            _ => Source::Unknown,
        }
    }

    // Coalesce only observations in this event. Independent events and
    // separate bindings retain their own histories even for identical paths.
    pub(crate) fn collect(observations: Vec<(String, Evidence)>) -> Option<Vec<Self>> {
        if observations.len() > 16 {
            return None;
        }
        let mut paths = BTreeMap::<String, Vec<Evidence>>::new();
        let mut total = 0;
        for (path, kind) in observations {
            if !valid_path(&path) {
                return None;
            }
            total += path.len();
            if total > 8192 {
                return None;
            }
            let evidence = paths.entry(path).or_default();
            if !evidence.contains(&kind) {
                evidence.push(kind);
                evidence.sort_unstable();
            }
        }
        Some(
            paths
                .into_iter()
                .map(|(path, evidence)| Self { path, evidence })
                .collect(),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn change_attribution_requires_unambiguous_evidence() {
        for (input, expected) in [
            (vec![Evidence::Workspace], Source::Unknown),
            (
                vec![Evidence::ToolReport, Evidence::Workspace],
                Source::ToolReported,
            ),
            (
                vec![Evidence::Workspace, Evidence::External],
                Source::External,
            ),
            (
                vec![Evidence::External, Evidence::ToolReport],
                Source::Unknown,
            ),
        ] {
            let rows =
                Change::collect(input.iter().map(|kind| ("file".into(), *kind)).collect()).unwrap();
            assert_eq!(rows.len(), 1);
            assert_eq!(rows[0].source(), expected);
        }
        assert!(Change::collect(vec![("../file".into(), Evidence::ToolReport)]).is_none());
        assert!(Change::collect(vec![("file".into(), Evidence::ToolReport); 17]).is_none());
    }
}
