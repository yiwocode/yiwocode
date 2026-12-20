//! Strict form decoding. Cursors only describe order, never access.
use super::{Result, response::Reply};
use crate::{
    application::login::workspace::{Page, Query},
    domain::{authorization::WorkspaceId, workspace::valid_path},
};
use data_encoding::BASE64URL_NOPAD;
use serde_json::json;
use yiwocode_protocol::error::ErrorCode::InvalidArgument;

pub(super) fn route(path: &str) -> Option<(WorkspaceId, &str)> {
    let (id, resource) = path.strip_prefix("workspaces/")?.split_once('/')?;
    matches!(resource, "tree" | "file" | "search").then_some((WorkspaceId::decode(id)?, resource))
}

fn form(value: &str) -> Result<String> {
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
    let mut needle = None;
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

pub(super) fn reply(page: Page) -> Reply {
    let data = match page {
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
        Page::Text { size, offset, text } => {
            let end = offset + text.len() as u64;
            json!({"kind":"text","size":size,"offset":offset,"text":text,"nextOffset":(end<size).then_some(end)})
        }
        Page::Binary { size } => json!({"kind":"binary","size":size}),
    };
    Reply::new(data.to_string())
}
