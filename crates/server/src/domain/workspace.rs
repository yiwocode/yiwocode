//! Portable relative names for registered roots and workspace operations.
//! Syntax checks confer no authority over the object currently at a path.

pub(crate) fn valid_path(path: &str) -> bool {
    valid_root(path)
        && path.split('/').all(|part| {
            let stem = part
                .split('.')
                .next()
                .unwrap_or_default()
                .trim_end()
                .to_ascii_uppercase();
            !matches!(
                stem.as_str(),
                "NUL" | "CON" | "PRN" | "AUX" | "CONIN$" | "CONOUT$"
            ) && !["COM", "LPT"].iter().any(|prefix| {
                stem.strip_prefix(prefix).is_some_and(|s| {
                    matches!(
                        s,
                        "1" | "2" | "3" | "4" | "5" | "6" | "7" | "8" | "9" | "¹" | "²" | "³"
                    )
                })
            }) && !part.contains(['*', '?', '"', '<', '>', '|'])
                && !part
                    .chars()
                    .any(|c| matches!(c,'\u{202a}'..='\u{202e}'|'\u{2066}'..='\u{2069}'))
        })
}

fn valid_root(root: &str) -> bool {
    root.len() <= 4096
        && root.split('/').count() <= 64
        && root.split('/').all(|part| {
            !part.is_empty()
                && !part.ends_with(['.', ' '])
                && !part.contains(['\\', ':'])
                && !part.chars().any(char::is_control)
        })
}

/// Local branch only. Never accept a revision expression or option.
pub(crate) fn valid_branch(branch: &str, oid: &str) -> bool {
    oid.len() == 40
        && oid
            .bytes()
            .all(|c| c.is_ascii_digit() || matches!(c, b'a'..=b'f'))
        && branch_name(branch)
}

pub(crate) fn branch_name(branch: &str) -> bool {
    branch.len() <= 128
        && valid_path(branch)
        && !branch.starts_with('-')
        && branch != "HEAD"
        && !branch.contains("..")
        && branch
            .split('/')
            .all(|part| !part.starts_with('.') && !part.ends_with(".lock"))
        && branch
            .bytes()
            .all(|c| c.is_ascii_alphanumeric() || b"._/-".contains(&c))
}
