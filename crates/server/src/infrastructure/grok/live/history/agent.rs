//! The agent host keeps a content-addressed SQLite session instead of a
//! journal. Read one bounded snapshot. Never copy a provider database or
//! interpret its private binary payloads as messages.
use super::{Claim, Error, LIMIT, Receipt, Result, bounded, direct, hash, root};
use serde_json::Value;
use sha2::{Digest, Sha256};
use sqlx::{ConnectOptions, Connection, sqlite::SqliteConnectOptions};
use std::{
    collections::{BTreeMap, BTreeSet},
    io,
    path::Path,
    time::Duration,
};
use zeroize::Zeroizing;

pub(super) struct Location {
    dir: Claim,
    cwd: String,
    id: String,
}

pub(super) struct Snapshot {
    pub(super) digest: String,
    pub(super) plan: bool,
    root: String,
    compactions: usize,
    keys: BTreeSet<String>,
    conversation: Vec<String>,
    turns: Vec<Value>,
}

pub(super) struct Completion<'a> {
    pub request: &'a str,
    pub prompt: &'a str,
    pub reply: &'a str,
    pub model: &'a str,
    pub effort: &'a str,
    pub calls: &'a [Receipt],
}

fn decode(bytes: &[u8]) -> Result<Value> {
    yiwocode_protocol::checked_json(bytes)
        .map_err(|e| super::super::super::GrokError::Json(e).into())
}

fn require(ok: bool) -> Result<()> {
    if ok { Ok(()) } else { Err(Error::Identity) }
}

impl Location {
    #[cfg(test)]
    pub(super) fn testing(path: std::path::PathBuf) -> Self {
        Self {
            dir: Claim::acquire(path).unwrap(),
            cwd: String::new(),
            id: String::new(),
        }
    }
    pub(super) fn new(cwd: &str, id: &str) -> Result<Self> {
        require(super::super::super::uuid(id))?;
        let dir = root()?.join("agent-host").join("sessions").join(id);
        for path in dir.ancestors().take(3) {
            match path.symlink_metadata() {
                Ok(meta) if meta.is_dir() && direct(path)? => (),
                Err(e) if e.kind() == io::ErrorKind::NotFound => (),
                _ => return Err(Error::Identity),
            }
        }
        Ok(Self {
            dir: Claim::acquire(dir)?,
            cwd: cwd.into(),
            id: id.into(),
        })
    }

    pub(super) fn exists(&self) -> Result<bool> {
        Ok(self.dir.0.try_exists()?)
    }

