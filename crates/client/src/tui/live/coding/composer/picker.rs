//! Source-specific paths. Project queries never select device data. Device
//! browsing and reads are local and bounded, outside the async executor.
use super::{
    Access, Context, Error, Event, Item, Key, Prompts, Source, Upload, capabilities, command_id,
    local, workspace,
};
use crate::{
    inputs::visible,
    review::{File, Page, Query},
    tui::screen::clean,
};
use std::path::Path;
use unicode_segmentation::UnicodeSegmentation;

pub(in crate::tui::live::coding) struct Picker {
    pub allow_device: bool,
    pub device: bool,
    pub native: bool,
    pub query: String,
    pub index: usize,
    pub paths: Vec<String>,
    pub staged: Context,
    workspace: String,
    tree: Option<(String, Vec<String>)>,
    changed: bool,
}

fn selectable(path: &str) -> bool {
    visible(path)
        && !path
            .split(['/', '\\'])
            .any(|s| s.eq_ignore_ascii_case(".git"))
}

fn browse(query: &str) -> Result<Vec<String>, Error> {
    #[cfg(windows)]
    if query.starts_with(['\\', '/']) || query.char_indices().any(|(i, c)| c == ':' && i != 1) {
        return Err(Error::FileUsage);
    }
    let path = Path::new(query);
    let dir = if query.ends_with(std::path::is_separator) {
        path
    } else {
        path.parent().unwrap_or(Path::new("."))
    };
    let dir = if dir.as_os_str().is_empty() {
        Path::new(".")
    } else {
        dir
    };
    let mut paths = Vec::new();
    for entry in std::fs::read_dir(dir)?.take(1024) {
        let entry = entry?;
        let kind = entry.file_type()?;
        if !kind.is_dir() && !kind.is_file() {
            continue;
        }
        let file = if dir == Path::new(".") && !query.starts_with('.') {
            entry.file_name().into()
        } else {
            entry.path()
        };
        let Some(mut name) = file.to_str().map(str::to_owned) else {
            continue;
        };
        if !selectable(&name) || !name.starts_with(query) {
            continue;
        }
        if kind.is_dir() {
            name.push(std::path::MAIN_SEPARATOR)
        }
        paths.push(name);
    }
    paths.sort();
    Ok(paths)
}

fn sample(data: &str) -> String {
    clean(
        &data
            .chars()
            .take(96)
            .collect::<String>()
            .replace(['\n', '\r', '\t'], " "),
    )
}

impl Picker {
    pub(super) async fn open(
        access: &Access<'_>,
        ctx: &Context,
        device: bool,
        allow_device: bool,
    ) -> Result<Self, Error> {
        if device && !allow_device {
            return Err(Error::Status(422));
        }
        let mut picker = Self {
            allow_device,
            device,
            native: false,
            query: String::new(),
            index: 0,
            paths: Vec::new(),
            staged: ctx.clone(),
            workspace: workspace(access).await?,
            tree: None,
            changed: false,
        };
        picker.search(access).await?;
        Ok(picker)
    }

    async fn search(&mut self, access: &Access<'_>) -> Result<(), Error> {
        self.native = false;
        self.index = 0;
        self.paths.clear();
        if !selectable(&self.query) {
            return Err(Error::FileUsage);
        }
        if self.device {
            let query = self.query.clone();
            self.paths = tokio::task::spawn_blocking(move || browse(&query))
                .await
                .map_err(Error::LocalWorker)??;
            return Ok(());
        }
        let (prefix, filter) = self
            .query
            .rsplit_once('/')
            .unwrap_or(("", self.query.as_str()));
        if self.tree.as_ref().is_none_or(|(dir, _)| dir != prefix) {
            // Keep just one directory while filtering. Exact paths remain
            // usable beyond the bounded suggestion window.
            let mut paths = Vec::new();
            let mut cursor = None;
            for _ in 0..8 {
                let query = Query::Tree {
                    path: prefix.to_owned(),
                    cursor,
                };
                let Page::Tree(page) = query
                    .load(access.wire, access.token, &self.workspace)
                    .await?
                else {
                    return Err(Error::Protocol);
                };
                for entry in page.items {
                    if !selectable(&entry.name) {
                        continue;
                    }
                    let mut path = if prefix.is_empty() {
                        entry.name
                    } else {
                        format!("{prefix}/{}", entry.name)
                    };
                    if entry.kind == "directory" {
                        path.push('/')
                    }
                    paths.push(path);
                }
                cursor = page.next_cursor;
                if cursor.is_none() {
                    break;
                }
            }
            self.tree = Some((prefix.to_owned(), paths));
        }
        let lower = filter.to_lowercase();
        if let Some((_, paths)) = &self.tree {
            let offset = if prefix.is_empty() {
                0
            } else {
                prefix.len() + 1
            };
            self.paths.extend(
                paths
                    .iter()
                    .filter(|p| p[offset..].to_lowercase().contains(&lower))
                    .cloned(),
            )
        }
        self.paths
            .sort_by_key(|s| (s != &self.query, s.ends_with('/'), s.to_lowercase()));
        if (3..=256).contains(&lower.len()) && self.paths.len() < 10 {
            let query = Query::Search {
                mode: None,
                path: prefix.into(),
                q: filter.into(),
                cursor: None,
            };
            let Page::Search(page) = query
                .load(access.wire, access.token, &self.workspace)
                .await?
            else {
                return Err(Error::Protocol);
            };
            for item in page.items {
                if selectable(&item.path) && !self.paths.contains(&item.path) {
                    self.paths.push(item.path);
                }
            }
        }
        Ok(())
    }

