//! Single-use permission or question bound to the originating native call.
use super::{ClaudePermission, Duration, Error, Event, Path, Result, Value, files::File, json};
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
                super::checks::read(move || file.recheck(&reader)).await?;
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

fn web_fetch(input: &Value, page: &str, root: &Path) -> Option<String> {
    let prompt = label(&input["prompt"])?;
    if input.as_object()?.len() != 2
        || input["url"] != page
        || !yiwocode_protocol::native::turn::fetch_page(page)
        || prompt.len() > 1024
        || prompt.contains(|c| matches!(c, '\u{2028}' | '\u{2029}' | '\u{206a}'..='\u{206f}'))
        || prompt.contains(root.to_string_lossy().as_ref())
    {
        return None;
    }
    Some(format!(
        "Claude Code · WebFetch · Public page\n{page}\nQuestion: {prompt}\nThe host may contact this site and Claude's URL check service. Page content goes to the model and may trigger another model call."
    ))
}

#[test]
fn claude_fetch_binds_one_page_and_one_visible_question() {
    let page = "https://example.com/";
    let root = Path::new("/project");
    let ask = json!({"url":page,"prompt":"Page title"});
    let text = web_fetch(&ask, page, root).unwrap();
    assert!(text.contains(page) && text.contains("Page title"));
    assert!(web_fetch(&ask, "https://other.org/", root).is_none());
    for (key, v) in [
        ("url", json!("https://example.com/?a=1")),
        ("prompt", json!("private /project")),
        ("prompt", json!("a\nb")),
        ("prompt", json!("a\u{2028}b")),
        ("prompt", json!("a\u{2029}b")),
        ("prompt", json!("a\u{206a}b")),
        ("prompt", json!("a\u{206b}b")),
        ("prompt", json!("a\u{206c}b")),
        ("prompt", json!("a\u{206d}b")),
        ("prompt", json!("a\u{206e}b")),
        ("prompt", json!("a\u{206f}b")),
        ("offset", json!(0)),
        ("headers", json!({})),
    ] {
        let mut extra = ask.clone();
        extra[key] = v;
        assert!(web_fetch(&extra, page, root).is_none());
    }
}

fn workflow(input: &Value) -> Option<String> {
    let args = input.as_object()?;
    let description = label(args.get("description")?)?;
    let script = args.get("script")?.as_str()?;
    if args.len() != 2
        || script.trim().is_empty()
        || !script.split('\n').all(safe_label)
        || [description, script]
            .iter()
            .any(|s| s.contains(['\u{2028}', '\u{2029}']))
    {
        return None;
    }
    Some(format!(
        "Claude Code · Local workflow\nRun this script on the host. The project is read-only. The script may access native settings, use the network and start additional model calls. Stop interrupts the turn.\nDescription · {description}\nScript\n{script}"
    ))
}

#[test]
fn claude_workflow_requires_an_exact_reviewable_script() {
    let input = json!({"script":"return 2 + 2","description":"Compute a sum"});
    assert!(workflow(&input).unwrap().ends_with("return 2 + 2"));
    for (k, v) in [
        ("script", " "),
        ("script", "a\u{202e}b"),
        ("description", "a\nb"),
        ("path", "other.js"),
    ] {
        let mut bad = input.clone();
        bad[k] = json!(v);
        assert!(workflow(&bad).is_none());
    }
}

fn monitor(input: &Value) -> Option<String> {
    // Only the command variant is reviewable. No socket or persistent watch.
    let args = input.as_object()?;
    let deadline = args.get("timeout_ms")?.as_u64()?;
    let text = args.get("command")?.as_str()?;
    let description = label(args.get("description")?)?;
    if args.len() != 3
        || !(1000..=300000).contains(&deadline)
        || text.trim().is_empty()
        || !text.split('\n').all(safe_label)
    {
        return None;
    }
    Some(format!(
        "Claude Code · Monitor · {description}\nRun as the host account for up to {deadline} ms. May access files outside this workspace and the network. Output can trigger more model calls. Stop ends this turn.\n{text}"
    ))
}

