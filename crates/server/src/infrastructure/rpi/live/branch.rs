//! Read only the sealed history. Native fork writes next to its source,
//! so work from a private snapshot, never inside the active directory.
mod export;
use super::{Path, PathBuf, Result, RpiError, Value, data, process, session, supervisor};
use crate::infrastructure::pi::live::SealedBranch;
pub(crate) use export::export;
use serde_json::json;
use std::{collections::HashMap, time::Duration};
use tokio::{
    io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader},
    sync::Semaphore,
    time::timeout,
};
use yiwocode_protocol::native::tree::{Kind, Node, Stats, Tree};
use zeroize::Zeroizing;

pub(super) fn seal(frame: &Value, id: &str, messages: &str) -> Result<String> {
    if frame["type"] != "response"
        || frame["id"] != id
        || frame["command"] != "get_entries"
        || frame["success"] != true
    {
        return Err(RpiError::Protocol.into());
    }
    let data = &frame["data"];
    let entries = data["entries"].as_array().ok_or(RpiError::Protocol)?;
    let digest = session::digest(entries).ok_or(RpiError::Protocol)?;
    session::digest(&[json!(messages), json!(digest), data["leafId"].clone()])
        .ok_or_else(|| RpiError::Protocol.into())
}

struct Reader {
    input: tokio::process::ChildStdin,
    output: BufReader<tokio::process::ChildStdout>,
    guard: supervisor::Guard,
    sequence: u32,
}

struct Snapshot {
    id: String,
    file: PathBuf,
    rows: Vec<Value>,
    tree: Tree,
    digest: String,
}

impl Reader {
    async fn open(source: &SealedBranch, file: &Path) -> Result<Self> {
        static SLOTS: Semaphore = Semaphore::const_new(4);
        let (mut cmd, permit) = process::verified(&SLOTS).await?;
        cmd.current_dir(&source.cwd)
            .args([
                "--no-mcp",
                "--no-tools",
                "--model",
                &source.model,
                "--thinking",
                &source.effort,
                "--session-dir",
            ])
            .arg(file.parent().ok_or(RpiError::State)?)
            .arg("--session")
            .arg(file);
        let child = supervisor::Owned::launch(cmd, permit).await?;
        Ok(Self {
            input: child.input.ok_or(RpiError::State)?,
            output: BufReader::new(child.output),
            guard: child.guard,
            sequence: 0,
        })
    }

    async fn call(&mut self, mut frame: Value) -> Result<Value> {
        self.sequence += 1;
        let id = format!("branch-{}", self.sequence);
        frame["id"] = json!(id);
        let mut request = Zeroizing::new(serde_json::to_vec(&frame).map_err(RpiError::from)?);
        request.push(b'\n');
        self.input.write_all(&request).await?;
        let mut line = Zeroizing::new(Vec::new());
        (&mut self.output)
            .take(4 * 1024 * 1024)
            .read_until(b'\n', &mut line)
            .await?;
        let response =
            yiwocode_protocol::checked_json(line.strip_suffix(b"\n").ok_or(RpiError::Protocol)?)
                .map_err(RpiError::from)?;
        if response["type"] != "response"
            || response["command"] != frame["type"]
            || response["id"] != id
            || response["success"] != true
        {
            return Err(RpiError::Protocol.into());
        }
        Ok(response)
    }

    async fn snapshot(&mut self, source: &SealedBranch, dir: &Path) -> Result<Snapshot> {
        let state = self.call(json!({"type":"get_state"})).await?;
        let data = &state["data"];
        let (provider, model) = source.model.split_once('/').ok_or(RpiError::Model)?;
        if data["model"]["provider"] != provider
            || data["model"]["id"] != model
            || process::revision(&data["model"]).unwrap_or(1) != source.service
            || data["thinkingLevel"] != source.effort
            || data["isStreaming"] != false
            || data["isCompacting"] != false
            || data["pendingMessageCount"] != 0
        {
            return Err(RpiError::State.into());
        }
        let id = data["sessionId"]
            .as_str()
            .ok_or(RpiError::Protocol)?
            .to_owned();
        let file = PathBuf::from(data["sessionFile"].as_str().ok_or(RpiError::Protocol)?);
        session::check_path(dir, &id, &file)?;
        let messages = self.call(json!({"type":"get_messages"})).await?;
        let messages = messages["data"]["messages"]
            .as_array()
            .ok_or(RpiError::Protocol)?;
        if data["messageCount"] != messages.len() {
            return Err(RpiError::Protocol.into());
        }
        let mut entries = self.call(json!({"type":"get_entries"})).await?;
        let digest = seal(
            &entries,
            &format!("branch-{}", self.sequence),
            &session::digest(messages).ok_or(RpiError::Protocol)?,
        )?;
        let Value::Array(rows) = entries["data"]["entries"].take() else {
            return Err(RpiError::Protocol.into());
        };
        let tree = tree(&rows, &entries["data"]["leafId"], &data["sessionName"])?;
        Ok(Snapshot {
            id,
            file,
            rows,
            tree,
            digest,
        })
    }
}

