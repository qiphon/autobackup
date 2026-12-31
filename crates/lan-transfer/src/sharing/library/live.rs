//! The host supplies local directory handles. Only fresh, pair-scoped IDs go on the wire.
use super::*;
use futures_util::future::BoxFuture;
use std::collections::VecDeque;

pub const PAGE: usize = 60;

#[derive(Clone, Serialize, Deserialize)]
pub struct Root {
    pub kind: Kind,
    pub name: String,
    pub key: String,
}

#[derive(Default, Clone, Serialize, Deserialize)]
pub(crate) struct Saved {
    photos: bool,
    files: bool,
    roots: Vec<Root>,
}

#[derive(Deserialize)]
pub struct Child {
    pub key: String,
    pub name: String,
    pub bytes: u64,
    pub folder: bool,
    #[serde(default)]
    pub video: bool,
    #[serde(default)]
    pub thumbnail: bool,
}

#[derive(Deserialize)]
pub struct Listing {
    pub items: Vec<Child>,
    pub next: Option<u32>,
}

pub trait Provider: Send + Sync {
    fn list(
        &self,
        root: Root,
        directory: String,
        offset: u32,
    ) -> BoxFuture<'_, Result<Listing, String>>;
    fn thumbnail(&self, _root: Root, _item: String) -> BoxFuture<'_, Result<Vec<u8>, String>> {
        Box::pin(async { Err(MISSING.into()) })
    }
    /// Some document providers return a fresh temporary file on every open.
    /// Those files may be read but never cached, prefetched or kept open.
    fn stable_identity(&self, _root: &Root) -> bool {
        true
    }
    /// Opt in to short-lived descriptor reuse only if this rechecks the
    /// root boundary, current permissions and stable identity on every read.
    fn metadata(
        &self,
        _root: Root,
        _item: String,
    ) -> Option<BoxFuture<'_, Result<std::fs::Metadata, String>>> {
        None
    }
    fn open(&self, root: Root, item: String) -> BoxFuture<'_, Result<File, String>>;
}

#[derive(Deserialize, Serialize)]
pub struct Page {
    pub items: Vec<Item>,
    pub next: Option<u32>,
}

#[derive(Clone)]
pub(super) enum Content {
    Staged(Arc<Mutex<File>>),
    Root(Root),
    Child { root: String, key: String },
}

struct Cached {
    parent: String,
    root: String,
    offset: u32,
    rows: Vec<Entry>,
}

#[derive(Default)]
pub(super) struct Pages(VecDeque<Cached>);

impl Library {
    pub(crate) fn restore(saved: Saved) -> Self {
        let mut library = Self {
            photos: saved.photos.then(Vec::new),
            files: saved.files.then(Vec::new),
            ..Self::default()
        };
        for root in saved.roots {
            if let Some(rows) = library.section(root.kind) {
                rows.push(root_entry(root));
            }
        }
        library
    }

    pub(super) fn persist(&mut self, sharing: &Sharing, id: Option<&str>) -> Result<(), String> {
        let mut roots = Vec::new();
        let mut active = Vec::new();
        for entry in self.photos.iter().chain(&self.files).flatten() {
            if let Content::Root(root) = &entry.content {
                roots.push(root.clone());
                active.push(&entry.meta.id);
            }
        }
        self.pages.0.retain(|p| active.contains(&&p.root));
        self.handles = Default::default();
        if let Some(id) = id {
            sharing.remember_library(
                id,
                Saved {
                    photos: self.photos.is_some(),
                    files: self.files.is_some(),
                    roots,
                },
            )?;
        }
        Ok(())
    }

    pub(super) fn child(&self, id: &str) -> Option<&Entry> {
        self.pages
            .0
            .iter()
            .rev()
            .flat_map(|p| &p.rows)
            .find(|e| e.meta.id == id)
    }

    pub(super) fn location(&self, entry: &Entry) -> Option<(String, Root, String)> {
        match &entry.content {
            Content::Root(root) => Some((entry.meta.id.clone(), root.clone(), String::new())),
            Content::Child { root, key } => {
                let Content::Root(source) = &self.find(root)?.content else {
                    return None;
                };
                Some((root.clone(), source.clone(), key.clone()))
            }
            Content::Staged(_) => None,
        }
    }

