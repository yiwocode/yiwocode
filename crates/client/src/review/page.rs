//! Decode a page only for the exact operation and range that requested it.
use super::{Query, cursor_ok, valid};
use crate::Error;
use serde::{Deserialize, Serialize};
use yiwocode_protocol::{VERSION, http};

#[derive(Serialize)]
#[serde(untagged)]
pub(crate) enum Page {
    Tree(List<Entry>),
    Search(List<Hit>),
    File(File),
    Changes(List<Evidence>),
    Status(Status),
    Diff(Diff),
    Reports(Vec<Reported>, bool),
}

#[derive(Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct List<T> {
    pub items: Vec<T>,
    pub next_cursor: Option<String>,
}
#[derive(Deserialize, Serialize)]
pub(crate) struct Entry {
    pub name: String,
    pub kind: String,
}
#[derive(Deserialize, Serialize)]
pub(crate) struct Hit {
    pub path: String,
    pub offset: u64,
}

#[derive(Serialize)]
#[serde(
    tag = "kind",
    rename_all = "camelCase",
    rename_all_fields = "camelCase"
)]
pub(crate) enum File {
    Binary {
        size: u64,
    },
    Text {
        size: u64,
        offset: u64,
        text: String,
        next_offset: Option<u64>,
    },
}
#[derive(Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Evidence {
    pub seq: u64,
    pub path: String,
    pub source: String,
    pub evidence: Vec<String>,
    pub fixture: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub binding_id: Option<String>,
}
#[derive(Clone, Deserialize, Serialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Change {
    pub path: String,
    pub change: String,
    pub digest: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub original_path: Option<String>,
}
#[derive(Deserialize, Serialize)]
pub(crate) struct Status {
    pub revision: u64,
    pub branch: Option<String>,
    pub head: Option<String>,
    pub staged: Vec<Change>,
    pub changes: Vec<Change>,
}
#[derive(Serialize)]
pub(crate) struct Reported {
    pub seq: u64,
    pub turn: String,
    pub path: String,
    pub patch: String,
}

#[derive(Deserialize, Serialize)]
pub(crate) struct Diff {
    #[serde(skip)]
    pub report: Vec<Reported>,
    pub revision: u64,
    pub path: String,
    pub scope: String,
    pub binary: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[serde(default, deserialize_with = "present")]
    pub patch: Option<String>,
}

