//! A review report is model output. Its paths are labels, never filesystem requests.
use super::{Path, Value};
use crate::domain::{native::safe_label, workspace::valid_path};

fn valid_entry(item: &Value, root: &str) -> bool {
    let Some(fields) = item.as_object() else {
        return false;
    };
    ["file", "summary", "failure_scenario"]
        .iter()
        .all(|key| fields.contains_key(*key))
        && fields.iter().all(|(name, value)| {
            if name == "line" {
                return value
                    .as_u64()
                    .is_some_and(|n| (1..=9_007_199_254_740_991).contains(&n));
            }
            let Some(text) = value.as_str() else {
                return false;
            };
            if text.trim().is_empty() || text.contains(root) || !text.lines().all(safe_label) {
                return false;
            }
            match name.as_str() {
                "file" => valid_path(text) && safe_label(text),
                "summary" | "failure_scenario" | "branch" => true,
                "short_summary" => text.chars().count() <= 60,
                "category" => text.chars().count() <= 40,
                "severity" => matches!(text, "important" | "pre_existing" | "nit"),
                "verdict" => matches!(text, "CONFIRMED" | "PLAUSIBLE"),
                "outcome" => matches!(text, "fixed" | "skipped" | "no_change_needed"),
                _ => false,
            }
        })
}

pub(super) fn preview(input: &Value, root: &Path) -> Option<String> {
    let fields = input.as_object()?;
    let findings = input["findings"].as_array()?;
    if !fields
        .keys()
        .all(|k| matches!(k.as_str(), "findings" | "level"))
        || fields.get("level").is_some_and(|v| {
            !v.as_str()
                .is_some_and(|s| crate::domain::native::CLAUDE_EFFORTS.contains(&s))
        })
        || findings.len() > 32
        || !findings
            .iter()
            .all(|f| valid_entry(f, &root.to_string_lossy()))
    {
        return None;
    }
    Some(format!(
        "Claude Code · ReportFindings · Submit this review to the current session\n{input}"
    ))
}

// 2.1.353 echoes the approved report with a count. Match every field before
// showing any part of the report as received.
pub(super) fn summary(input: &Value, result: &Value) -> Option<String> {
    let entries = input["findings"].as_array()?;
    let mut expected = input.clone();
    expected["count"] = entries.len().into();
    if result != &expected {
        return None;
    }
    let mut report = format!("ReportFindings · Findings received · {}", entries.len());
    for item in entries {
        report.push('\n');
        report.push_str(item["file"].as_str()?);
        if let Some(line) = item.get("line") {
            report.push_str(&format!(":{line}"));
        }
        report.push_str(" · ");
        report.push_str(item["summary"].as_str()?);
        report.push('\n');
        report.push_str(item["failure_scenario"].as_str()?);
    }
    Some(report)
}

#[test]
fn claude_findings_require_relative_labels_and_an_exact_receipt() {
    use super::json;
    let root = Path::new("/atlas");
    let input = json!({"level":"low","findings":[{"file":"src/answer.py","line":2,"summary":"Subtracts","failure_scenario":"4 + 2 returns 2"}]});
    assert!(preview(&input, root).unwrap().contains("4 + 2 returns 2"));
    for (key, value) in [
        ("file", json!("../private")),
        ("line", json!(0)),
        ("summary", json!("/atlas/private")),
        ("severity", json!("other")),
        ("summary", json!("\u{202e}text")),
        ("unknown", json!(true)),
    ] {
        let mut changed = input.clone();
        changed["findings"][0][key] = value;
        assert!(preview(&changed, root).is_none());
    }
    let mut result = input.clone();
    result["count"] = json!(1);
    assert!(
        summary(&input, &result)
            .unwrap()
            .contains("src/answer.py:2 · Subtracts")
    );
    for (key, value) in [
        ("level", json!("high")),
        ("count", json!(0)),
        ("findings", json!([])),
        ("extra", json!("secret")),
    ] {
        let mut changed = result.clone();
        changed[key] = value;
        assert!(summary(&input, &changed).is_none());
    }
    result["findings"][0]["line"] = json!(3);
    assert!(summary(&input, &result).is_none());
    assert!(summary(&json!({"findings":[]}), &json!({"count":0,"findings":[]})).is_some());
}