    // Called only by the blocking file verifier. SQLite runs on its own
    // worker and never shares a transaction with the platform store.
    pub(super) fn snapshot(
        &self,
        prior: Option<&Snapshot>,
        completion: Option<&Completion<'_>>,
    ) -> Result<Snapshot> {
        let dir = &self.dir.0;
        let meta = bounded(&dir.join("meta.json"))?;
        let usage = bounded(&dir.join("usage.json"))?;
        let m = decode(&meta)?;
        let u = decode(&usage)?;
        require(
            m["sessionId"] == self.id
                && u["sessionId"] == self.id
                && m["origin"] == "host-native"
                && m["isArchived"] == false
                && m["workspacePaths"] == serde_json::json!([self.cwd]),
        )?;
        let root = m["latestRootBlobIdHex"].as_str().ok_or(Error::Identity)?;
        let turns = u["turns"].as_array().cloned().ok_or(Error::Identity)?;
        require(!turns.is_empty() && turns.len() <= 4096)?;
        let current = turns.last().ok_or(Error::Identity)?;
        let token = current["turnId"].as_str().ok_or(Error::Identity)?;
        let (turn, added) = match token.strip_prefix("usage:") {
            // A rejected tool can close its native turn before a separate
            // usage record arrives. Only join the immediately matching pair.
            Some(id) => {
                let preceding = turns.iter().rev().nth(1).ok_or(Error::Identity)?;
                require(
                    preceding["turnId"] == id
                        && preceding["modelCalls"] == 0
                        && preceding["primaryModelId"].is_null()
                        && preceding["turnNumber"] == turns.len() - 1
                        && current["modelCalls"].as_u64().is_some_and(|v| v > 0),
                )?;
                (id, 2)
            }
            None => (token, 1),
        };
        let selected = bounded(&dir.join("grok-session-model"))?;
        let model = std::str::from_utf8(&selected).map_err(|_| Error::Identity)?;
        let compact = prior.is_some() && completion.is_none();
        let last_compact = current["modelCalls"] == 0 && current["primaryModelId"].is_null();
        require(super::super::super::uuid(turn) && current["turnNumber"] == turns.len())?;
        let tally = bounded(&dir.join("grok-session-tally"))?;
        let compactions = decode(&tally)?["compactions"]
            .as_u64()
            .ok_or(Error::Identity)? as usize;
        if last_compact {
            let markers = bounded(&dir.join("grok-compactions"))?;
            let list = std::str::from_utf8(&markers).map_err(|_| Error::Identity)?;
            require(
                list.lines().count() == compactions
                    && list.lines().last() == Some(turn)
                    && completion.is_none(),
            )?;
        } else {
            require(
                current["modelCalls"].as_u64().is_some_and(|v| v > 0)
                    && current["primaryModelId"] == model
                    && current["modelUsage"]
                        .as_object()
                        .is_some_and(|v| v.len() == 1 && v.contains_key(model)),
            )?;
        }
        if compact {
            require(last_compact)?;
        }
        if let Some(old) = prior {
            require(
                root != old.root
                    && compactions == old.compactions + usize::from(compact)
                    && turns.len() == old.turns.len() + added
                    && turns.starts_with(&old.turns),
            )?;
        } else if completion.is_some() {
            require(compactions == 0 && turns.len() == added)?;
        }
        let effort = bounded(&dir.join("grok-session-effort"))?;
        if let Some(c) = completion {
            require(
                c.model == model
                    && (c.effort == "default"
                        || effort.as_slice() == format!("{model}\n{}", c.effort).as_bytes()),
            )?;
        }
        let data = dir.join("session.sqlite");
        for name in [
            "session.sqlite",
            "session.sqlite-wal",
            "session.sqlite-shm",
            "session.sqlite-journal",
        ] {
            let p = dir.join(name);
            match p.symlink_metadata() {
                Ok(f) if f.is_file() && f.len() <= LIMIT * 2 && direct(&p)? => (),
                Err(e) if name != "session.sqlite" && e.kind() == io::ErrorKind::NotFound => (),
                _ => return Err(Error::Identity),
            }
        }
        let rows =
            tokio::runtime::Handle::current().block_on(read(&data, &self.id, root, model))?;
        require(
            meta == bounded(&dir.join("meta.json"))?
                && usage == bounded(&dir.join("usage.json"))?
                && tally == bounded(&dir.join("grok-session-tally"))?
                && selected == bounded(&dir.join("grok-session-model"))?
                && effort == bounded(&dir.join("grok-session-effort"))?,
        )?;
        let mut keys = BTreeSet::new();
        let mut sha = Sha256::new();
        sha.update(b"grok-agent-host\0");
        for bytes in [
            root.as_bytes(),
            tally.as_slice(),
            usage.as_slice(),
            selected.as_slice(),
            effort.as_slice(),
        ] {
            sha.update(hash(bytes));
        }
        let mut evidence = Evidence::default();
        let mut messages = BTreeMap::new();
        let mut references = Vec::new();
        for (key, bytes) in rows {
            let bytes = Zeroizing::new(bytes);
            let digest = hash(&bytes);
            require(
                key.strip_prefix("agentKv:blob:") == Some(&digest) && keys.insert(digest.clone()),
            )?;
            sha.update(&digest);
            if digest == root {
                references = message_order(&bytes)?;
            }
            if bytes.starts_with(b"{") {
                messages.insert(digest, bytes);
            } else if prior.is_none_or(|s| !s.keys.contains(&digest)) {
                evidence.observe(&bytes, turn, completion, &self.cwd)?;
            }
        }
        require(!references.is_empty() && prior.is_none_or(|s| s.keys.is_subset(&keys)))?;
        let mut conversation = Vec::new();
        for digest in references {
            let bytes = messages.remove(&digest).ok_or(Error::Identity)?;
            let row = decode(&bytes)?;
            if !setup(&row) {
                conversation.push(digest.clone());
            }
            if prior.is_none_or(|s| !s.keys.contains(&digest)) {
                if compact {
                    require(is_summary(&row))?;
                }
                evidence.observe(&bytes, turn, completion, &self.cwd)?;
            }
        }
        // Previous branches of the content store can remain after compaction.
        // A newly added message must be reachable from this checked root.
        if prior.is_some() || completion.is_some() {
            require(
                messages
                    .keys()
                    .all(|key| prior.is_some_and(|s| s.keys.contains(key))),
            )?;
        } else {
            // A summary can replace the active message list. Reopen still
            // verifies the full store digest, including pre-compaction
            // messages. Recover only their restriction, never a receipt.
            let mut retained = Evidence::default();
            for bytes in messages.values() {
                retained.observe(bytes, turn, None, &self.cwd)?;
            }
            evidence.plan |= retained.plan;
        }
        if let Some(old) = prior
            && !compact
        {
            require(
                conversation.starts_with(&old.conversation)
                    && conversation[old.conversation.len()..]
                        .iter()
                        .all(|k| !old.keys.contains(k)),
            )?;
        }
        if prior.is_some() || completion.is_some() {
            require(evidence.summaries == usize::from(compact))?;
        }
        if let Some(c) = completion {
            evidence.check(c)?;
        }
        Ok(Snapshot {
            root: root.into(),
            compactions,
            keys,
            conversation,
            digest: super::hex(&sha.finalize()),
            turns,
            plan: evidence.plan || prior.is_some_and(|p| p.plan),
        })
    }
}