// Absence is distinct from a supplied null or a field from the other variant.
fn present<'de, D, T>(d: D) -> Result<Option<T>, D::Error>
where
    D: serde::Deserializer<'de>,
    T: Deserialize<'de>,
{
    T::deserialize(d).map(Some)
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct WireFile {
    kind: String,
    size: u64,
    #[serde(default, deserialize_with = "present")]
    offset: Option<u64>,
    #[serde(default, deserialize_with = "present")]
    text: Option<String>,
    #[serde(default, deserialize_with = "present")]
    next_offset: Option<Option<u64>>,
}

impl WireFile {
    fn project(self) -> Result<File, Error> {
        let size = self.size;
        match (self.kind.as_str(), self.offset, self.text, self.next_offset) {
            ("binary", None, None, None) => Ok(File::Binary { size }),
            ("text", Some(offset), Some(text), Some(next_offset)) => Ok(File::Text {
                size,
                offset,
                text,
                next_offset,
            }),
            _ => Err(Error::Protocol),
        }
    }
}

fn check(ok: bool) -> Result<(), Error> {
    ok.then_some(()).ok_or(Error::Protocol)
}
fn hash(v: &str, len: usize) -> bool {
    v.len() == len
        && v.bytes()
            .all(|b| b.is_ascii_digit() || matches!(b, b'a'..=b'f'))
}
impl<T> List<T> {
    fn check(&self, before: &Option<String>) -> Result<(), Error> {
        check(
            self.items.len() <= 50
                && self
                    .next_cursor
                    .as_ref()
                    .is_none_or(|v| cursor_ok(v) && Some(v) != before.as_ref()),
        )
    }
}
impl Evidence {
    fn check(&self, after: u64) -> Result<(), Error> {
        let mut tool = false;
        let mut external = false;
        check(valid(&self.path) && self.seq > after && (1..=3).contains(&self.evidence.len()))?;
        for part in &self.evidence {
            match part.as_str() {
                "toolReport" => tool = true,
                "external" => external = true,
                "workspace" => (),
                _ => return Err(Error::Protocol),
            }
        }
        let source = match (tool, external) {
            (true, false) => "toolReported",
            (false, true) => "external",
            _ => "unknown",
        };
        check(
            self.source == source
                && match &self.binding_id {
                    Some(id) => source == "toolReported" && !id.is_empty() && id.len() <= 256,
                    None => source != "toolReported",
                },
        )
    }
}
impl Query {
    fn reports(&self, raw: &[u8]) -> Result<Page, Error> {
        #[derive(Deserialize)]
        struct Reports {
            items: Vec<Turn>,
            partial: bool,
        }
        #[derive(Deserialize)]
        #[serde(rename_all = "camelCase")]
        struct Turn {
            turn_id: String,
            binding_id: String,
            seq: u64,
            source: String,
            files: Vec<Patch>,
        }
        #[derive(Deserialize)]
        struct Patch {
            path: String,
            patch: String,
        }
        let response: Reports = http::decode(VERSION, raw)?;
        check(response.items.len() <= 8)?;
        let mut files = vec![];
        for row in response.items {
            check(
                row.source == "toolReported"
                    && hash(&row.turn_id, 32)
                    && hash(&row.binding_id, 32)
                    && row.files.len() <= 64
                    && row.seq > 0,
            )?;
            for file in row.files {
                check(
                    valid(&file.path) && file.patch.len() <= 262144 && !file.patch.contains('\0'),
                )?;
                files.push(Reported {
                    seq: row.seq,
                    turn: row.turn_id.clone(),
                    path: file.path,
                    patch: file.patch,
                });
            }
        }
        if let Self::Report {
            seq, path, turn, ..
        } = self
        {
            files.retain(|f| f.seq == *seq && &f.turn == turn);
            let file = files
                .iter_mut()
                .find(|f| &f.path == path)
                .ok_or(Error::Conflict)?;
            return Ok(Page::Diff(Diff {
                revision: *seq,
                path: path.clone(),
                scope: format!("Codex #{:.6}", turn),
                binary: false,
                patch: Some(std::mem::take(&mut file.patch)),
                report: files,
            }));
        }
        Ok(Page::Reports(files, response.partial))
    }

    pub(super) fn decode(&self, raw: &[u8]) -> Result<Page, Error> {
        Ok(match self {
            Self::Tree { path, cursor } => {
                let page: List<Entry> = http::decode(VERSION, raw)?;
                page.check(cursor)?;
                for item in &page.items {
                    check(
                        valid(&item.name)
                            && !item.name.contains('/')
                            && matches!(item.kind.as_str(), "directory" | "file")
                            && (path.is_empty() || valid(&format!("{path}/{}", item.name))),
                    )?;
                }
                Page::Tree(page)
            }
            Self::Search { path, cursor, .. } => {
                let page: List<Hit> = http::decode(VERSION, raw)?;
                page.check(cursor)?;
                for item in &page.items {
                    check(
                        valid(&item.path)
                            && item.offset < 262144
                            && (path.is_empty()
                                || item
                                    .path
                                    .strip_prefix(path)
                                    .is_some_and(|suffix| suffix.starts_with('/'))),
                    )?;
                }
                Page::Search(page)
            }
            Self::Read {
                offset: requested, ..
            } => {
                let file = http::decode::<WireFile>(VERSION, raw)?.project()?;
                if let File::Text {
                    size,
                    offset,
                    text,
                    next_offset,
                } = &file
                {
                    let end = offset
                        .checked_add(text.len() as u64)
                        .ok_or(Error::Protocol)?;
                    check(
                        offset == requested
                            && text.len() <= 16384
                            && !text.contains('\0')
                            && end <= *size
                            && (end == *size || !text.is_empty())
                            && *next_offset == (end < *size).then_some(end),
                    )?;
                }
                Page::File(file)
            }
            Self::Changes { cursor } => {
                let page: List<Evidence> = http::decode(VERSION, raw)?;
                let before = cursor
                    .as_ref()
                    .map(|s| s.parse::<u64>())
                    .transpose()
                    .map_err(|_| Error::Protocol)?
                    .unwrap_or_default();
                check(
                    page.items.len() <= 512
                        && page.next_cursor.as_ref().is_none_or(|v| {
                            v.bytes().all(|b| b.is_ascii_digit())
                                && v.parse::<u64>().is_ok_and(|n| n > before)
                        }),
                )?;
                for item in &page.items {
                    item.check(before)?;
                }
                Page::Changes(page)
            }
            Self::Reports | Self::Report { .. } => self.reports(raw)?,
            Self::Status {} => {
                let status: Status = http::decode(VERSION, raw)?;
                check(
                    status.staged.len() + status.changes.len() <= 2048
                        && status.head.as_deref().is_none_or(|v| hash(v, 40))
                        && status.branch.as_deref().is_none_or(valid),
                )?;
                for item in status.staged.iter().chain(&status.changes) {
                    check(
                        valid(&item.path)
                            && item.original_path.as_deref().is_none_or(valid)
                            && hash(&item.digest, 64)
                            && matches!(
                                item.change.as_str(),
                                "M" | "A" | "D" | "T" | "R" | "C" | "?"
                            ),
                    )?;
                }
                Page::Status(status)
            }
            Self::Diff {
                path,
                scope,
                revision,
            } => {
                let diff: Diff = http::decode(VERSION, raw)?;
                check(
                    &diff.path == path
                        && &diff.scope == scope
                        && match &diff.patch {
                            Some(p) => !diff.binary && p.len() <= 1024 * 1024 && !p.contains('\0'),
                            None => diff.binary,
                        },
                )?;
                if &diff.revision != revision {
                    return Err(Error::Conflict);
                }
                Page::Diff(diff)
            }
        })
    }
}

#[test]
fn reject_shifted_pages_and_patch_confusion() {
    let read = Query::Read {
        path: "a".into(),
        offset: 4,
    };
    assert!(
        read.decode(br#"{"kind":"text","size":9,"offset":4,"text":"x","nextOffset":4}"#)
            .is_err()
    );
    assert!(
        read.decode(br#"{"kind":"binary","size":9,"text":"private"}"#)
            .is_err()
    );
    let diff = Query::Diff {
        path: "a".into(),
        scope: "staged".into(),
        revision: 1,
    };
    assert!(matches!(
        diff.decode(br#"{"revision":2,"path":"a","scope":"staged","binary":true}"#),
        Err(Error::Conflict)
    ));
    assert!(
        diff.decode(br#"{"revision":1,"path":"b","scope":"staged","binary":true}"#)
            .is_err()
    );
}

#[test]
fn review_optional_extensions_never_reach_output() {
    let tree=Query::root().decode(br#"{"items":[{"kind":"file","name":"x","hint":"private"}],"nextCursor":null,"extension":true}"#).unwrap();
    assert_eq!(
        serde_json::to_value(tree).unwrap(),
        serde_json::json!({"items":[{"kind":"file","name":"x"}],"nextCursor":null})
    );
    let read = Query::Read {
        path: "x".into(),
        offset: 0,
    };
    let binary = read
        .decode(br#"{"kind":"binary","size":8,"extension":"private"}"#)
        .unwrap();
    assert_eq!(
        serde_json::to_value(binary).unwrap(),
        serde_json::json!({"kind":"binary","size":8})
    );
}

#[test]
fn review_file_kind_must_be_named() {
    let read = Query::Read {
        path: "x".into(),
        offset: 0,
    };
    assert!(read.decode(br#"{"kind":0,"size":8}"#).is_err());
    assert!(
        read.decode(br#"{"kind":"binary","offset":0,"size":8}"#)
            .is_err()
    );
}
