//! Fixed read-only host checks, launched outside the selected repository.
//! Report counts and quota windows only. No native outputs cross the port.
use super::{Result, process};
use std::{path::Path, time::Duration};
use yiwocode_protocol::native::host::{AgyAgent, AgyRole};
use yiwocode_protocol::native::host::{AgyHost, Bucket, Inventory};
use zeroize::Zeroizing;

// The host can sort oldest first. A bounded search can prove a match only.
const HISTORY_LIMIT: usize = 100;

enum Query {
    Quota,
    Plugins,
    Mcp,
    Remote,
    Agents,
    History,
}

async fn read(query: Query) -> Result<Zeroizing<Vec<u8>>> {
    let [mut cmd, _] = tokio::task::spawn_blocking(process::commands).await??;
    let limit = HISTORY_LIMIT.to_string();
    let args: &[&str] = match query {
        Query::Quota => &["usage", "--json"],
        Query::Plugins => &["plugin", "list", "--json"],
        Query::Mcp => &["mcp", "list"],
        Query::Agents => &["agent"],
        Query::History => &["conversations", "list", "--limit", &limit, "--sort", "age"],
        Query::Remote => {
            // Only the host status reader needs to reach the user service manager.
            if let Some(dir) =
                std::env::var_os("XDG_RUNTIME_DIR").filter(|v| Path::new(v).is_absolute())
            {
                cmd.env("XDG_RUNTIME_DIR", dir);
            }
            &["remote-control", "status"]
        }
    };
    cmd.args(args);
    let (raw, permit) = process::inspect(cmd, process::slot()?).await?;
    drop(permit?);
    Ok(raw)
}

fn parse_agents(raw: &[u8]) -> Option<Vec<AgyAgent>> {
    use sha2::{Digest, Sha256};
    let mut agents = Vec::new();
    for name in std::str::from_utf8(raw).ok()?.lines() {
        if !AgyAgent::valid_name(name) || agents.len() >= 64 {
            return None;
        }
        let hash = Sha256::new()
            .chain_update(b"yiwocode/agy/agent/v1/")
            .chain_update(name.as_bytes())
            .finalize();
        let revision =
            (i64::from_be_bytes(hash[..8].try_into().ok()?) & ((1_i64 << 52) - 1)) | (1_i64 << 52);
        agents.push(AgyAgent {
            name: name.into(),
            revision,
        });
    }
    AgyAgent::valid_list(&agents).then_some(agents)
}

pub(crate) async fn catalog() -> Option<Vec<AgyAgent>> {
    optional(Query::Agents, parse_agents).await
}

pub(super) fn role(revision: i64, catalog: Option<&[AgyAgent]>) -> Option<AgyRole> {
    if revision == 1 {
        return None;
    }
    Some(match catalog {
        None => AgyRole::Unavailable,
        Some(roles) => {
            roles
                .iter()
                .find(|role| role.revision == revision)
                .map_or(AgyRole::Missing, |role| AgyRole::Selected {
                    name: role.name.clone(),
                })
        }
    })
}

pub(super) async fn selected(revision: i64) -> Result<Option<String>> {
    if revision == 1 {
        return Ok(None);
    }
    match role(revision, catalog().await.as_deref()) {
        Some(AgyRole::Selected { name }) => Ok(Some(name)),
        _ => Err(super::Error::Identity),
    }
}

#[test]
fn agy_lost_role_never_becomes_default() {
    let roles = parse_agents(b"atlas-reader").unwrap();
    let rev = roles[0].revision;
    for invalid in [b"a\na".as_slice(), b"two words"] {
        assert_eq!(
            role(rev, parse_agents(invalid).as_deref()),
            Some(AgyRole::Unavailable)
        );
    }
    for valid in [b"".as_slice(), b"other"] {
        assert_eq!(
            role(rev, parse_agents(valid).as_deref()),
            Some(AgyRole::Missing)
        );
    }
    assert_eq!(role(1, None), None);
    assert_eq!(
        role(rev, Some(&roles)),
        Some(AgyRole::Selected {
            name: "atlas-reader".into()
        })
    );
}

#[test]
fn agy_names_do_not_depend_on_host_order_or_accept_arguments() {
    let names = parse_agents(b"atlas-reader\nother\n").unwrap();
    let changed = parse_agents(b"other\natlas-reader\n").unwrap();
    assert_eq!(names[0], changed[1]);
    assert_ne!(names[0].revision, names[1].revision);
    for invalid in ["--mode", "a/b", "two words", "a\na", "a\n\nb"] {
        assert!(parse_agents(invalid.as_bytes()).is_none());
    }
}

fn quota(raw: &[u8]) -> Option<Vec<Bucket>> {
    let data = yiwocode_protocol::checked_json(raw).ok()?;
    if data["status"] != "SUCCESS" || data["command"]["name"] != "usage" || !data["error"].is_null()
    {
        return None;
    }
    let mut result = Vec::new();
    for group in data["command"]["data"]["groups"].as_array()? {
        let name = group["name"].as_str()?;
        let buckets = group["buckets"].as_array()?;
        if buckets.is_empty() || name.len() > 64 || result.len() + buckets.len() > 32 {
            return None;
        }
        for b in buckets {
            let fraction = b["remaining_fraction"].as_f64()?;
            if !(0.0..=1.0).contains(&fraction) {
                return None;
            }
            result.push(Bucket {
                group: name.into(),
                window: b["window"].as_str()?.into(),
                remaining: (fraction * 10000.).round() as u16,
            });
        }
    }
    Some(result)
}