    pub(super) fn checked(&self, path: &str) -> Option<usize> {
        self.staged
            .items
            .iter()
            .position(|item| item.device() == self.device && item.path == path)
    }

    async fn select(
        &mut self,
        access: &Access<'_>,
        path: String,
        prompts: &mut Prompts,
    ) -> Result<(), Error> {
        if !selectable(&path) {
            return Err(Error::FileUsage);
        }
        let item = if self.device {
            let file = local(&path).await?;
            let info = file.info()?;
            let sample = if info.media_type == "text/plain" {
                sample(std::str::from_utf8(&file.data).map_err(|_| Error::FileUsage)?)
            } else {
                let models = capabilities(access, &self.workspace, prompts).await?;
                let model = match &self.staged.turn_model {
                    Some(id) => models.iter().find(|m| &m.id == id),
                    None => models.first(),
                };
                if info.media_type != "image/png"
                    || !model.is_some_and(|m| m.inputs.iter().any(|s| s == "image"))
                {
                    return Err(Error::Status(422));
                }
                "PNG".into()
            };
            Item {
                path,
                source: Source::Device {
                    key: command_id()?,
                    upload: Upload::Pending,
                },
                info,
                sample,
            }
        } else {
            let mut item = if self.native {
                access.claude_reference(&path).await?
            } else {
                access
                    .references(&[&path])
                    .await?
                    .pop()
                    .ok_or(Error::Protocol)?
            };
            let query = Query::Read { path, offset: 0 };
            let Page::File(File::Text { size, text, .. }) = query
                .load(access.wire, access.token, &self.workspace)
                .await?
            else {
                return Err(Error::FileUsage);
            };
            if size != item.info.size as u64 {
                return Err(Error::Conflict);
            }
            item.sample = sample(&text);
            access
                .verify_references(std::slice::from_ref(&item))
                .await?;
            item
        };
        self.staged.push(item)?;
        self.changed = true;
        Ok(())
    }

    pub(super) async fn input(
        &mut self,
        access: &Access<'_>,
        key: Key,
        event: Event,
        prompts: &mut Prompts,
    ) -> Result<Option<Context>, Error> {
        match key {
            Key::Up => self.index = self.index.saturating_sub(1),
            Key::Down => self.index = (self.index + 1).min(self.paths.len().saturating_sub(1)),
            Key::Tab if super::super::claude(access.state) => {
                if self.query.trim().is_empty() || self.query.chars().count() > 128 {
                    return Err(Error::FileUsage);
                }
                self.native = true;
                self.index = 0;
                self.changed = false;
                self.paths.clear();
                self.paths = access.claude_suggestions(&self.query).await?;
            }
            Key::Tab if self.allow_device => {
                self.device = !self.device;
                self.changed = false;
                self.query.clear();
                self.search(access).await?;
            }

            Key::Backspace => {
                if let Some((start, _)) = self.query.grapheme_indices(true).next_back() {
                    self.query.truncate(start);
                }
                self.search(access).await?;
            }
            Key::Char(' ')
                if !self.query.is_empty()
                    && self.paths.iter().any(|p| {
                        p.strip_prefix(&self.query)
                            .is_some_and(|s| s.starts_with(' '))
                    }) =>
            {
                self.query.push(' ');
                self.changed = false;
                self.search(access).await?;
            }
            Key::Enter | Key::Char(' ') => {
                if key != Key::Enter || !self.changed {
                    let path = self
                        .paths
                        .get(self.index)
                        .cloned()
                        .unwrap_or_else(|| self.query.clone());
                    if path.is_empty() || self.native && self.paths.is_empty() {
                        return Err(Error::FileUsage);
                    }
                    if path.ends_with('/') || self.device && path.ends_with(std::path::is_separator)
                    {
                        self.query = path;
                        self.search(access).await?;
                        return Ok(None);
                    }
                    if let Some(i) = self.checked(&path) {
                        if key != Key::Enter {
                            if matches!(
                                self.staged.items[i].upload(),
                                Some(Upload::Stored(_) | Upload::Unknown)
                            ) {
                                return Err(Error::Conflict);
                            }
                            self.staged.items.remove(i);
                            self.changed = true;
                        }
                    } else {
                        self.select(access, path, prompts).await?;
                    }
                }
                if key == Key::Enter {
                    self.staged.audience = Some(access.audience().await?);
                    return Ok(Some(std::mem::take(&mut self.staged)));
                }
            }
            _ => {
                let part = match event {
                    Event::Key(k) => match k.code {
                        Key::Char(c) => c.to_string(),
                        _ => return Ok(None),
                    },
                    Event::Paste(text) => text,
                    _ => return Ok(None),
                };
                if !visible(&part) || self.query.len() + part.len() > 4096 {
                    return Err(Error::FileUsage);
                }
                self.changed = false;
                self.query.push_str(&part);
                self.search(access).await?;
            }
        }
        Ok(None)
    }
}

#[test]
fn metadata_paths_and_terminal_controls_are_not_candidates() {
    for path in [
        ".git",
        "src/.Git/config",
        "src/.git",
        "src\\.git\\config",
        "a\u{202e}b",
        "a\x1bb",
    ] {
        assert!(!selectable(path));
    }
    assert!(selectable("src/.gitignore"));
    assert_eq!(sample("a\x1b]52;unsafe\x07\n"), "a�]52;unsafe� ");
}
