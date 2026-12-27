//! Resolve only the host's local WASM UI extensions. The workspace never
//! supplies a manifest, native library, package command or MCP configuration.
use super::{Command, Path, PathBuf, Result, RpiError, Value, fs};
use std::collections::BTreeSet;
use zeroize::Zeroizing;

pub(super) fn config(path: &Path) -> Result<Value> {
    if fs::metadata(path)?.len() > 1_048_576 {
        return Err(RpiError::Limit.into());
    }
    let bytes = Zeroizing::new(fs::read(path)?);
    let bytes = bytes.strip_prefix(&[0xef, 0xbb, 0xbf]).unwrap_or(&bytes);
    Ok(yiwocode_protocol::checked_json(bytes).map_err(RpiError::from)?)
}

fn module(entry: &Path) -> Result<Option<PathBuf>> {
    let manifest = if entry.is_dir() {
        entry.join("rpi-extension.json")
    } else if entry.extension().is_some_and(|x| x == "wasm") {
        let Some(path) = entry
            .ancestors()
            .skip(1)
            .take(2)
            .map(|dir| dir.join("rpi-extension.json"))
            .find(|p| p.is_file())
        else {
            return Ok(None);
        };
        path
    } else {
        return Ok(None);
    };
    if !manifest.is_file() {
        return Ok(None);
    }
    let spec = config(&manifest)?;
    let Some(name) = spec["wasm"].as_str() else {
        return Ok(None);
    };
    if spec["rpiAbi"] != 1
        || !spec["capabilities"]
            .as_array()
            .is_some_and(|items| !items.is_empty() && items.iter().all(|s| s == "ui"))
    {
        return Ok(None);
    }
    if !(1..=2).contains(&name.split('/').count())
        || name.split('/').any(|p| matches!(p, "" | "." | ".."))
    {
        return Ok(None);
    }
    let file = manifest.parent().ok_or(RpiError::State)?.join(name);
    let nearest = file
        .ancestors()
        .skip(1)
        .take(2)
        .map(|dir| dir.join("rpi-extension.json"))
        .find(|p| p.is_file());
    if nearest.as_ref() != Some(&manifest)
        || manifest.canonicalize()? != manifest
        || !file.is_file()
        || file.canonicalize()? != file
    {
        return Ok(None);
    }
    Ok(
        (file.extension().is_some_and(|x| x == "wasm") && (entry.is_dir() || entry == file))
            .then_some(file),
    )
}

pub(super) struct Selection {
    pub tools: Vec<String>,
    pub mcp: bool,
    entries: BTreeSet<PathBuf>,
    exclude: Vec<String>,
}

pub(super) fn selection(agent: &Path, config: &Value) -> Result<Selection> {
    let mut tools = super::settings::tools(config)?;
    let mut entries = BTreeSet::new();
    let mut exclude = Vec::new();
    let mut mcp = agent.join("mcp.json").try_exists()?;

    if let Some(patterns) = config.get("extensions") {
        for entry in patterns.as_array().ok_or(RpiError::State)? {
            let value = entry.as_str().ok_or(RpiError::State)?;
            if let Some(pattern) = value.strip_prefix(['-', '!']) {
                // A complex exclusion must never accidentally opt a plugin in.
                if pattern == "builtin:mcp" || pattern.contains(['*', '?', '[', '{']) {
                    mcp = false;
                }
                if pattern.contains(['*', '?', '[', '{']) {
                    tools.retain(|n| n != "codemode" && n != "tool_search");
                }
                if pattern == "builtin:codemode" {
                    tools.retain(|n| n != "codemode");
                }
                if pattern == "builtin:tool-search" {
                    tools.retain(|n| n != "tool_search");
                }
                if !pattern.starts_with("builtin:") {
                    exclude.push(pattern.to_owned());
                }
            } else {
                entries.insert(agent.join(value.trim_start_matches('+')));
            }
        }
    }
    let mcp = mcp
        && tools
            .iter()
            .any(|n| n == "mcp" || n.starts_with("mcp__") || n == "codemode" || n == "tool_search");
    Ok(Selection {
        tools,
        mcp,
        entries,
        exclude,
    })
}

pub(super) fn configure(
    cmd: &mut Command,
    agent: &Path,
    scratch: &Path,
    config: &Value,
) -> Result<bool> {
    let Selection {
        tools,
        mcp,
        mut entries,
        exclude,
    } = selection(agent, config)?;
    let installed = agent.join("extensions");
    if installed.is_dir() {
        for entry in fs::read_dir(&installed)? {
            entries.insert(entry?.path());
        }
    }
    if mcp {
        cmd.args(["-e", "builtin:mcp"]);
    } else {
        cmd.arg("--no-mcp");
    }
    for (tool, builtin) in [
        ("codemode", "builtin:codemode"),
        ("tool_search", "builtin:tool-search"),
    ] {
        if tools.iter().any(|n| n == tool) {
            cmd.args(["-e", builtin]);
        }
    }
    if tools.is_empty() {
        cmd.arg("--no-tools");
    } else {
        cmd.arg("--tools").arg(tools.join(","));
    }
    let mut added = BTreeSet::new();
    for entry in entries {
        if let Some(file) = module(&entry)?
            && !exclude.iter().any(|pattern| {
                pattern.contains(['*', '?', '[', '{'])
                    || file.ends_with(pattern)
                    || entry.ends_with(pattern)
                    || file.starts_with(agent.join(pattern))
            })
            && added.insert(file.canonicalize()?)
        {
            // Load a private snapshot. The host consults the nearest manifest
            // again when it instantiates a WASM module.
            let dir = scratch.join(format!("ui-{}", added.len()));
            super::data::create_directory(&dir)?;
            let target = dir.join("ui.wasm");
            fs::copy(file, &target)?;
            fs::write(
                dir.join("rpi-extension.json"),
                r#"{"wasm":"ui.wasm","rpiAbi":1,"capabilities":["ui"]}"#,
            )?;
            cmd.arg("-e").arg(target);
        }
    }
    Ok(tools.iter().any(|n| n == "bash"))
}

#[test]
fn module_cannot_change_manifest_at_load_time() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../build/tmp")
        .join(format!("manifest-{}", std::process::id()));
    fs::create_dir_all(root.join("dist")).unwrap();
    let home = super::Private(root.canonicalize().unwrap());
    let dir = &home.0;
    let file = dir.join("dist/ui.wasm");
    fs::write(&file, []).unwrap();
    for name in ["dist/../dist/ui.wasm", "../ui.wasm", "dist/ui.wasm"] {
        fs::write(
            dir.join("rpi-extension.json"),
            serde_json::json!({"wasm":name,"rpiAbi":1,"capabilities":["ui"]}).to_string(),
        )
        .unwrap();
        assert_eq!(module(dir).unwrap().is_some(), name == "dist/ui.wasm");
    }
    fs::write(
        dir.join("dist/rpi-extension.json"),
        r#"{"wasm":"ui.wasm","rpiAbi":1,"capabilities":["fs"]}"#,
    )
    .unwrap();
    assert!(module(dir).unwrap().is_none());
    assert!(module(&file).unwrap().is_none());
}
