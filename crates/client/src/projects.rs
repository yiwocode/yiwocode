//! Register approved service-relative directories without placing paths in argv.
use crate::{
    Error, auth,
    prompt::Prompts,
    sessions::{id, key, output},
    wire::Wire,
};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::{collections::HashSet, ffi::OsString};
use yiwocode_protocol::http;

#[derive(Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
struct Project {
    id: String,
    name: String,
    workspace_id: String,
    revision: u64,
    acl_revision: u64,
}

fn valid_name(name: &str) -> bool {
    !name.trim().is_empty() && name.chars().count() <= 128 && !name.chars().any(char::is_control)
}

impl Project {
    fn validate(&self) -> Result<(), Error> {
        if !id(&self.id)
            || !id(&self.workspace_id)
            || !valid_name(&self.name)
            || ![self.revision, self.acl_revision]
                .into_iter()
                .all(|rev| (1..=9_007_199_254_740_991).contains(&rev))
        {
            return Err(Error::Protocol);
        }
        Ok(())
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Page {
    items: Vec<Project>,
    next_cursor: Option<String>,
}

async fn list(wire: &Wire, token: &str, prompts: &mut Prompts) -> Result<Value, Error> {
    let mut projects = Vec::new();
    let mut seen = HashSet::new();
    let mut path = String::from("projects?limit=100");
    for _ in 0..32 {
        prompts.check().await?;
        let raw = wire.request(&path, None, Some(token), 200).await?;
        let page: Page = http::decode(1, &raw)?;
        if page.items.len() > 100
            || page.next_cursor.is_some()
                && page.items.last().map(|p| &p.id) != page.next_cursor.as_ref()
        {
            return Err(Error::Protocol);
        }
        for row in page.items {
            row.validate()?;
            if !seen.insert(row.id.clone()) {
                return Err(Error::Protocol);
            }
            projects.push(row);
        }
        let Some(cursor) = page.next_cursor else {
            return Ok(json!({"items":projects}));
        };
        path = format!("projects?limit=100&cursor={cursor}");
    }
    Err(Error::Protocol)
}

pub(crate) fn run(args: impl Iterator<Item = OsString>) -> Result<(), Error> {
    let strings = args
        .map(|a| a.into_string().map_err(|_| Error::ProjectUsage))
        .collect::<Result<Vec<_>, _>>()?;
    let args: Vec<_> = strings.iter().map(String::as_str).collect();
    let machine = args.last() == Some(&"--json");
    let args = args.strip_suffix(&["--json"]).unwrap_or(&args);
    let (args, target) = match args {
        [rest @ .., "--server", name] => (rest, Some(*name)),
        _ => (args, None),
    };
    let registration = match args {
        ["list"] => None,
        ["register", "--name", name, "--key", request] if valid_name(name) && key(request) => {
            Some((*name, *request))
        }
        _ => return Err(Error::ProjectUsage),
    };
    let result = auth::once(target, async |wire, token, prompts| {
        let Some((name, request)) = registration else {
            return list(wire, token, prompts).await;
        };
        let root = prompts.ask("Relative directory: ").await?;
        if root.is_empty() {
            return Err(Error::ProjectUsage);
        }
        prompts.check().await?;
        let body = json!({"name":name,"root":root.as_str()});
        let raw = wire
            .exchange(
                "projects",
                Some(body.to_string()),
                Some(token),
                201,
                Some(request),
            )
            .await?;
        let project: Project = http::decode(1, &raw)?;
        project.validate()?;
        if project.name != name {
            return Err(Error::Protocol);
        }
        Ok(serde_json::to_value(project)?)
    })?;
    output(&result, machine)
}
