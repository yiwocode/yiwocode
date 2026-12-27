//! Reset a new fork only. The source is never opened for an in-place reset.
//! Claude's conversation UUID and its resumable session UUID are distinct.
use super::{Error, Fork, Purpose, Result, Value, control, json, process, supervisor};
use std::{path::Path, time::Duration};
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt, BufReader},
    sync::Semaphore,
    time::timeout,
};
use yiwocode_protocol::native::listing::Lookup;

pub(crate) struct Clear {
    child: Option<supervisor::Owned>,
    branch: String,
    parent: String,
    message: String,
}

impl Clear {
    pub(crate) async fn prepare(
        source: &Fork,
        root: &Path,
        model: &str,
        effort: &str,
    ) -> Result<Self> {
        static SLOTS: Semaphore = Semaphore::const_new(2);
        timeout(Duration::from_secs(8), async {
            if process::model()? != Some(model) {
                return Err(Error::Identity);
            }
            let branch = process::binding()?;
            let session = process::session(&branch)?;
            let (mut cmd, permit) = process::verified(&SLOTS).await?;
            // Same command-enabled, empty tool set as compaction.
            process::configure(&mut cmd, Purpose::Compact, model, false, None);
            source.apply(&mut cmd)?;
            cmd.current_dir(root).args(["--session-id", session]);
            if effort != "default" {
                cmd.args(["--effort", effort]);
            }
            let mut child = supervisor::Owned::launch(cmd, permit).await?;
            let (_, info) = control::inspect(
                &mut child,
                model,
                effort,
                Some(true),
                Lookup::Basic,
                None,
                control::Mode {
                    session: Some(session),
                    prior: None,
                    compact: false,
                    host: None,
                },
            )
            .await?;
            if !info.is_some_and(|v| {
                v.mcp_servers == 0 && v.session_actions.iter().any(|op| op == "clear")
            }) {
                return Err(Error::Identity);
            }
            Ok(Self {
                child: Some(child),
                branch,
                parent: source.binding.clone(),
                message: process::session(&process::binding()?)?.into(),
            })
        })
        .await?
    }

    // Called only after the durable open attempt and source authorization check.
    pub(crate) async fn send(&mut self) -> Result<()> {
        let session = process::session(&self.branch)?;
        let mut record=json!({"type":"user","session_id":session,"uuid":self.message,"parent_tool_use_id":null,"message":{"role":"user","content":"/clear"}}).to_string();
        record.push('\n');
        let mut input = self
            .child
            .as_mut()
            .and_then(|child| child.input.take())
            .ok_or(Error::Identity)?;
        timeout(Duration::from_secs(2), input.write_all(record.as_bytes())).await??;
        Ok(())
    }

    pub(crate) async fn observe(
        &mut self,
        root: &Path,
        model: &str,
        effort: &str,
    ) -> Result<String> {
        timeout(Duration::from_secs(10), async {
            let child = self.child.take().ok_or(Error::Identity)?;
            let mut output = BufReader::new(child.output);
            let mut frames = Vec::with_capacity(7);
            for _ in 0..7 {
                frames.push(control::receive(&mut output).await?);
            }
            if output.read(&mut [0; 1]).await? != 0 {
                return Err(Error::Identity);
            }
            drop(child.guard.wait().await?);
            let fresh = receipt(
                &frames,
                process::session(&self.parent)?,
                process::session(&self.branch)?,
                &self.message,
                model,
                root,
            )?;
            let (host, _) = self.branch.split_once('/').ok_or(Error::Identity)?;
            let id = format!("{host}/{fresh}");
            let (_, details) = process::probe_session(
                root.to_owned(),
                id.clone(),
                effort.into(),
                true,
                None,
                Lookup::Basic,
                None,
            )
            .await;
            if !details.is_some_and(|info| info.resumed && !info.fork_pending) {
                return Err(Error::Identity);
            }
            Ok(id)
        })
        .await?
    }
}

