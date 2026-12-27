//! Selected search tools require a native decision for each invocation.
//! Limit file queries to the current project and return filenames only.
use super::{Path, Value};
use crate::domain::{native::safe_label, workspace::valid_path};

pub(super) fn supported(name: &str) -> bool {
    matches!(name, "Glob" | "Grep" | "ListAgents" | "ToolSearch")
}

pub(super) fn preview(name: &str, input: &Value, root: &Path) -> Option<String> {
    let args = input.as_object()?;
    let text = |key: &str| {
        input[key].as_str().filter(|s| {
            !s.is_empty()
                && s.len() <= 512
                && safe_label(s)
                && !s.contains(root.to_string_lossy().as_ref())
        })
    };
    match name {
        "ListAgents" if args.is_empty() => {
            Some("Claude Code · ListAgents · List reachable agents".into())
        }
        "ToolSearch"
            if args
                .keys()
                .all(|k| matches!(k.as_str(), "query" | "max_results")) =>
        {
            let query = text("query")?;
            let count = match args.get("max_results") {
                Some(n) => n.as_u64()?,
                None => 5,
            };
            (1..=32)
                .contains(&count)
                .then(|| format!("Claude Code · ToolSearch · Up to {count} results\n{query}"))
        }
        "Grep" | "Glob" => {
            if args
                .get("path")
                .is_some_and(|v| v.as_str() != Some(".") && v.as_str() != root.to_str())
            {
                return None;
            }
            let pattern = text("pattern")?;
            let mut detail = format!(
                "Claude Code · {name} · Search the current project · File names only\n{pattern}"
            );
            if name == "Glob" {
                if !args
                    .keys()
                    .all(|k| matches!(k.as_str(), "pattern" | "path"))
                    || !glob(pattern)
                {
                    return None;
                }
            } else {
                if !args.keys().all(|k| {
                    matches!(
                        k.as_str(),
                        "pattern" | "path" | "output_mode" | "glob" | "-i"
                    )
                }) || args
                    .get("output_mode")
                    .is_some_and(|m| m != "files_with_matches")
                {
                    return None;
                }
                if args.contains_key("glob") {
                    let filter = text("glob")?;
                    if !glob(filter) {
                        return None;
                    }
                    detail.push_str(&format!("\nGlob · {filter}"));
                }
                if let Some(value) = args.get("-i")
                    && value.as_bool()?
                {
                    detail.push_str("\nIgnore case");
                }
            }
            Some(detail)
        }
        _ => None,
    }
}

fn glob(pattern: &str) -> bool {
    pattern.split('/').all(|part| {
        !part.is_empty()
            && !part.starts_with('.')
            && part
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b"-_.*?".contains(&b))
    })
}

pub(super) fn summary(name: &str, result: &Value) -> Option<String> {
    match name {
        "Glob" | "Grep" => {
            let paths = result["filenames"].as_array()?;
            if result["numFiles"].as_u64()? != paths.len() as u64
                || (name == "Grep" && result["mode"] != "files_with_matches")
            {
                return None;
            }
            let mut text = format!("{name} · Files reported · {}", paths.len());
            if name == "Glob" && result["truncated"].as_bool()?
                || name == "Grep"
                    && result["totalFiles"]
                        .as_u64()
                        .is_some_and(|total| total > paths.len() as u64)
            {
                text.push_str(" · Partial results");
            }
            for path in paths {
                let path = path.as_str()?;
                if valid_path(path)
                    && safe_label(path)
                    && !path.split('/').any(|s| s.starts_with('.'))
                    && text.len() < 8000
                {
                    text.push('\n');
                    text.push_str(path);
                }
            }
            Some(text)
        }
        "ToolSearch" => Some(format!(
            "ToolSearch · {} matches · {} deferred tools",
            result["matches"].as_array()?.len(),
            result["total_deferred_tools"].as_u64()?
        )),
        "ListAgents" => Some(if result["sections"].as_array()?.is_empty() {
            "ListAgents · No reachable agents".into()
        } else {
            format!(
                "ListAgents · {} sections",
                result["sections"].as_array()?.len()
            )
        }),
        _ => None,
    }
}

#[test]
fn claude_search_never_changes_root_or_enables_content_output() {
    use serde_json::json;
    let root = Path::new("project");
    for pattern in [
        "../*",
        "/usr/*",
        "**/.git/*",
        "dir/../*.rs",
        "{a,b}",
        "C:foo",
    ] {
        assert!(preview("Glob", &json!({"pattern":pattern}), root).is_none());
    }
    assert!(preview("Glob", &json!({"pattern":"src/**/*.rs"}), root).is_some());
    assert!(preview("Grep", &json!({"pattern":"fn","path":"."}), root).is_some());
    assert!(
        preview(
            "Grep",
            &json!({"pattern":"fn","output_mode":"content"}),
            root
        )
        .is_none()
    );
    assert!(preview("Grep", &json!({"pattern":"fn","path":"other"}), root).is_none());
    assert!(
        summary(
            "Glob",
            &json!({"filenames":[],"numFiles":1,"truncated":false})
        )
        .is_none()
    );
    let listed = summary(
        "Glob",
        &json!({"filenames":["/private","../hidden","src/main.rs"],"numFiles":3,"truncated":false}),
    )
    .unwrap();
    assert_eq!(listed, "Glob · Files reported · 3\nsrc/main.rs");
}
