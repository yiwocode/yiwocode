//! Read the host's native command catalog outside the project. Only the
//! selected file enters the private launch. Never reuse the catalog path
//! supplied by a client or allow a second command to expand queued text.
use super::{
    Command, Owned, PREAMBLE, Path, Result, RpiError, Semaphore, Value, Zeroizing, bounded,
};
use sha2::{Digest, Sha256};
use tokio::{
    io::AsyncWriteExt,
    time::{Duration, timeout},
};
use yiwocode_protocol::native::resource::{Kind, Resource};

pub(crate) struct Selection {
    pub(in super::super) resource: Resource,
    bytes: Zeroizing<Vec<u8>>,
}

fn read(row: &Value) -> Option<Selection> {
    let info = &row["sourceInfo"];
    if info["scope"] != "user" {
        return None;
    }
    let path = Path::new(info["path"].as_str()?);
    if !path.is_absolute() || path.canonicalize().ok()? != path {
        return None;
    }
    let name = row["name"].as_str()?;
    let (kind, name) = match row["source"].as_str()? {
        "prompt" => (Kind::Template, name),
        "skill" => (Kind::Skill, name.strip_prefix("skill:")?),
        _ => return None,
    };
    let meta = path.metadata().ok()?;
    if !meta.is_file() || meta.len() > 65536 {
        return None;
    }
    let bytes = Zeroizing::new(std::fs::read(path).ok()?);
    if bytes.len() > 65536 || std::str::from_utf8(&bytes).ok()?.trim().is_empty() {
        return None;
    }
    let mut hash = Sha256::new();
    hash.update(path.to_str()?.as_bytes());
    hash.update([0]);
    hash.update(&*bytes);
    let resource = Resource {
        kind,
        name: name.into(),
        revision: crate::infrastructure::history::hex(&hash.finalize()),
    };
    resource.valid().then_some(Selection { resource, bytes })
}

async fn inspect() -> Result<Vec<Selection>> {
    static SLOTS: Semaphore = Semaphore::const_new(2);
    let (mut cmd, permit) = super::configured(&SLOTS, true).await?;
    cmd.args([
        "--no-tools",
        "--no-mcp",
        "--no-session",
        "--system-prompt",
        PREAMBLE,
    ]);
    let child = Owned::launch(cmd, permit).await?;
    let mut input = child.input.ok_or(RpiError::State)?;
    input
        .write_all(b"{\"type\":\"get_commands\",\"id\":\"resources\"}\n")
        .await?;
    drop(input);
    let bytes = bounded(child.output, super::MAX_FRAME).await?;
    drop(child.guard.wait().await?);
    let reply = yiwocode_protocol::checked_json(&bytes).map_err(RpiError::from)?;
    if reply["id"] != "resources"
        || reply["command"] != "get_commands"
        || reply["type"] != "response"
        || reply["success"] != true
    {
        return Err(RpiError::Protocol.into());
    }
    let rows = reply["data"]["commands"]
        .as_array()
        .ok_or(RpiError::Protocol)?;
    if rows.len() > 128 {
        return Err(RpiError::Limit.into());
    }
    let rows = rows.clone();
    let choices =
        tokio::task::spawn_blocking(move || rows.iter().filter_map(read).collect::<Vec<_>>())
            .await?;
    if !Resource::catalog(
        &choices
            .iter()
            .map(|c| c.resource.clone())
            .collect::<Vec<_>>(),
    ) {
        return Err(RpiError::Protocol.into());
    }
    Ok(choices)
}

pub(crate) async fn list() -> Vec<Resource> {
    timeout(Duration::from_secs(3), inspect())
        .await
        .ok()
        .and_then(Result::ok)
        .unwrap_or_default()
        .into_iter()
        .map(|c| c.resource)
        .collect()
}

impl Selection {
    pub(in super::super) async fn resolve(resource: &Resource) -> Result<Self> {
        timeout(Duration::from_secs(3), inspect())
            .await??
            .into_iter()
            .find(|c| &c.resource == resource)
            .ok_or(RpiError::State.into())
    }

    #[cfg(target_os = "linux")]
    pub(in super::super) fn install(&self, cmd: &mut Command, dir: &Path) -> Result<()> {
        let r = &self.resource;
        let (flag, file) = match r.kind {
            Kind::Template => ("--prompt-template", dir.join(format!("{}.md", r.name))),
            Kind::Skill => {
                let skill = dir.join(&r.name);
                super::super::data::create_directory(&skill)?;
                ("--skill", skill.join("SKILL.md"))
            }
        };
        std::fs::write(&file, &*self.bytes)?;
        cmd.arg(flag).arg(file);
        Ok(())
    }
}

pub(in super::super) fn name(resource: &Resource) -> String {
    match resource.kind {
        Kind::Template => resource.name.clone(),
        Kind::Skill => format!("skill:{}", resource.name),
    }
}

impl super::super::Live {
    pub(in super::super) fn verify_resource(&self, frame: &Value) -> Result<()> {
        let selected = self.selected.as_ref().ok_or(RpiError::State)?;
        let expected = name(selected);
        let source = match selected.kind {
            Kind::Template => "prompt",
            Kind::Skill => "skill",
        };
        if frame["type"] != "response"
            || frame["id"] != "selected"
            || frame["command"] != "get_commands"
            || frame["success"] != true
            || !frame["data"]["commands"]
                .as_array()
                .is_some_and(|commands| {
                    let mut matches = commands.iter().filter(|c| c["name"] == expected);
                    matches.next().is_some_and(|c| c["source"] == source)
                        && matches.next().is_none()
                })
        {
            return Err(RpiError::Protocol.into());
        }
        Ok(())
    }

    pub(in super::super) fn resource_prompt(&self, text: &str) -> Result<Zeroizing<String>> {
        let Some(r) = &self.selected else {
            return Ok(Zeroizing::new(text.into()));
        };
        if !r.matches(text) || !self.rpc.images.is_empty() {
            return Err(RpiError::State.into());
        }
        Ok(Zeroizing::new(format!(
            "/{}{}",
            name(r),
            &text[r.command().len()..]
        )))
    }

    // The native expansion is private. Match it again against the saved
    // history without publishing it or duplicating RPi's argument parser.
    pub(in super::super) fn expanded_prompt(&mut self, msg: &Value) -> Result<()> {
        let Some(selected) = &self.selected else {
            return Ok(());
        };
        let content = &msg["content"];
        let text = content
            .as_str()
            .or_else(|| {
                content
                    .as_array()
                    .filter(|a| a.len() == 1 && a[0]["type"] == "text")?[0]["text"]
                    .as_str()
            })
            .ok_or(RpiError::Protocol)?;
        if !crate::infrastructure::coding::valid_prompt(text)
            || text == self.prompt.as_str()
            || (selected.kind == Kind::Skill
                && !text.starts_with(&format!("<skill name=\"{}\" ", selected.name)))
        {
            return Err(RpiError::Protocol.into());
        }
        self.prompt = Zeroizing::new(text.to_owned());
        Ok(())
    }
}