fn command(input: &Value, background: bool) -> Option<String> {
    if input.as_object()?.keys().any(|k| {
        !matches!(
            k.as_str(),
            "command"
                | "description"
                | "timeout"
                | "run_in_background"
                | "dangerouslyDisableSandbox"
        )
    }) || input
        .get("run_in_background")
        .map_or(background, |v| v != background)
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
    if background {
        detail.insert_str(0,"Background command. Claude may call the model again when it ends. Stop interrupts the entire turn.\n");
    }
    Some(detail)
}

fn delegation(input: &Value, root: &Path) -> Option<String> {
    if input["subagent_type"] != "general-purpose"
        || input.get("run_in_background").is_some_and(|v| v != true)
        || input.as_object()?.keys().any(|k| {
            !matches!(
                k.as_str(),
                "subagent_type" | "description" | "prompt" | "run_in_background"
            )
        })
    {
        return None;
    }
    let description = label(&input["description"])?;
    let prompt = input["prompt"].as_str()?;
    let safe = |value: &str| {
        !value.contains(root.to_str().unwrap_or_default())
            && !value.contains(['\r', '\t'])
            && value.lines().all(safe_label)
    };
    if description.len() > 256
        || !safe(description)
        || !safe(prompt)
        || prompt.trim().is_empty()
        || prompt.len() > 4000
    {
        return None;
    }
    Some(format!(
        "Claude Code · general-purpose · One background subagent on this host. Additional model calls. Stop interrupts the turn.\nDescription · {description}\nPrompt\n{prompt}"
    ))
}

pub(super) fn recipient(choice: Option<&super::Choice>) -> &'static str {
    if matches!(choice, Some(super::Choice::McpCall(_))) {
        "Direct call. The result returns to this session without a model request."
    } else {
        "Tool results are sent to this model."
    }
}

#[test]
fn claude_mcp_review_identifies_the_result_recipient() {
    use super::Choice;
    let item = yiwocode_protocol::native::listing::McpTool {
        name: "mcp__demo__pick".into(),
        generation: "a".repeat(64),
        resource: None,
    };
    assert!(recipient(Some(&Choice::McpCall(item.clone()))).contains("without a model request"));
    assert!(recipient(Some(&Choice::McpTool(item))).contains("sent to this model"));
}

pub(super) fn inspect(
    id: ClaudePermission,
    key: u64,
    reader: Workspace,
    workspace: &Path,
    name: String,
    input: Value,
    (choice, planning, cron): (Option<&super::Choice>, bool, &super::cron::State),
) -> Inspection {
    let page = match choice {
        Some(super::Choice::WebFetch(p)) => Some(p.clone()),
        _ => None,
    };
    let scripted = choice.is_some_and(super::Choice::workflow);
    let watch = matches!(choice, Some(super::Choice::MonitorShell(true)));
    let background = matches!(
        choice,
        Some(super::Choice::BackgroundShell(true) | super::Choice::Delegate(_))
    );
    let destination = recipient(choice);
    let timer = choice
        .is_some_and(super::Choice::cron)
        .then(|| cron.preview(&name, &input, workspace));
    let timer_selected = timer.is_some();
    let guide = matches!(choice, Some(super::Choice::ProjectGuide(true)));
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
        let preview = if let Some(preview) = timer {
            preview
        } else if ticket.name.starts_with("mcp__") {
            let body = input.to_string();
            (input.is_object()
                && safe_label(&body)
                && !body.contains(root.to_string_lossy().as_ref()))
            .then(|| {
                format!(
                    "Claude Code · {} · Host MCP service. May affect external systems.\n{body}",
                    ticket.name
                )
            })
        } else if ticket.name == "WebFetch" {
            page.as_ref().and_then(|p| web_fetch(&input, p, &root))
        } else if ticket.name == "ScheduleWakeup" {
            super::wake::preview(&input, &root, key)
        } else if ticket.name == "ReportFindings" {
            super::findings::preview(&input, &root)
        } else if super::planning::supported(&ticket.name) {
            super::planning::preview(&ticket.name, &input, planning)
        } else if super::tasks::supported(&ticket.name) {
            super::tasks::preview(&ticket.name, &input, &root)
        } else if super::search::supported(&ticket.name) {
            super::search::preview(&ticket.name, &input, &root)
        } else if ticket.name == "Agent" && background {
            delegation(&input, &root)
        } else if ticket.name == "Workflow" && scripted {
            workflow(&input)
        } else if ticket.name == "Monitor" && watch {
            monitor(&input)
        } else if ticket.name == "Bash" {
            command(&input, background)
        } else {
            let source = input.clone();
            let name = ticket.name.clone();
            super::checks::read(move || Ok(File::prepare(&reader, &root, &name, &source)))
                .await?
                .filter(|(file, _)| !guide || ticket.name == "Read" || file.path == "CLAUDE.md")
                .map(|(file, detail)| {
                    ticket.file = Some(Arc::new(file));
                    detail
                })
        };
        let detail = if let Some(preview) = preview.filter(|s| s.len() <= 16000) {
            ticket.input = Some(input);
            format!("{preview}\n{destination}")
        } else if ticket.name == "WebSearch" {
            "Claude Code · WebSearch · Deny this request. Ask for one visible public query without extra options.".into()
        } else if ticket.name == "WebFetch" {
            "Claude Code · WebFetch · Deny this request. Ask for the exact registered URL with a short, single-line question and no extra options.".into()
        } else if ticket.name == "NotebookEdit" {
            "Claude Code · NotebookEdit · Cannot verify this edit. Deny it. Check the workspace path and unique cell IDs. Try a smaller notebook with safe text. Each escaped file copy must fit within 48 KiB.".to_owned()
        } else if timer_selected {
            "Claude Code · Deny this request. Use one UTC reminder within 8 minutes (minute hour * * *, recurring=false, durable=false), a plain message and only this turn's timer ID.".to_owned()
        } else {
            format!(
                "Claude Code · {} · Cannot verify this operation in the selected workspace. Deny the request.",
                ticket.name
            )
        };
        let allow = ticket.input.is_some();
        Ok((
            ticket,
            Event::Approval {
                optional: None,
                key,
                detail,
                allow,
            },
        ))
    })
}

