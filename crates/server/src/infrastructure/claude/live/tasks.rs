//! Local native task list, scoped to the original Claude session. No team,
//! owner or scheduling controls are inferred from a local task request.
use super::{Path, Value};
use crate::domain::native::safe_label;

pub(super) fn supported(name: &str) -> bool {
    matches!(name, "TaskCreate" | "TaskGet" | "TaskList" | "TaskUpdate")
}

fn id(v: &Value) -> Option<&str> {
    v.as_str()
        .filter(|s| !s.is_empty() && s.len() <= 16 && s.bytes().all(|b| b.is_ascii_digit()))
}
fn status(v: &Value) -> Option<&str> {
    v.as_str()
        .filter(|s| matches!(*s, "pending" | "in_progress" | "completed"))
}
fn label(v: &Value) -> Option<&str> {
    v.as_str()
        .filter(|s| !s.trim().is_empty() && s.len() <= 4096 && s.lines().all(safe_label))
}

pub(super) fn preview(name: &str, input: &Value, root: &Path) -> Option<String> {
    let args = input.as_object()?;
    match name {
        "TaskList" if args.is_empty() => (),
        "TaskGet" if args.len() == 1 => {
            id(&input["taskId"])?;
        }
        "TaskUpdate" if args.len() == 2 => {
            id(&input["taskId"])?;
            status(&input["status"])?;
        }
        "TaskCreate"
            if args
                .keys()
                .all(|k| matches!(k.as_str(), "subject" | "description" | "activeForm")) =>
        {
            label(&input["subject"])?;
            label(&input["description"])?;
            if let Some(active) = args.get("activeForm") {
                label(active)?;
            }
        }
        _ => return None,
    }
    let body = input.to_string();
    (!body.contains(root.to_string_lossy().as_ref()) && safe_label(&body))
        .then(|| format!("Claude Code · {name} · Native session task list\n{body}"))
}

fn entry(task: &Value) -> Option<String> {
    Some(format!(
        "#{} · {} · {}",
        id(&task["id"])?,
        status(&task["status"])?,
        label(&task["subject"])?
    ))
}

pub(super) fn summary(name: &str, input: &Value, result: &Value) -> Option<String> {
    let task = &result["task"];
    match name {
        "TaskList" => {
            let tasks = result["tasks"].as_array()?;
            let mut text = format!("TaskList · Tasks · {}", tasks.len());
            for task in tasks.iter().take(64) {
                text.push('\n');
                text.push_str(&entry(task)?);
            }
            if tasks.len() > 64 {
                text.push_str("\n[output truncated]");
            }
            Some(text)
        }
        "TaskGet" if task.is_null() => {
            Some(format!("TaskGet · #{} not found", id(&input["taskId"])?))
        }
        "TaskGet" if task["id"] == input["taskId"] => Some(format!(
            "TaskGet · {}\n{}",
            entry(task)?,
            label(&task["description"])?
        )),
        "TaskCreate"
            if task["subject"] == input["subject"]
                && task["description"] == input["description"] =>
        {
            Some(format!(
                "TaskCreate · #{} · {}",
                id(&task["id"])?,
                label(&task["subject"])?
            ))
        }
        "TaskUpdate"
            if result["success"] == true
                && result["taskId"] == input["taskId"]
                && result["statusChange"]["to"] == input["status"]
                && result["updatedFields"] == serde_json::json!(["status"]) =>
        {
            Some(format!(
                "TaskUpdate · #{} · {} → {}",
                id(&input["taskId"])?,
                status(&result["statusChange"]["from"])?,
                status(&input["status"])?
            ))
        }
        _ => None,
    }
}

#[test]
fn claude_tasks_reject_other_owners_and_unverified_transitions() {
    use serde_json::json;
    let root = Path::new("/repo");
    let update = json!({"taskId":"1","status":"completed"});
    assert!(preview("TaskUpdate", &update, root).is_some());
    for extra in ["owner", "metadata", "addBlocks"] {
        let mut changed = update.clone();
        changed[extra] = "other".into();
        assert!(preview("TaskUpdate", &changed, root).is_none());
    }
    let mut result = json!({"success":true,"taskId":"1","updatedFields":["status"],"statusChange":{"from":"pending","to":"completed"}});
    assert!(summary("TaskUpdate", &update, &result).is_some());
    result["taskId"] = "2".into();
    assert!(summary("TaskUpdate", &update, &result).is_none());
}
