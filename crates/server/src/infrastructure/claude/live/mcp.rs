//! Opt-in host registration for one trusted local stdio server per workspace.
//! Neither projects nor clients may supply executable paths, arguments or env.
use super::{Error, Result, Value, json};
use serde::Deserialize;
use sha2::{Digest, Sha256};
use std::{
    fs,
    io::Read,
    path::{Path, PathBuf},
};
use yiwocode_protocol::native::listing::{Listing, McpTool};

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Registration {
    workspace: PathBuf,
    name: String,
    program: PathBuf,
    sha256: String,
    tools: Vec<String>,
    #[serde(default)]
    resources: std::collections::BTreeMap<String, String>,
}

pub(super) struct Host {
    name: String,
    program: PathBuf,
    tools: Vec<McpTool>,
}

fn matches_pin(mut file: impl Read, expected: &str) -> Result<bool> {
    let mut hash = Sha256::new();
    let mut buf = [0u8; 16 * 1024];
    let mut total = 0;
    loop {
        let n = file.read(&mut buf)?;
        if n == 0 {
            break;
        }
        total += n;
        if total > 256 * 1024 * 1024 {
            return Err(Error::Identity);
        }
        hash.update(&buf[..n]);
    }
    Ok(total > 0 && data_encoding::HEXLOWER.encode(&hash.finalize()) == expected)
}

#[test]
fn claude_mcp_registration_must_match_the_host_pin_before_discovery() {
    let body = b"registered";
    let digest = data_encoding::HEXLOWER.encode(&Sha256::digest(body));
    assert!(matches_pin(body.as_slice(), &digest).unwrap());
    assert!(!matches_pin(b"changed".as_slice(), &digest).unwrap());
    assert!(!matches_pin(body.as_slice(), "").unwrap());
}

pub(super) async fn load(workspace: &Path, session: &str) -> Result<Option<Host>> {
    let Some(raw) = std::env::var_os("YIWOCODE_CLAUDE_MCP") else {
        return Ok(None);
    };
    let workspace = workspace.to_owned();
    let session = session.to_owned();
    super::checks::read(move || {
        let raw = raw
            .to_str()
            .filter(|s| s.len() <= 16384)
            .ok_or(Error::Identity)?;
        let entries: Vec<Registration> = serde_json::from_str(raw).map_err(|_| Error::Identity)?;
        let mut selected = entries.into_iter().filter(|e| e.workspace == workspace);
        let Some(entry) = selected.next() else {
            return Ok(None);
        };
        if selected.next().is_some()
            || entry.tools.is_empty()
            || entry.tools.len() > 32
            || !entry.program.is_absolute()
            || entry.program.starts_with(&workspace)
            || entry.program.canonicalize()? != entry.program
            || workspace.canonicalize()? != workspace
            || !entry.program.metadata()?.is_file()
        {
            return Err(Error::Identity);
        }
        if !matches_pin(fs::File::open(&entry.program)?, &entry.sha256)? {
            return Ok(None);
        }
        let mut hash = Sha256::new();
        hash.update(b"claude-mcp-v1");
        hash.update(session.as_bytes());
        hash.update(raw.as_bytes());
        hash.update(entry.sha256.as_bytes());
        let generation = data_encoding::HEXLOWER.encode(&hash.finalize());
        let mut tools = Vec::<McpTool>::new();
        for short in entry.tools {
            let name = format!("mcp__{}__{short}", entry.name);
            if McpTool::parts(&name) != Some((entry.name.as_str(), short.as_str()))
                || tools.iter().any(|t| t.name == name)
            {
                return Err(Error::Identity);
            }
            let item = McpTool {
                resource: entry.resources.get(&short).cloned(),
                name,
                generation: generation.clone(),
            };
            if !item.valid() {
                return Err(Error::Identity);
            }
            tools.push(item);
        }
        Ok(Some(Host {
            name: entry.name,
            program: entry.program,
            tools,
        }))
    })
    .await
}

impl Host {
    #[cfg(target_os = "linux")]
    pub(super) fn directory(&self) -> Option<&Path> {
        self.program.parent()
    }
    pub(super) fn registration(&self) -> Value {
        json!({(&self.name):{"type":"stdio","command":self.program,"args":[]}})
    }
    pub(super) fn includes(&self, tool: &McpTool) -> bool {
        self.tools.contains(tool)
    }
    pub(super) fn registered(&self, reply: &Value) -> bool {
        reply["added"] == json!([self.name])
            && reply["removed"] == json!([])
            && reply["errors"] == json!({})
    }
    pub(super) fn listing(&self, reply: &Value) -> Result<Listing> {
        let [server] = reply["mcpServers"]
            .as_array()
            .ok_or(Error::Identity)?
            .as_slice()
        else {
            return Err(Error::Identity);
        };
        if server["name"] != self.name
            || server["source"] != "dynamic"
            || server["transport"] != "stdio"
            || server["config"] != self.registration()[&self.name]
        {
            return Err(Error::Identity);
        }
        if server["status"] == "disabled" {
            return Ok(Listing::McpDisabled);
        }
        if server["status"] != "connected" {
            return Err(Error::Identity);
        }
        let advertised = server["tools"].as_array().ok_or(Error::Identity)?;
        let tools = self
            .tools
            .iter()
            .filter(|item| {
                let Some((_, short)) = McpTool::parts(&item.name) else {
                    return false;
                };
                let mut found = advertised.iter().filter(|t| t["name"] == short);
                found.next().is_some_and(|row| match &item.resource {
                    Some(uri) => row["_meta"]["ui"]["resourceUri"] == *uri,
                    None => row["_meta"]["ui"]["resourceUri"].is_null(),
                }) && found.next().is_none()
            })
            .cloned()
            .collect();
        Ok(Listing::Mcp { tools })
    }
}

#[test]
fn claude_mcp_discovery_requires_registration_and_an_exact_tool_source() {
    let item = McpTool {
        name: "mcp__atlas__ping".into(),
        generation: "1".repeat(64),
        resource: None,
    };
    let host = Host {
        name: "atlas".into(),
        program: PathBuf::from("test"),
        tools: vec![item.clone()],
    };
    let row = json!({"name":"atlas","status":"connected","source":"dynamic","transport":"stdio",
        "config":host.registration()["atlas"],"tools":[{"name":"ping"},{"name":"other"}]});
    let list = |v: Value| host.listing(&json!({"mcpServers":[v]}));
    assert!(matches!(list(row.clone()),Ok(Listing::Mcp{tools}) if tools==[item.clone()]));
    for field in ["status", "config", "transport", "source", "name"] {
        let mut other = row.clone();
        other[field] = json!("other");
        assert!(list(other).is_err());
    }
    let mut stale = item;
    stale.generation = "2".repeat(64);
    assert!(!host.includes(&stale));
    let mut duplicate = row;
    duplicate["tools"][1]["name"] = json!("ping");
    assert!(matches!(list(duplicate),Ok(Listing::Mcp{tools}) if tools.is_empty()));
}