async fn read(path: &Path, id: &str, root: &str, model: &str) -> Result<Vec<(String, Vec<u8>)>> {
    let mut db = SqliteConnectOptions::new()
        .filename(path)
        .read_only(true)
        .pragma("trusted_schema", "OFF")
        .pragma("query_only", "ON")
        .busy_timeout(Duration::from_millis(500))
        .connect()
        .await?;
    let mut tx = db.begin().await?;
    let tables:i64=sqlx::query_scalar("SELECT count(*) FROM sqlite_schema WHERE type='table' AND name IN ('ItemTable','cursorDiskKV') AND sql LIKE 'CREATE TABLE%'")
        .fetch_one(&mut *tx).await?;
    require(tables == 2)?;
    let manifest = sqlx::query_scalar::<_, String>(
        "SELECT value FROM ItemTable WHERE key='agentHost:sessionManifest' AND length(value)<=8192",
    )
    .fetch_one(&mut *tx)
    .await?;
    let m = decode(manifest.as_bytes())?;
    require(m["sessionId"] == id && m["latestRootBlobIdHex"] == root)?;
    let turn = sqlx::query_scalar::<_, String>(
        "SELECT value FROM ItemTable WHERE key='agentHost:turnModel' AND length(value)<=8192",
    )
    .fetch_one(&mut *tx)
    .await?;
    require(decode(turn.as_bytes())?["modelId"] == model)?;
    let (count, total): (i64, i64) = sqlx::query_as(
        "SELECT count(*),coalesce(sum(length(value)+length(key)),0) FROM cursorDiskKV",
    )
    .fetch_one(&mut *tx)
    .await?;
    require((1..=65536).contains(&count) && (1..=LIMIT as i64).contains(&total))?;
    let rows = sqlx::query_as("SELECT key,value FROM cursorDiskKV ORDER BY rowid")
        .fetch_all(&mut *tx)
        .await?;
    tx.rollback().await?;
    db.close().await?;
    Ok(rows)
}

#[derive(Default)]
struct Evidence {
    plan: bool,
    summaries: usize,
    correlated: bool,
    sent: bool,
    offset: usize,
    called: usize,
    pending: BTreeSet<usize>,
}

// The root starts with repeated field 1, each a length-delimited
// 32-byte message hash. SQLite insertion order can place a result before
// its call. Only the manifest's ordered references determine causality.
fn message_order(mut root: &[u8]) -> Result<Vec<String>> {
    let mut refs = Vec::new();
    while root.first() == Some(&0x0a) {
        require(root.starts_with(&[0x0a, 32]) && root.len() >= 34 && refs.len() < 65536)?;
        refs.push(super::hex(&root[2..34]));
        root = &root[34..];
    }
    require(!refs.is_empty())?;
    Ok(refs)
}