fn tree(rows: &[Value], leaf: &Value, name: &Value) -> Result<Tree> {
    let mut positions = HashMap::new();
    let mut nodes = Vec::new();
    let mut stats = Stats::default();
    let mut saved = false;
    for (index, row) in rows.iter().enumerate() {
        let id = row["id"]
            .as_str()
            .filter(|v| !v.is_empty())
            .ok_or(RpiError::Protocol)?;
        let parent = if row["parentId"].is_null() {
            0
        } else {
            *positions
                .get(row["parentId"].as_str().ok_or(RpiError::Protocol)?)
                .ok_or(RpiError::Protocol)?
        };
        if positions.insert(id, index as u32 + 1).is_some() {
            return Err(RpiError::Protocol.into());
        }
        let mut can_fork = false;
        let kind = match row["type"].as_str() {
            Some("model_change") => Kind::ModelChange,
            Some("thinking_level_change") => Kind::ThinkingLevelChange,
            Some("session_info") => Kind::SessionInfo,
            Some("compaction") => Kind::Compaction,
            Some("branch_summary") => Kind::BranchSummary,
            Some("message") => {
                stats.messages += 1;
                let message = &row["message"];
                match message["role"].as_str() {
                    Some("system") => Kind::System,
                    Some("user") => {
                        stats.users += 1;
                        can_fork = saved;
                        Kind::User
                    }
                    Some("assistant") => {
                        stats.assistants += 1;
                        stats.calls += message["content"]
                            .as_array()
                            .into_iter()
                            .flatten()
                            .filter(|v| v["type"] == "toolCall")
                            .count() as u32;
                        stats.tokens = stats
                            .tokens
                            .checked_add(
                                message["usage"]["totalTokens"].as_u64().unwrap_or_default(),
                            )
                            .ok_or(RpiError::Limit)?;
                        if message["stopReason"] == "stop" {
                            saved = true;
                            Kind::Assistant
                        } else {
                            Kind::Step
                        }
                    }
                    Some("toolResult") => {
                        stats.results += 1;
                        Kind::ToolResult
                    }
                    _ => Kind::Other,
                }
            }
            _ => Kind::Other,
        };
        if index + 256 >= rows.len() {
            nodes.push(Node {
                kind,
                parent,
                can_fork,
                can_summarize: false,
            });
        }
    }
    let current = *positions
        .get(leaf.as_str().ok_or(RpiError::Protocol)?)
        .ok_or(RpiError::Protocol)?;
    let tree = Tree {
        nodes,
        current,
        total: rows.len() as u32,
        stats,
        name: name.as_str().map(str::to_owned),
    };
    if !tree.valid() {
        return Err(RpiError::Protocol.into());
    }
    Ok(tree)
}

async fn file(source: &SealedBranch) -> Result<PathBuf> {
    let target = source.clone();
    tokio::task::spawn_blocking(move || {
        session::prepare(&target.cwd, &target.directory, Some((&target.id, true)))?
            .ok_or_else(|| RpiError::State.into())
    })
    .await?
}

async fn checked(source: &SealedBranch, path: &Path) -> Result<(Reader, Snapshot)> {
    let mut reader = Reader::open(source, path).await?;
    let snapshot = reader
        .snapshot(source, path.parent().ok_or(RpiError::State)?)
        .await?;
    if snapshot.id != source.id || snapshot.digest != source.history || snapshot.file != path {
        return Err(RpiError::State.into());
    }
    Ok((reader, snapshot))
}