#[test]
fn native_decisions_do_not_expand_authority() {
    let root = Path::new("testroot");
    let sample =
        json!({"description":"Review","prompt":"Test task","subagent_type":"general-purpose"});
    assert!(delegation(&sample, root).unwrap().contains("Test task"));
    for (k, v) in [
        ("mode", json!("other")),
        ("isolation", json!("other")),
        ("subagent_type", json!("other")),
        ("prompt", json!("testroot/private")),
        ("model", json!("other")),
        ("run_in_background", json!(false)),
    ] {
        let mut wrong = sample.clone();
        wrong[k] = v;
        assert!(delegation(&wrong, root).is_none());
    }
    assert!(command(&json!({"command":"python3 check.py"}), false).is_some());
    assert!(command(&json!({"command":"sleep 2","run_in_background":true}), true).is_some());
    assert!(command(&json!({"command":"test"}), true).is_none());
    assert!(
        command(
            &json!({"command":"test","run_in_background":true,"dangerouslyDisableSandbox":true}),
            true
        )
        .is_none()
    );
    for option in ["run_in_background", "dangerouslyDisableSandbox", "unknown"] {
        assert!(command(&json!({"command":"test",(option):true}), false).is_none());
    }
    let q = json!({"header":"Test","question":"Mode?","multiSelect":false,"options":[{"label":"Fast","description":"Unit tests"}]});
    assert_eq!(questions(&json!({"questions":[q]})).unwrap().1, 1);
    assert!(questions(&json!({"questions":[q,q]})).is_none());
}

#[test]
fn claude_monitor_limits_host_command_and_timeout() {
    let valid = json!({"description":"test line","command":"printf hello","timeout_ms":10000});
    let preview = monitor(&valid).unwrap();
    assert!(preview.contains("printf hello") && preview.contains("10000"));
    for (key, value) in [
        ("command", json!(" ")),
        ("command", json!("hide\rtext")),
        ("timeout_ms", json!(999)),
        ("timeout_ms", json!(300001)),
        ("timeout_ms", json!(1.25)),
        ("description", json!("bad\nname")),
        ("ws", json!({"url":"wss://example.invalid"})),
        ("persistent", json!(true)),
    ] {
        let mut bad = valid.clone();
        bad[key] = value;
        assert!(monitor(&bad).is_none());
    }
}