fn setup(row: &Value) -> bool {
    row["role"] == "system"
        || (row["role"] == "user"
            && row["content"].is_string()
            && row["providerOptions"]["cursor"]["omitCloudWorkerProcedure"].is_boolean())
}

fn is_summary(row: &Value) -> bool {
    row["role"] == "user"
        && row["content"]
            .as_str()
            .is_some_and(|s| !s.trim().is_empty())
        && row["providerOptions"]["cursor"]["isSummary"] == true
        && row.as_object().is_some_and(|o| o.len() == 3)
}

impl Evidence {
    fn observe(
        &mut self,
        bytes: &[u8],
        turn: &str,
        c: Option<&Completion<'_>>,
        cwd: &str,
    ) -> Result<()> {
        if !bytes.starts_with(b"{") {
            if let Some(c) = c {
                self.correlated |= bytes
                    .windows(c.request.len())
                    .any(|x| x == c.request.as_bytes())
                    && bytes.windows(turn.len()).any(|x| x == turn.as_bytes());
            }
            return Ok(());
        }
        let row = decode(bytes)?;
        if is_summary(&row) {
            self.summaries += 1;
            return Ok(());
        }
        if setup(&row) {
            return Ok(());
        }
        let blocks = row["content"].as_array().ok_or(Error::Identity)?;
        if row["role"] == "user" {
            let (query, reminders) = blocks.split_last().ok_or(Error::Identity)?;
            for reminder in reminders {
                let text = reminder["text"].as_str().ok_or(Error::Identity)?.trim();
                require(
                    reminder["type"] == "text"
                        && text.starts_with("<system_reminder>")
                        && text.ends_with("</system_reminder>")
                        && !text.contains("<user_query>"),
                )?;
                self.plan |= text.starts_with("<system_reminder>\nPlan mode is active.");
            }
            if let Some(c) = c {
                require(
                    !self.sent
                        && row["providerOptions"]["cursor"]["requestId"] == turn
                        && query["type"] == "text",
                )?;
                let (stamp, prompt) = query["text"]
                    .as_str()
                    .and_then(|s| s.split_once("</timestamp>\n<user_query>\n"))
                    .ok_or(Error::Identity)?;
                require(
                    stamp.starts_with("<timestamp>")
                        && !stamp.contains("<user_query>")
                        && prompt
                            .strip_suffix("\n</user_query>")
                            .is_some_and(|s| s == c.prompt || s == c.prompt.trim()),
                )?;
                self.sent = true;
            }
            return Ok(());
        }
        let Some(c) = c else { return Ok(()) };
        require(self.sent)?;
        for part in blocks {
            match (row["role"].as_str(), part["type"].as_str()) {
                (Some("assistant"), Some("reasoning")) => (),
                (Some("assistant"), Some("text")) => {
                    let text = part["text"].as_str().ok_or(Error::Identity)?;
                    require(self.pending.is_empty() && c.reply[self.offset..].starts_with(text))?;
                    self.offset += text.len();
                }
                (Some("assistant"), Some("tool-call")) => {
                    let call = c.calls.get(self.called).ok_or(Error::Identity)?;
                    require(
                        part["toolCallId"] == call.id
                            && call.offset == self.offset
                            && matches_call(call, part)?,
                    )?;
                    self.pending.insert(self.called);
                    self.called += 1;
                }
                (Some("tool"), Some("tool-result")) => {
                    let i = self
                        .pending
                        .iter()
                        .copied()
                        .find(|i| part["toolCallId"] == c.calls[*i].id)
                        .ok_or(Error::Identity)?;
                    let output = part["result"].as_str().ok_or(Error::Identity)?;
                    let call = &c.calls[i];
                    let digest = if call.name == "search_tool"
                        && decode(call.args.as_bytes())?["query"] == "*"
                    {
                        catalog(output)?
                    } else if call.name == "grep" && part["toolName"] == "Grep" {
                        grep_result(output, cwd)?
                    } else {
                        Sha256::digest(output).into()
                    };
                    require(call.result == Some(digest))?;
                    self.pending.remove(&i);
                }
                _ => return Err(Error::Identity),
            }
        }
        Ok(())
    }

    fn check(&self, c: &Completion<'_>) -> Result<()> {
        require(
            self.correlated
                && self.sent
                && self.offset == c.reply.len()
                && self.called == c.calls.len()
                && self.pending.is_empty(),
        )
    }
}

