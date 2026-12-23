//! Register approved service-relative directories without placing paths in argv.
use crate::{
    Error, auth,
    prompt::Prompts,
    sessions::{id, key, output},
    wire::Wire,
};
use crate::{directory::Directory, presentation::text as tr, prompt};
use serde::{Deserialize, Serialize};
use serde_json::json;
use std::{collections::HashSet, ffi::OsString};
use yiwocode_protocol::http;

#[derive(Clone, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct Project {
    pub id: String,
    pub name: String,
    pub workspace_id: String,
    revision: u64,
    acl_revision: u64,
}

pub(super) fn valid_name(name: &str) -> bool {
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

pub(super) async fn list(
    wire: &Wire,
    token: &str,
    prompts: &mut Prompts,
) -> Result<Vec<Project>, Error> {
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
            return Ok(projects);
        };
        path = format!("projects?limit=100&cursor={cursor}");
    }
    Err(Error::Protocol)
}

pub(super) async fn for_session(
    wire: &Wire,
    token: &str,
    prompts: &mut Prompts,
    session: &crate::sessions::Summary,
) -> Result<Project, Error> {
    let mut matches = list(wire, token, prompts).await?.into_iter().filter(|p| {
        match session.project_id.as_ref() {
            Some(id) => p.id == *id,
            None => p.workspace_id == session.workspace_id,
        }
    });
    let project = matches.next().ok_or(Error::Missing)?;
    if matches.next().is_some() {
        return Err(Error::Conflict);
    }
    Ok(project)
}

pub(super) async fn resolve(
    wire: &Wire,
    token: &str,
    prompts: &mut Prompts,
    name: Option<&str>,
) -> Result<Project, Error> {
    let saved = if name.is_none() {
        Directory::open()?.project(wire, None)?
    } else {
        None
    };
    let projects = list(wire, token, prompts).await?;
    let mut rows = projects
        .into_iter()
        .filter(|p| match (name, saved.as_deref()) {
            (Some(value), _) if id(value) => p.id == value,
            (Some(value), _) => p.name == value,
            (None, Some(id)) => p.id == id,
            (None, None) => true,
        });
    let item = rows.next().ok_or(Error::Missing)?;
    if rows.next().is_some() {
        return Err(Error::Ambiguous);
    }
    Ok(item)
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
    let interactive = !machine && prompt::interactive();
    if let ["open", name] = args
        && interactive
    {
        return crate::tui::open(target, crate::tui::Resource::Project(name));
    }
    if let ["use", name] = args
        && interactive
    {
        let selected = auth::once(target, async |wire, token, prompts| {
            let project = resolve(wire, token, prompts, Some(name)).await?;
            Directory::open()?.project(wire, Some(&project.id))?;
            Ok(project.id)
        })?;
        println!("{}  {selected}", tr("Selected", "已选项目"));
        return Ok(());
    }
    let registration = match args {
        ["list"] => None,
        ["register", "--name", name, "--key", request] if valid_name(name) && key(request) => {
            Some((*name, Some(*request)))
        }
        ["register", name] | ["register", "--name", name]
            if interactive && valid_name(name) && !name.starts_with('-') =>
        {
            Some((*name, None))
        }
        ["register", name, "--key", request] if interactive && valid_name(name) && key(request) => {
            Some((*name, Some(*request)))
        }
        _ => return Err(Error::ProjectUsage),
    };
    let result = auth::once(target, async |wire, token, prompts| {
        let Some((name, request)) = registration else {
            return Ok(json!({"items":list(wire, token, prompts).await?}));
        };
        if interactive
            && wire
                .readiness(token)
                .await?
                .is_some_and(|s| !s.project_root_configured)
        {
            return Err(Error::NoRoot);
        }
        let root = prompts
            .path(tr("Relative directory: ", "相对目录："), machine)
            .await?;
        if root.is_empty() {
            return Err(Error::ProjectUsage);
        }
        prompts.check().await?;
        let generated;
        let request = if let Some(key) = request {
            key
        } else {
            generated = prompt::request_id()?;
            &generated
        };
        let project = wire.register_project(token, name, &root, request).await?;
        Ok(serde_json::to_value(project)?)
    })?;
    if interactive && registration.is_none() {
        return crate::sessions::brief(&result, "name", tr("Projects", "项目"));
    }
    output(&result, machine)
}

impl Wire {
    pub(super) async fn register_project(
        &self,
        token: &str,
        name: &str,
        root: &str,
        request: &str,
    ) -> Result<Project, Error> {
        let body = json!({"name":name,"root":root});
        let raw = self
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
        Ok(project)
    }
}