pub(crate) async fn inspect_session(
    source: Option<SealedBranch>,
) -> crate::application::login::capabilities::PiReading {
    #[cfg(target_os = "linux")]
    let defaults = tokio::task::spawn_blocking(super::gate::settings::defaults)
        .await
        .ok()
        .flatten();
    #[cfg(not(target_os = "linux"))]
    let defaults: Option<(
        yiwocode_protocol::native::defaults::TurnDefaults,
        Vec<&'static str>,
    )> = None;
    let (defaults, tools) = defaults.map(|(d, t)| (Some(d), t)).unwrap_or_default();
    let resources = if defaults.is_some() {
        super::resources().await
    } else {
        vec![]
    };
    let tree = match source {
        Some(source) => inspect(source).await.ok(),
        None => None,
    };
    crate::application::login::capabilities::PiReading {
        defaults,
        resources,
        tools,
        tree,
        ..Default::default()
    }
}

async fn inspect(source: SealedBranch) -> Result<Tree> {
    timeout(Duration::from_secs(5), async {
        let path = file(&source).await?;
        let (_, snapshot) = checked(&source, &path).await?;
        Ok(snapshot.tree)
    })
    .await?
}

pub(crate) struct Copy {
    reader: Reader,
    source: SealedBranch,
    rows: Vec<Value>,
    request: Value,
    scratch: Scratch,
    pub(crate) digest: Option<String>,
}

struct Scratch(PathBuf);
impl Scratch {
    fn new(source: &SealedBranch) -> Result<Self> {
        let mut nonce = [0; 16];
        getrandom::fill(&mut nonce).map_err(std::io::Error::other)?;
        let root = source
            .directory
            .parent()
            .ok_or(RpiError::State)?
            .join(format!(
                "snapshot-{}",
                data_encoding::HEXLOWER.encode(&nonce)
            ));
        data::create_directory(&root)?;
        Ok(Self(root))
    }
}
impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

impl Copy {
    pub(crate) async fn prepare(source: &SealedBranch, position: Option<u32>) -> Result<Self> {
        timeout(Duration::from_secs(6), async {
            let file = file(source).await?;
            let scratch = Scratch::new(source)?;
            let path = scratch.0.join(file.file_name().ok_or(RpiError::State)?);
            tokio::fs::copy(file, &path).await?;
            let (reader, mut snapshot) = checked(source, &path).await?;
            let request = if let Some(point) = position {
                let offset = snapshot
                    .tree
                    .total
                    .checked_sub(point)
                    .ok_or(RpiError::State)?;
                let node = snapshot
                    .tree
                    .nodes
                    .iter()
                    .rev()
                    .nth(offset as usize)
                    .ok_or(RpiError::State)?;
                if !node.can_fork {
                    return Err(RpiError::State.into());
                }
                let index = point as usize - 1;
                let request = json!({"type":"fork","entryId":snapshot.rows[index]["id"]});
                snapshot.rows.truncate(index);
                request
            } else {
                json!({"type":"clone"})
            };
            Ok(Self {
                reader,
                source: source.clone(),
                rows: snapshot.rows,
                request,
                scratch,
                digest: None,
            })
        })
        .await?
    }

    pub(crate) async fn materialize(&mut self, destination: &Path) -> Result<String> {
        timeout(Duration::from_secs(6), async {
            let response = self.reader.call(self.request.take()).await?;
            if response["data"]["cancelled"] != false {
                return Err(RpiError::State.into());
            }
            let result = self.reader.snapshot(&self.source, &self.scratch.0).await?;
            if result.id == self.source.id
                || result.rows != self.rows
                || result.tree.current != result.tree.total
            {
                return Err(RpiError::Protocol.into());
            }
            self.reader.guard.stop();
            data::create_directory(destination)?;
            let path = destination.join(result.file.file_name().ok_or(RpiError::Protocol)?);
            tokio::fs::rename(result.file, path).await?;
            let mut output = self.source.clone();
            output.directory = destination.into();
            output.id = result.id;
            output.history = result.digest;
            let path = file(&output).await?;
            checked(&output, &path).await?;
            self.digest = Some(output.history);
            Ok(output.id)
        })
        .await?
    }
}

#[test]
fn rpi_fork_precedes_a_user_after_a_saved_answer() {
    let mut rows = vec![
        json!({"id":"1","type":"message","message":{"role":"user"}}),
        json!({"id":"2","parentId":"1","type":"message","message":{"role":"assistant","stopReason":"stop"}}),
        json!({"id":"3","parentId":"2","type":"message","message":{"role":"user"}}),
    ];
    let result = tree(&rows, &json!("3"), &json!("Demo")).unwrap();
    assert!(!result.nodes[0].can_fork && !result.nodes[1].can_fork && result.nodes[2].can_fork);
    rows[2]["parentId"] = json!("later");
    assert!(tree(&rows, &json!("3"), &Value::Null).is_err());
}