fn receipt<'a>(
    frames: &'a [Value],
    parent: &str,
    branch: &str,
    message: &str,
    model: &str,
    root: &Path,
) -> Result<&'a str> {
    let [queued, started, reset, tasks, init, result, done] = frames else {
        return Err(Error::Identity);
    };
    let lifecycle = |v: &Value, state: &str| {
        v["type"] == "command_lifecycle" && v["command_uuid"] == message && v["state"] == state
    };
    let uuid = |s: &str| super::super::uuid(s) && !s.bytes().any(|b| b.is_ascii_uppercase());
    let fresh = init["session_id"].as_str().ok_or(Error::Identity)?;
    let conversation = reset["new_conversation_id"]
        .as_str()
        .ok_or(Error::Identity)?;
    if !uuid(fresh)
        || !uuid(conversation)
        || [parent, branch, message, conversation].contains(&fresh)
        || !frames.iter().enumerate().all(|(i, v)| {
            v["session_id"] == if i < 4 { branch } else { fresh }
                && v["uuid"].as_str().is_some_and(uuid)
                && !frames[..i].iter().any(|prior| prior["uuid"] == v["uuid"])
        })
        || !lifecycle(queued, "queued")
        || !lifecycle(started, "started")
        || !lifecycle(done, "completed")
        || reset["type"] != "conversation_reset"
        || reset["trigger"] != "clear"
        || reset["user_message_uuid"] != message
        || tasks["type"] != "system"
        || tasks["subtype"] != "background_tasks_changed"
        || tasks["tasks"] != json!([])
        || init["type"] != "system"
        || init["subtype"] != "init"
        || init["tools"] != json!([])
        || init["mcp_servers"] != json!([])
        || init["claude_code_version"] != process::VERSION
        || init["model"] != model
        || init["permissionMode"] != "default"
        || init["cwd"].as_str().map(Path::new) != Some(root)
        || result["type"] != "result"
        || result["subtype"] != "success"
        || result["is_error"] != false
        || result["result"] != ""
        || result["local_command"] != "clear"
        || result["user_message_uuid"] != message
        || result["num_turns"] != 0
        || result["duration_api_ms"] != 0
        || result["model_usage_since_last_result"] != json!({})
        || result["permission_denials"] != json!([])
        || !result["stop_reason"].is_null()
    {
        return Err(Error::Identity);
    }
    Ok(fresh)
}

#[test]
fn claude_clear_correlates_a_new_session_and_command_before_binding() {
    let id = |n: u64| format!("00000000-0000-4000-8000-{n:012x}");
    let (parent, branch, message, conversation, fresh) = (id(1), id(2), id(3), id(4), id(5));
    let lifecycle =
        |state: &str| json!({"type":"command_lifecycle","state":state,"command_uuid":message});
    let mut frames = [
        lifecycle("queued"),
        lifecycle("started"),
        json!({"type":"conversation_reset","trigger":"clear","new_conversation_id":conversation,"user_message_uuid":message}),
        json!({"type":"system","subtype":"background_tasks_changed","tasks":[]}),
        json!({"type":"system","subtype":"init","tools":[],"mcp_servers":[],"model":"bound","cwd":"workspace","permissionMode":"default","claude_code_version":process::VERSION}),
        json!({"type":"result","subtype":"success","result":"","user_message_uuid":message,"local_command":"clear","num_turns":0,"duration_api_ms":0,"model_usage_since_last_result":{},"permission_denials":[],"is_error":false}),
        lifecycle("completed"),
    ];
    for (i, row) in frames.iter_mut().enumerate() {
        row["uuid"] = json!(id(i as u64 + 10));
        row["session_id"] = json!(if i < 4 { &branch } else { &fresh });
    }
    let matches = |rows: &[Value]| {
        receipt(
            rows,
            &parent,
            &branch,
            &message,
            "bound",
            Path::new("workspace"),
        )
        .ok()
            == Some(fresh.as_str())
    };
    assert!(matches(&frames));
    assert!(!matches(&frames[..6]));
    for (i, key, value) in [
        (0, "command_uuid", json!(branch)),
        (1, "state", json!("queued")),
        (2, "trigger", json!("plan_mode_exit")),
        (2, "new_conversation_id", json!(fresh)),
        (3, "tasks", json!([{}])),
        (4, "tools", json!(["Read"])),
        (5, "num_turns", json!(1)),
        (5, "is_error", json!(true)),
        (5, "result", json!("error")),
        (6, "session_id", json!(conversation)),
        (6, "uuid", frames[1]["uuid"].clone()),
    ] {
        let mut invalid = frames.clone();
        invalid[i][key] = value;
        assert!(!matches(&invalid));
    }
}