fn inventory(values: impl Iterator<Item = Option<bool>>) -> Option<Inventory> {
    let mut count = Inventory {
        enabled: 0,
        total: 0,
    };
    for value in values {
        count.total = count.total.checked_add(1)?;
        count.enabled += u16::from(value?);
    }
    Some(count)
}

fn mcp(raw: &[u8]) -> Option<Inventory> {
    let raw = std::str::from_utf8(raw).ok()?.trim();
    if raw == "No MCP servers configured." {
        return Some(Inventory {
            enabled: 0,
            total: 0,
        });
    }
    let mut lines = raw.lines();
    if !lines
        .next()?
        .split_whitespace()
        .eq(["NAME", "TYPE", "STATUS", "COMMAND/URL"])
    {
        return None;
    }
    let list = inventory(lines.map(|row| match row.split_whitespace().nth(2)? {
        "enabled" => Some(true),
        "disabled" => Some(false),
        _ => None,
    }))?;
    (list.total > 0).then_some(list)
}

fn plugins(raw: &[u8]) -> Option<Inventory> {
    let data = yiwocode_protocol::checked_json(raw).ok()?;
    inventory(data.as_array()?.iter().map(|row| row["enabled"].as_bool()))
}

async fn optional<T>(query: Query, parse: impl FnOnce(&[u8]) -> Option<T>) -> Option<T> {
    match tokio::time::timeout(Duration::from_secs(7), read(query)).await {
        Ok(Ok(raw)) => parse(&raw),
        _ => None,
    }
}

// Do not project a title, size, ID, directory or any other conversation.
fn listed(raw: &[u8], id: &str) -> Option<bool> {
    let text = std::str::from_utf8(raw).ok()?;
    if text.trim() == "No saved conversations found." {
        return Some(false);
    }
    let mut seen = std::collections::HashSet::new();
    for line in text.lines() {
        if let Some(key) = line
            .split_whitespace()
            .next()
            .filter(|s| super::records::uuid(s))
            && (!seen.insert(key) || seen.len() > HISTORY_LIMIT)
        {
            return None;
        }
    }
    if seen.contains(id) { Some(true) } else { None }
}

pub(super) async fn inspect(id: &str) -> AgyHost {
    let (quota, conversation_listed, (plugins, mcp, daemon_active)) = tokio::join!(
        optional(Query::Quota, quota),
        optional(Query::History, |raw| listed(raw, id)),
        async {
            let plugins = optional(Query::Plugins, plugins).await;
            let mcp = optional(Query::Mcp, mcp).await;
            let daemon = optional(Query::Remote, |raw| {
                match std::str::from_utf8(raw).ok()?.lines().next()? {
                    "Daemon status: active" => Some(true),
                    "Daemon status: inactive" => Some(false),
                    _ => None,
                }
            })
            .await;
            (plugins, mcp, daemon)
        }
    );
    let mut view = AgyHost {
        conversation_listed,
        quota,
        plugins,
        mcp,
        daemon_active,
        has_agents: None,
        selected_agent: None,
    };
    if !view.valid() {
        view.quota = None;
    }
    view
}

#[test]
fn agy_host_inventory_omits_secrets_and_keeps_real_zero() {
    let raw = br#"[{"name":"private","enabled":false,"path":"/private"}]"#;
    let tools =
        mcp(b"NAME TYPE STATUS COMMAND/URL\nprivate stdio enabled /private --private\n").unwrap();
    let response=br#"{"status":"SUCCESS","command":{"name":"usage","data":{"groups":[{"name":"Group","buckets":[{"window":"5h","remaining_fraction":0,"secret":"private"}]}]}}}"#;
    let view = AgyHost {
        plugins: plugins(raw),
        mcp: Some(tools),
        quota: quota(response),
        ..Default::default()
    };
    assert!(view.valid());
    assert_eq!(view.plugins.unwrap().enabled, 0);
    assert_eq!(tools.enabled, 1);
    assert_eq!(view.quota.as_ref().unwrap()[0].remaining, 0);
    assert!(!serde_json::to_string(&view).unwrap().contains("private"));
    assert!(plugins(br#"[{"enabled":0}]"#).is_none());
    assert!(mcp(b"unavailable").is_none());
    assert!(quota(br#"{"status":"ERROR","command":{"name":"usage"}}"#).is_none());
}

#[test]
fn agy_history_only_matches_an_exact_key_in_the_first_column() {
    let id = "12345678-1234-4123-8123-123456789abc";
    let other = "aaaaaaaa-1234-4123-8123-123456789abc";
    let row = format!("{other}  1 KB  {id}");
    assert_eq!(listed(row.as_bytes(), id), None);
    assert_eq!(listed(row.as_bytes(), other), Some(true));
    assert_eq!(listed(format!("{row}\n{row}").as_bytes(), other), None);
    assert_eq!(listed(b"No saved conversations found.", id), Some(false));
    assert_eq!(listed(b"unexpected format", id), None);
}

#[test]
fn agy_history_matches_beyond_the_first_page_without_assuming_recency() {
    let mut rows = String::new();
    let mut id = String::new();
    for n in 1..=HISTORY_LIMIT {
        id = format!("12345678-1234-4123-8123-{n:012x}");
        rows.push_str(&format!("{id}  1 KB  example\n"));
    }
    assert_eq!(listed(rows.as_bytes(), &id), Some(true));
    rows.push_str("aaaaaaaa-1234-4123-8123-123456789abc  1 KB  example\n");
    assert_eq!(listed(rows.as_bytes(), &id), None);
}
