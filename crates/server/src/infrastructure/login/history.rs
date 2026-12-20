//! Bounded synthetic native list replies. This reader cannot open a file,
//! acquire a writer lease or interact with the process owning a history.
use crate::application::login::{Failure, projects::ProjectResult};
use crate::domain::{
    authorization::ProjectId,
    history::{Metadata, Namespace},
    profiles::{Catalog, Fixture},
};
use serde::Deserialize;

const INDEXES: [(Namespace, &str); 2] = [
    (
        Namespace {
            alias: "fixture-a",
            granted: &["shared", "busy"],
        },
        r#"[
            {"id":"shared","format":1,"running":false,"title":"private-title","body":"private-body"},
            {"id":"busy","format":1,"running":true,"pid":42},
            {"id":"unknown","format":1,"running":false}
        ]"#,
    ),
    (
        Namespace {
            alias: "fixture-b",
            granted: &["shared", "unknown"],
        },
        r#"[
            {"id":"shared","format":2,"running":false,"path":"private-path"},
            {"id":"unknown","format":1,"account":"private-account"},
            {"id":"busy","format":1,"running":false}
        ]"#,
    ),
];

#[derive(Deserialize)]
struct Header<'a> {
    id: &'a str,
    format: u32,
    running: Option<bool>,
}

fn read(project: ProjectId, scope: &Namespace, data: &str) -> ProjectResult<Vec<Metadata>> {
    if data.len() > 16384 {
        return Err(Failure::InvalidState.into());
    }
    let rows: Vec<Header<'_>> =
        serde_json::from_str(data).map_err(|e| Failure::Storage(Box::new(e)))?;
    let mut ids = std::collections::HashSet::new();
    let mut items = Vec::new();
    for row in rows {
        if let Some(item) = scope.metadata(project, row.id, row.format == 1, row.running) {
            if !ids.insert(row.id) {
                return Err(Failure::InvalidState.into());
            }
            items.push(item);
        }
    }
    Ok(items)
}

pub(super) fn list(project: ProjectId, catalog: &Catalog) -> ProjectResult<Vec<Metadata>> {
    let mut items = Vec::new();
    if catalog.fixture.is_some_and(Fixture::has_history) {
        for (scope, data) in &INDEXES {
            items.extend(read(project, scope, data)?);
        }
    }
    // Only the known, supported source changes occupancy in these scenarios.
    for item in &mut items {
        use crate::domain::history::State;
        if item.state == State::Available {
            match catalog.fixture {
                Some(Fixture::BusyHistory) => item.state = State::External,
                Some(Fixture::UnverifiedHistory) => item.state = State::Unverified,
                _ => {}
            }
        }
    }
    Ok(items)
}

pub(super) fn content_source(
    project: ProjectId,
    selector: &str,
    native: &str,
) -> Option<&'static str> {
    let scope = &INDEXES[0].0;
    let expected = scope.metadata(project, native, true, Some(false))?;
    (selector == expected.id).then_some(scope.alias)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::domain::history::State;

    #[test]
    fn grants_are_exact_even_with_repeated_native_ids() {
        let project = ProjectId::from(1);
        let (a, first) = &INDEXES[0];
        let (b, second) = &INDEXES[1];
        let left = read(project, a, first).unwrap();
        let right = read(project, b, second).unwrap();
        assert_eq!((left.len(), right.len()), (2, 2));
        assert_ne!(left[0].id, right[0].id);
        assert!(left[0].state == State::Available && left[1].state == State::External);
        assert!(right[0].state == State::Unsupported && right[1].state == State::Unverified);
        assert!(a.metadata(project, "unknown", true, Some(false)).is_none());
        assert!(b.metadata(project, "busy", true, Some(false)).is_none());
    }

    #[test]
    fn fail_closed_on_ambiguous_or_oversized_list() {
        let scope = &INDEXES[0].0;
        for data in [
            r#"[{"id":"shared","format":1},{"id":"shared","format":2}]"#,
            r#"[{"id":"shared","id":"busy","format":1}]"#,
            r#"[{"id":"shared","running":"private-marker","format":1}]"#,
            &" ".repeat(16385),
        ] {
            let Err(error) = read(ProjectId::from(1), scope, data) else {
                panic!("accepted invalid history list");
            };
            assert!(!format!("{error:?} {error}").contains("private-marker"));
        }
    }
}