    pub(super) fn cache(
        &mut self,
        parent: String,
        root: String,
        offset: u32,
        list: Listing,
    ) -> Page {
        let old = self
            .pages
            .0
            .iter()
            .position(|p| p.parent == parent && p.offset == offset)
            .and_then(|i| self.pages.0.remove(i));
        let rows: Vec<_> = list
            .items
            .into_iter()
            .filter_map(|row| {
                let name = display_name(&row.name)?;
                let id = old
                    .as_ref()
                    .and_then(|page| {
                        page.rows.iter().find(|entry| {
                            matches!(&entry.content, Content::Child {key,..} if key == &row.key)
                                && entry.meta.bytes == row.bytes
                                && entry.meta.name == name
                                && entry.meta.folder == row.folder
                        })
                    })
                    .map_or_else(random_token, |entry| entry.meta.id.clone());
                Some(Entry {
                    meta: Item {
                        id,
                        name,
                        bytes: row.bytes,
                        folder: row.folder,
                        video: row.video,
                        thumbnail: row.thumbnail,
                    },
                    content: Content::Child {
                        root: root.clone(),
                        key: row.key,
                    },
                })
            })
            .collect();
        let items = rows.iter().map(|e| e.meta.clone()).collect();
        // Bound metadata independently of the size of the user's library.
        if self.pages.0.len() >= 128 {
            self.pages.0.pop_front();
        }
        self.pages.0.push_back(Cached {
            parent,
            root,
            offset,
            rows,
        });
        Page {
            items,
            next: list.next,
        }
    }
}

fn display_name(name: &str) -> Option<String> {
    safe_name(&name.replace(|c: char| c.is_control() || r#"/\:*?"<>|"#.contains(c), "_"))
}

fn root_entry(root: Root) -> Entry {
    Entry {
        meta: Item {
            id: random_token(),
            name: root.name.clone(),
            bytes: 0,
            folder: true,
            video: false,
            thumbnail: false,
        },
        content: Content::Root(root),
    }
}

impl Sharing {
    pub fn set_library_provider(&self, provider: Arc<dyn Provider>) {
        let _ = self.library_provider.set(provider);
    }

    pub async fn library_add_root(&self, link: &str, mut root: Root) -> Result<Catalog, String> {
        root.name = display_name(&root.name).ok_or("文件夹名称无效。")?;
        let mut peers = self.peers.lock().await;
        let peer = peers.get_mut(link).ok_or(CLOSED)?;
        let library = &mut peer.library;
        let kind = root.kind;
        let was_off = library.section(kind).is_none();
        let rows = library.section(kind).get_or_insert_with(Vec::new);
        if rows
            .iter()
            .any(|e| matches!(&e.content,Content::Root(r) if r.key == root.key))
        {
            return Ok(library.catalog());
        }
        if rows.len() >= LIMIT {
            return Err("共享项目过多。".into());
        }
        rows.push(root_entry(root));
        if let Err(e) = library.persist(self, peer.trust_id.as_deref()) {
            if was_off {
                *library.section(kind) = None;
            } else if let Some(rows) = library.section(kind) {
                rows.pop();
            }
            return Err(e);
        }
        library.revision += 1;
        Ok(library.catalog())
    }

    pub async fn library_page(&self, link: &str, id: &str, offset: u32) -> Result<Page, String> {
        if !valid_id(id) {
            return Err(MISSING.into());
        }
        let bytes = self
            .query_library(
                link,
                Query::Page {
                    id: id.into(),
                    offset,
                },
            )
            .await?;
        let page: Page = serde_json::from_slice(&bytes).map_err(|_| FAILED)?;
        if page.items.len() > PAGE
            || !page.items.iter().all(Item::valid)
            || page.next.is_some_and(|n| n <= offset)
        {
            return Err(FAILED.into());
        }
        Ok(page)
    }
}