// The stream supplies defaults omitted by native history. Never let
// them mask a changed filter, file or search mode.
fn grep_args(args: &Value, input: &Value) -> bool {
    let (Some(args), Some(input)) = (args.as_object(), input.as_object()) else {
        return false;
    };
    args.get("pattern").is_some_and(Value::is_string)
        && args.iter().all(|(k, v)| input.get(k) == Some(v))
        && input.iter().all(|(k, v)| {
            args.contains_key(k)
                || match k.as_str() {
                    "-i" | "multiline" => v == false,
                    "offset" => v == 0,
                    "output_mode" => v == "content",
                    _ => false,
                }
        })
}

fn grep_result(output: &str, cwd: &str) -> Result<[u8; 32]> {
    let text = output
        .strip_prefix(&format!("<workspace_result workspace_path=\"{cwd}\">\n"))
        .and_then(|v| v.strip_suffix("\n</workspace_result>"))
        .ok_or(Error::Identity)?;
    Ok(Sha256::digest(text).into())
}

fn matches_call(call: &Receipt, part: &Value) -> Result<bool> {
    let input = decode(call.args.as_bytes())?;
    let args = &part["args"];
    Ok(match (call.name, part["toolName"].as_str()) {
        ("read_file", Some("Read")) => {
            args["path"] == input["target_file"]
                && args.get("offset") == input.get("offset")
                && args.get("limit") == input.get("limit")
        }
        ("run_terminal_command", Some("Shell")) => args["command"] == input["command"],
        ("search_replace", Some("StrReplace")) => {
            args["path"] == input["file_path"]
                && args["old_string"] == input["old_string"]
                && args["new_string"] == input["new_string"]
        }
        ("write", Some("Write")) => {
            args["path"] == input["file_path"] && args["contents"] == input["contents"]
        }
        ("list_dir", Some("LS")) => args["target_directory"] == input["target_directory"],
        ("grep", Some("Grep")) => grep_args(args, &input),
        ("search_tool", Some("GetDynamicTools")) => {
            if input["query"] == "*" {
                args.as_object().is_some_and(|m| {
                    m.is_empty() || (m.len() == 1 && args["write_to_file"] == true)
                })
            } else {
                args["pattern"].is_string()
                    && args["pattern"] == input["query"]
                    && args.as_object().is_some_and(|m| m.len() == 1)
            }
        }
        _ => part["toolName"] == call.name && args == &input,
    })
}

// The stream projects the native catalog as pretty-printed server groups.
// Compare the entire projection, including the order and descriptions.
// The namespace descriptions stay private in the hashed native history.
fn catalog(output: &str) -> Result<[u8; 32]> {
    #[derive(serde::Serialize)]
    struct Tool<'a> {
        tool_name: &'a str,
        description: &'a str,
    }
    #[derive(serde::Serialize)]
    struct Group<'a> {
        server: &'a str,
        tools: Vec<Tool<'a>>,
    }
    #[derive(serde::Serialize)]
    struct Catalog<'a> {
        results: Vec<Group<'a>>,
    }
    let summary = decode(output.as_bytes())?;
    require(summary["mode"] == "catalog" && summary.as_object().is_some_and(|m| m.len() == 2))?;
    let mut results = Vec::new();
    for entry in summary["namespaces"].as_array().ok_or(Error::Identity)? {
        require(
            entry.as_object().is_some_and(|m| m.len() == 3)
                && entry["namespaceDescription"].is_string(),
        )?;
        let mut tools = Vec::new();
        for item in entry["tools"].as_array().ok_or(Error::Identity)? {
            require(item.as_object().is_some_and(|m| m.len() == 2))?;
            tools.push(Tool {
                tool_name: item["tool"].as_str().ok_or(Error::Identity)?,
                description: item["description"].as_str().ok_or(Error::Identity)?,
            });
        }
        results.push(Group {
            server: entry["namespace"].as_str().ok_or(Error::Identity)?,
            tools,
        });
    }
    let bytes = Zeroizing::new(serde_json::to_vec_pretty(&Catalog { results })?);
    Ok(Sha256::digest(&*bytes).into())
}

#[cfg(test)]
mod tests;
