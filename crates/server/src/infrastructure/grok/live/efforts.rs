//! Project only model-specific effort choices. The CLI's current authenticated
//! model list is authoritative. A cache entry cannot add a model or an account.
use super::history;
use crate::domain::native::Model;
use serde::Deserialize;
use std::{collections::BTreeMap, fs, io::Read};
use zeroize::Zeroizing;

#[derive(Deserialize)]
struct Menu {
    models: BTreeMap<String, Entry>,
}

#[derive(Deserialize)]
struct Entry {
    info: Info,
}

#[derive(Deserialize)]
struct Info {
    id: String,
    model: String,
    supports_reasoning_effort: Option<bool>,
    reasoning_efforts: Option<Vec<Level>>,
}

#[derive(Deserialize)]
struct Level {
    id: String,
    value: String,
}

fn menu() -> Option<Menu> {
    let root = history::root().ok()?;
    let login = root.join("auth.json").symlink_metadata().ok()?;
    let path = root.join("models_cache.json");
    let meta = path.symlink_metadata().ok()?;
    if !meta.is_file()
        || !history::direct(&path).ok()?
        || meta.modified().ok()? < login.modified().ok()?
    {
        return None;
    }
    // Skip unrelated configuration fields during deserialization. Never log
    // or return native bytes, including on parsing failure.
    const LIMIT: u64 = 1024 * 1024;
    let mut bytes = Zeroizing::new(Vec::new());
    fs::File::open(path)
        .ok()?
        .take(LIMIT + 1)
        .read_to_end(&mut bytes)
        .ok()?;
    if bytes.len() as u64 > LIMIT {
        return None;
    }
    serde_json::from_slice(&bytes).ok()
}

impl Menu {
    fn apply(&self, models: &mut [Model]) {
        for target in models {
            let Some(Entry { info }) = self.models.get(&target.id) else {
                continue;
            };
            if target.id != info.id
                || target.id != info.model
                || info.supports_reasoning_effort == Some(false)
            {
                continue;
            }
            for level in info.reasoning_efforts.iter().flatten() {
                // Aliases may differ from the wire value recorded in history.
                if level.value == level.id
                    && yiwocode_protocol::native::grok_effort(&level.id)
                    && !target.efforts.contains(&level.id)
                {
                    target.efforts.push(level.id.clone());
                }
            }
        }
    }
}

pub(super) fn enrich(models: &mut [Model]) {
    if let Some(menu) = menu() {
        menu.apply(models);
    }
}

#[test]
fn grok_efforts_never_expand_the_host_catalog_or_cross_model_boundaries() {
    let menu: Menu = serde_json::from_value(serde_json::json!({"models":{
        "one":{"info":{"id":"one","model":"one","reasoning_efforts":[
            {"id":"high","value":"high"},{"id":"high","value":"high"},
            {"id":"other","value":"low"},{"id":"--option","value":"--option"}]}},
        "two":{"info":{"id":"one","model":"two","reasoning_efforts":[{"id":"low","value":"low"}]}},
        "three":{"info":{"id":"three","model":"three","reasoning_efforts":[]}}
    }}))
    .unwrap();
    let mut models = super::process::catalog(b"* one\n- two", None).unwrap();
    menu.apply(&mut models);
    assert_eq!(models.len(), 2);
    assert_eq!(models[0].efforts, ["default", "high"]);
    assert_eq!(models[1].efforts, ["default"]);
}
