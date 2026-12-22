//! Validate resource identifiers before opening the protected login prompt.
use super::{Edit, Overrides};
use crate::{
    Error, auth,
    sessions::{id, key, output},
};
use serde_json::json;
use std::ffi::OsString;

enum Request<'a> {
    List(&'a str),
    Probe(&'a str),
    Preview(&'a str, Overrides),
    Save(&'a str, Edit, &'a str),
}

fn parse<'a>(args: &[&'a str]) -> Result<Request<'a>, Error> {
    match args {
        ["list", project] if id(project) => Ok(Request::List(project)),
        ["probe", project] if id(project) => Ok(Request::Probe(project)),
        ["preview", sid, rest @ ..] if id(sid) => {
            let mut settings = Overrides::default();
            for pair in rest.chunks(2) {
                match pair {
                    ["--model", m] if settings.model.is_none() => {
                        settings.model = Some((*m).into())
                    }
                    ["--reasoning", r] if settings.reasoning.is_none() => {
                        settings.reasoning = Some((*r).into())
                    }
                    _ => return Err(Error::ProfileUsage),
                }
            }
            if !settings.valid() {
                return Err(Error::ProfileUsage);
            }
            Ok(Request::Preview(sid, settings))
        }
        [
            "save",
            project,
            alias,
            "--name",
            name,
            "--model",
            model,
            "--environment",
            env,
            "--key",
            k,
            rest @ ..,
        ] if id(project) && key(k) => {
            let revision = match rest {
                [] => None,
                ["--revision", n] => Some(n.parse().map_err(|_| Error::ProfileUsage)?),
                _ => return Err(Error::ProfileUsage),
            };
            let edit = Edit {
                alias: (*alias).into(),
                name: (*name).into(),
                model: (*model).into(),
                environment: (*env).into(),
                revision,
            };
            if !edit.valid() {
                return Err(Error::ProfileUsage);
            }
            Ok(Request::Save(project, edit, k))
        }
        _ => Err(Error::ProfileUsage),
    }
}

pub(crate) fn run(args: impl Iterator<Item = OsString>) -> Result<(), Error> {
    let strings = args
        .map(|a| a.into_string().map_err(|_| Error::ProfileUsage))
        .collect::<Result<Vec<_>, _>>()?;
    let args: Vec<_> = strings.iter().map(String::as_str).collect();
    let machine = args.last() == Some(&"--json");
    let args = args.strip_suffix(&["--json"]).unwrap_or(&args);
    let (args, name) = match args {
        [rest @ .., "--server", name] => (rest, Some(*name)),
        _ => (args, None),
    };
    let mut words = args.to_vec();
    let generated = if !machine
        && crate::prompt::interactive()
        && args.first() == Some(&"save")
        && !args.contains(&"--key")
    {
        Some(crate::git::unique()?)
    } else {
        None
    };
    if let Some(key) = &generated {
        let i = args
            .iter()
            .position(|s| *s == "--revision")
            .unwrap_or(args.len());
        words.splice(i..i, ["--key", key.as_str()]);
    }
    let request = parse(&words)?;
    let data = auth::once(name, async |wire, token, _| {
        if let Some(id) = &generated {
            crate::prompt::show_request(id)?;
        }
        Ok(match request {
            Request::List(project) => {
                json!({"items":wire.profiles(token,project).await?,"nextCursor":null})
            }
            Request::Probe(project) => {
                let probes = wire.probe(token, project).await?;
                let mut items = Vec::new();
                for report in probes {
                    let mut item = serde_json::to_value(&report)?;
                    item["guidance"] = json!(report.remedy.map(super::Remedy::help));
                    items.push(item);
                }
                json!({"items":items})
            }
            Request::Preview(sid, settings) => {
                serde_json::to_value(wire.preview(token, sid, &settings).await?)?
            }
            Request::Save(project, edit, k) => {
                serde_json::to_value(wire.save(token, project, &edit, k).await?)?
            }
        })
    })?;
    output(&data, machine)
}
