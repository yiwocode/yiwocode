//! Single-use permission or question bound to the originating native call.
use super::{
    ClaudePermission, Duration, Error, Event, Path, Result, Value, files::File, json, timeout,
};
use crate::{
    domain::native::safe_label,
    infrastructure::{coding::valid_answers, roots::inputs::Workspace},
};
use std::{future::Future, pin::Pin, sync::Arc, time::Instant};

pub(super) struct Ticket {
    pub id: ClaudePermission,
    pub key: u64,
    pub name: String,
    pub input: Option<Value>,
    pub file: Option<Arc<File>>,
    questions: Option<(u8, Instant)>,
}
pub(super) type Inspection = Pin<Box<dyn Future<Output = Result<(Ticket, Event)>> + Send + Sync>>;

impl Ticket {
    pub(super) fn answer(&self, value: &str) -> Result<Value> {
        let (count, expires) = self.questions.ok_or(Error::Identity)?;
        if expires <= Instant::now() || !valid_answers(value, count) {
            return Err(Error::Identity);
        }
        let mut input = self.input.clone().ok_or(Error::Identity)?;
        let questions = input["questions"].as_array().ok_or(Error::Identity)?;
        let mut answers = json!({});
        for (q, answer) in questions.iter().zip(value.lines()) {
            answers[q["question"].as_str().ok_or(Error::Identity)?] = json!(answer);
        }
        input["answers"] = answers;
        Ok(input)
    }

    pub(super) fn check(
        &self,
        reader: Workspace,
    ) -> impl Future<Output = Result<()>> + Send + Sync + use<> {
        let valid = self.questions.is_none() && self.input.is_some();
        let file = self.file.clone();
        async move {
            if !valid {
                return Err(Error::Identity);
            }
            if let Some(file) = file {
                timeout(
                    Duration::from_secs(1),
                    tokio::task::spawn_blocking(move || file.recheck(&reader)),
                )
                .await???;
            }
            Ok(())
        }
    }
}

fn label(v: &Value) -> Option<&str> {
    v.as_str().filter(|s| !s.trim().is_empty() && safe_label(s))
}

fn questions(input: &Value) -> Option<(String, u8)> {
    let qs = input["questions"].as_array()?;
    if !(1..=8).contains(&qs.len()) || input.get("answers").is_some() {
        return None;
    }
    let mut detail = "Claude Code · One answer per line. Do not enter secrets.".to_owned();
    let mut seen = std::collections::HashSet::new();
    for (index, q) in qs.iter().enumerate() {
        let text = label(&q["question"])?;
        if !seen.insert(text) || q.get("isSecret").is_some_and(|v| v != false) {
            return None;
        }
        let header = label(&q["header"])?;
        detail.push_str(&format!("\n{}. {header} · {text}", index + 1));
        if q["multiSelect"].as_bool()? {
            detail.push_str(" (multiple choices, comma separated)")
        }
        let options = q["options"].as_array()?;
        if options.is_empty() {
            return None;
        }
        for option in options {
            detail.push_str(&format!(
                "\n  • {} — {}",
                label(&option["label"])?,
                label(&option["description"])?
            ));
        }
    }
    (detail.len() <= 16384).then_some((detail, qs.len() as u8))
}

fn command(input: &Value) -> Option<String> {
    if input.as_object()?.keys().any(|k| {
        !matches!(
            k.as_str(),
            "command"
                | "description"
                | "timeout"
                | "run_in_background"
                | "dangerouslyDisableSandbox"
        )
    }) || input.get("run_in_background").is_some_and(|v| v != false)
        || input
            .get("dangerouslyDisableSandbox")
            .is_some_and(|v| v != false)
    {
        return None;
    }
    let command = input["command"].as_str()?;
    if command.trim().is_empty() || !command.split('\n').all(safe_label) {
        return None;
    }
    let mut detail = format!(
        "Claude Code · Bash · Run as the host account. May access files outside this workspace and the network.\n{command}"
    );
    if let Some(t) = input.get("timeout") {
        detail.push_str(&format!("\nTimeout {} ms", t.as_u64()?));
    }
    Some(detail)
}

pub(super) fn inspect(
    id: ClaudePermission,
    key: u64,
    reader: Workspace,
    workspace: &Path,
    name: String,
    input: Value,
) -> Inspection {
    let root = workspace.to_owned();
    Box::pin(async move {
        let mut ticket = Ticket {
            id,
            key,
            name,
            input: None,
            file: None,
            questions: None,
        };
        if ticket.name == "AskUserQuestion" {
            let Some((detail, count)) = questions(&input) else {
                return Ok((ticket, Event::UnsupportedQuestion));
            };
            let timeout = Duration::from_secs(600);
            ticket.input = Some(input);
            ticket.questions = Some((count, Instant::now() + timeout));
            return Ok((
                ticket,
                Event::Question {
                    format: None,
                    key,
                    detail,
                    count,
                    timeout,
                },
            ));
        }
        let preview = if ticket.name == "Bash" {
            command(&input)
        } else {
            let source = input.clone();
            let name = ticket.name.clone();
            timeout(
                Duration::from_secs(1),
                tokio::task::spawn_blocking(move || File::prepare(&reader, &root, &name, &source)),
            )
            .await??
            .map(|(file, detail)| {
                ticket.file = Some(Arc::new(file));
                detail
            })
        };
        let detail = if let Some(preview) = preview.filter(|s| s.len() <= 16000) {
            ticket.input = Some(input);
            format!("{preview}\nTool results are sent to this model.")
        } else {
            format!(
                "Claude Code · {} · Cannot verify this operation in the selected workspace. Deny the request.",
                ticket.name
            )
        };
        let allow = ticket.input.is_some();
        Ok((ticket, Event::Approval { key, detail, allow }))
    })
}

#[test]
fn native_decisions_do_not_expand_authority() {
    assert!(command(&json!({"command":"python3 check.py"})).is_some());
    for option in ["run_in_background", "dangerouslyDisableSandbox", "unknown"] {
        assert!(command(&json!({"command":"test",(option):true})).is_none());
    }
    let q = json!({"header":"Test","question":"Mode?","multiSelect":false,"options":[{"label":"Fast","description":"Unit tests"}]});
    assert_eq!(questions(&json!({"questions":[q]})).unwrap().1, 1);
    assert!(questions(&json!({"questions":[q,q]})).is_none());
}
