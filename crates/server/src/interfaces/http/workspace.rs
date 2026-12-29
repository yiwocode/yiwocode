//! Strict form decoding. Cursors only describe order, never access.
use super::{Result, response::Reply};
use crate::{
    application::login::workspace::{GitChange, GitSelection, Page, Query, SearchMode},
    domain::{authorization::WorkspaceId, workspace::valid_path},
};
use data_encoding::BASE64URL_NOPAD;
use serde_json::json;
use yiwocode_protocol::error::ErrorCode::InvalidArgument;

pub(super) fn route(path: &str) -> Option<(WorkspaceId, &str)> {
    let (id, resource) = path.strip_prefix("workspaces/")?.split_once('/')?;
    matches!(
        resource,
        "tree" | "file" | "search" | "git/status" | "git/diff" | "git/branches"
    )
    .then_some((WorkspaceId::decode(id)?, resource))
}

pub(super) fn form(value: &str) -> Result<String> {
    let mut bytes = value.bytes();
    let mut decoded = Vec::new();
    while let Some(b) = bytes.next() {
        decoded.push(match b {
            b'+' => b' ',
            b'%' => {
                let mut digit = || {
                    bytes
                        .next()
                        .and_then(|v| char::from(v).to_digit(16))
                        .ok_or(InvalidArgument)
                };
                (digit()? * 16 + digit()?) as u8
            }
            _ => b,
        });
    }
    String::from_utf8(decoded).map_err(|_| InvalidArgument)
}

pub(super) fn decode(resource: &str, query: Option<&str>) -> Result<Query> {
    if resource == "git/branches" {
        return query
            .is_none()
            .then_some(Query::Branches)
            .ok_or(InvalidArgument);
    }
    if resource == "git/status" {
        return query
            .is_none()
            .then_some(Query::Git(None))
            .ok_or(InvalidArgument);
    }
    if resource == "git/diff" {
        let (mut path, mut staged) = (None, None);
        for pair in query.ok_or(InvalidArgument)?.split('&') {
            match pair.split_once('=') {
                Some(("scope", "staged")) if staged.is_none() => staged = Some(true),
                Some(("scope", "worktree")) if staged.is_none() => staged = Some(false),
                Some(("path", raw)) if path.is_none() => {
                    let name = form(raw)?;
                    if !valid_path(&name) {
                        return Err(InvalidArgument);
                    }
                    path = Some(name);
                }
                _ => return Err(InvalidArgument),
            }
        }
        return Ok(Query::Git(Some(GitSelection {
            staged: staged.ok_or(InvalidArgument)?,
            path: path.ok_or(InvalidArgument)?,
        })));
    }
    let (mut needle, mut mode) = (None, None);
    let (mut path, mut after, mut offset, mut limit) = (None, None, None, None);
    for pair in query.into_iter().flat_map(|q| q.split('&')) {
        let (key, value) = pair.split_once('=').ok_or(InvalidArgument)?;
        let number = || {
            if !value.bytes().all(|b| b.is_ascii_digit()) {
                return Err(InvalidArgument);
            }
            value.parse::<u64>().map_err(|_| InvalidArgument)
        };
        match key {
            "path" if path.is_none() => {
                let relative = form(value)?;
                path = Some(
                    valid_path(&relative)
                        .then_some(relative)
                        .ok_or(InvalidArgument)?,
                );
            }
            "mode" if resource == "search" && mode.is_none() => {
                mode = Some(match value {
                    "content" => SearchMode::Content,
                    "path" => SearchMode::Path,
                    "name" => SearchMode::Name,
                    _ => return Err(InvalidArgument),
                })
            }
            "q" if resource == "search" && needle.is_none() => needle = Some(form(value)?),
            "limit" if limit.is_none() => {
                limit = Some(usize::try_from(number()?).map_err(|_| InvalidArgument)?)
            }
            "offset" if resource == "file" && offset.is_none() => offset = Some(number()?),
            "cursor" if matches!(resource, "tree" | "search") && after.is_none() => {
                let bytes = BASE64URL_NOPAD
                    .decode(value.as_bytes())
                    .map_err(|_| InvalidArgument)?;
                let name = String::from_utf8(bytes).map_err(|_| InvalidArgument)?;
                if (resource == "tree" && name.contains('/')) || !valid_path(&name) {
                    return Err(InvalidArgument);
                }
                after = Some(name);
            }
            _ => return Err(InvalidArgument),
        }
    }
    Ok(match resource {
        "search" => Query::Search {
            mode: mode.unwrap_or(SearchMode::Content),
            path: path.unwrap_or_default(),
            needle: needle.ok_or(InvalidArgument)?,
            after,
            limit: limit.unwrap_or(50),
        },
        "tree" => Query::Tree {
            path: path.unwrap_or_default(),
            after,
            limit: limit.unwrap_or(50),
        },
        "file" => Query::File {
            path: path.ok_or(InvalidArgument)?,
            offset: offset.unwrap_or(0),
            limit: limit.unwrap_or(16384),
        },
        _ => return Err(InvalidArgument),
    })
}

pub(super) fn changes(list: Vec<GitChange>) -> Vec<serde_json::Value> {
    list.into_iter()
        .map(|entry| {
            let mut item = json!({"path":entry.path,"change":entry.change,"digest":entry.digest});
            if let Some(old) = entry.original {
                item["originalPath"] = json!(old);
            }
            item
        })
        .collect()
}

pub(super) fn reply(page: Page) -> Reply {
    let data = match page {
        Page::Branches(branches) => {
            let items = branches
                .into_iter()
                .map(|(branch, oid, busy)| json!({"branch":branch,"expectedOid":oid,"busy":busy}))
                .collect::<Vec<_>>();
            json!({"items":items})
        }
        Page::GitStatus {
            revision,
            head,
            branch,
            staged,
            changes: working,
        } => {
            json!({"revision":revision,"head":head,"branch":branch,"staged":changes(staged),"changes":changes(working)})
        }
        Page::GitDiff {
            revision,
            selected,
            patch,
        } => {
            let scope = if selected.staged {
                "staged"
            } else {
                "worktree"
            };
            let mut reply = json!({"revision":revision,"scope":scope,"path":selected.path,"binary":patch.is_none()});
            if let Some(text) = patch {
                reply["patch"] = json!(text);
            }
            reply
        }
        Page::Matches { hits, next } => {
            let items: Vec<_> = hits
                .into_iter()
                .map(|(path, offset)| json!({"path":path,"offset":offset}))
                .collect();
            json!({"items":items,"nextCursor":next.map(|n|BASE64URL_NOPAD.encode(n.as_bytes()))})
        }
        Page::Tree { entries, next } => {
            let items: Vec<_> = entries
                .into_iter()
                .map(|(name, dir)| {
                    json!({
                        "name":name,"kind":if dir {"directory"} else {"file"}
                    })
                })
                .collect();
            json!({"items":items,"nextCursor":next.map(|n|BASE64URL_NOPAD.encode(n.as_bytes()))})
        }
        Page::Text {
            size,
            offset,
            text,
            first_line,
            previous_offset,
        } => {
            let end = offset + text.len() as u64;
            json!({"kind":"text","firstLine":first_line,"previousOffset":previous_offset,"size":size,"offset":offset,"text":text,"nextOffset":(end<size).then_some(end)})
        }
        Page::Binary { size } => json!({"kind":"binary","size":size}),
    };
    Reply::new(data.to_string())
}
