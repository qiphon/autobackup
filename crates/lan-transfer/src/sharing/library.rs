//! Selected items belong to one live pairing. Nothing is published to the
//! browser room, and no filesystem path crosses the wire or the IPC boundary.
use super::*;
mod live;
pub(crate) use live::Saved;
pub use live::{Child, Listing, PAGE, Page, Provider, Root};
use live::{Content, Pages};
mod video;
use crate::{MAX_BYTES, Record, safe_name, valid_id};
use ring::rand::{SecureRandom, SystemRandom};
use std::{io::SeekFrom, path::Path as FsPath, time::SystemTime};
use tokio::{
    fs::File,
    io::{AsyncReadExt, AsyncSeekExt, AsyncWriteExt},
};
pub use video::Video;

const BLOCK: usize = 1024 * 1024;
const LIMIT: usize = 512;
const CLOSED: &str = "连接或共享已关闭。";
const MISSING: &str = "文件已移除或对方已停止同步。";
const FAILED: &str = "无法读取共享内容，请检查连接。";
const STORAGE: &str = "无法保存文件，请检查剩余空间。";

#[derive(Clone, Copy, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum Kind {
    Photos,
    Files,
}

#[derive(Clone, Serialize, Deserialize)]
pub struct Item {
    pub id: String,
    pub name: String,
    pub bytes: u64,
    #[serde(default)]
    pub folder: bool,
    #[serde(default)]
    pub video: bool,
    #[serde(default)]
    pub thumbnail: bool,
}

#[derive(Serialize, Deserialize)]
pub struct Catalog {
    pub revision: u64,
    pub photos: Option<Vec<Item>>,
    pub files: Option<Vec<Item>>,
}

struct Entry {
    meta: Item,
    content: Content,
}

struct Pending {
    kind: Kind,
    entry: Entry,
}

#[derive(Default)]
pub(super) struct Library {
    revision: u64,
    photos: Option<Vec<Entry>>,
    files: Option<Vec<Entry>>,
    pending: Option<Pending>,
    pages: Pages,
}

pub fn is_video(name: &str) -> bool {
    video::mime(name).is_some()
}

fn photo(name: &str) -> bool {
    name.rsplit_once('.').is_some_and(|(_, ext)| {
        matches!(
            ext.to_ascii_lowercase().as_str(),
            "jpg"
                | "jpeg"
                | "png"
                | "webp"
                | "gif"
                | "bmp"
                | "avif"
                | "heic"
                | "heif"
                | "dng"
                | "tif"
                | "tiff"
        )
    })
}

impl Library {
    fn section(&mut self, kind: Kind) -> &mut Option<Vec<Entry>> {
        match kind {
            Kind::Photos => &mut self.photos,
            Kind::Files => &mut self.files,
        }
    }

    fn catalog(&self) -> Catalog {
        let entries = |items: &Vec<Entry>| items.iter().map(|item| item.meta.clone()).collect();
        Catalog {
            revision: self.revision,
            photos: self.photos.as_ref().map(entries),
            files: self.files.as_ref().map(entries),
        }
    }

    fn find(&self, id: &str) -> Option<&Entry> {
        self.photos
            .iter()
            .chain(self.files.iter())
            .flatten()
            .find(|row| row.meta.id == id)
            .or_else(|| self.child(id))
    }
}

impl Sharing {
    pub async fn local_library(&self, link: &str) -> Result<Catalog, String> {
        Ok(self
            .peers
            .lock()
            .await
            .get(link)
            .ok_or(CLOSED)?
            .library
            .catalog())
    }

    pub async fn library_set(
        &self,
        link: &str,
        kind: Kind,
        enabled: bool,
    ) -> Result<Catalog, String> {
        let mut peers = self.peers.lock().await;
        let peer = peers.get_mut(link).ok_or(CLOSED)?;
        let library = &mut peer.library;
        if library.section(kind).is_some() != enabled {
            *library.section(kind) = enabled.then(Vec::new);
            library.pending.take_if(|p| p.kind == kind);
            library.revision += 1;
            if let Err(e) = library.persist(self, peer.trust_id.as_deref()) {
                if enabled {
                    *library.section(kind) = None;
                }
                return Err(e);
            }
        }
        Ok(library.catalog())
    }

    pub async fn library_remove(&self, link: &str, id: &str) -> Result<Catalog, String> {
        let mut peers = self.peers.lock().await;
        let peer = peers.get_mut(link).ok_or(CLOSED)?;
        let library = &mut peer.library;
        for rows in [&mut library.photos, &mut library.files]
            .into_iter()
            .flatten()
        {
            rows.retain(|row| row.meta.id != id);
        }
        library.revision += 1;
        library.persist(self, peer.trust_id.as_deref())?;
        Ok(library.catalog())
    }

    pub async fn library_begin(
        &self,
        link: &str,
        kind: Kind,
        cache: &FsPath,
        name: &str,
        bytes: u64,
    ) -> Result<String, String> {
        let name = safe_name(name).ok_or("文件名无效。")?;
        if bytes > MAX_BYTES {
            return Err("单个文件不能超过 10 GiB。".into());
        }
        if kind == Kind::Photos && !photo(&name) && !is_video(&name) {
            return Err("同步相册只能选择图片和视频。".into());
        }
        tokio::fs::create_dir_all(cache)
            .await
            .map_err(|_| STORAGE)?;
        // An unnamed file is removed on revocation, disconnect or process exit.
        let file = File::from_std(tempfile::tempfile_in(cache).map_err(|_| STORAGE)?);
        let mut peers = self.peers.lock().await;
        let library = &mut peers.get_mut(link).ok_or(CLOSED)?.library;
        if library.section(kind).as_ref().ok_or(CLOSED)?.len() >= LIMIT {
            return Err("每类最多共享 512 项，请先移除部分内容。".into());
        }
        let id = random_token();
        library.pending = Some(Pending {
            kind,
            entry: Entry {
                meta: Item {
                    id: id.clone(),
                    thumbnail: false,
                    video: is_video(&name),
                    folder: false,
                    name,
                    bytes,
                },
                content: Content::Staged(Arc::new(Mutex::new(file))),
            },
        });
        Ok(id)
    }

    async fn pending_item(&self, id: &str) -> Result<(Arc<Mutex<File>>, u64), String> {
        let peers = self.peers.lock().await;
        let item = peers
            .values()
            .filter_map(|peer| peer.library.pending.as_ref())
            .find(|p| p.entry.meta.id == id)
            .ok_or(CLOSED)?;
        let Content::Staged(file) = &item.entry.content else {
            return Err(CLOSED.into());
        };
        Ok((file.clone(), item.entry.meta.bytes))
    }

    pub async fn library_append(&self, id: &str, offset: u64, data: &[u8]) -> Result<(), String> {
        let (file, size) = self.pending_item(id).await?;
        let mut file = file.lock().await;
        if data.is_empty()
            || data.len() > BLOCK
            || offset > size
            || data.len() as u64 > size - offset
            || file.stream_position().await.map_err(|_| STORAGE)? != offset
        {
            return Err("文件分片无效。".into());
        }
        file.write_all(data).await.map_err(|_| STORAGE.to_owned())
    }

    pub async fn library_finish(&self, id: &str, cancel: bool) -> Result<(), String> {
        let (file, size) = self.pending_item(id).await?;
        let mut file = file.lock().await;
        if !cancel {
            file.flush().await.map_err(|_| STORAGE)?;
            if file.stream_position().await.map_err(|_| STORAGE)? != size {
                return Err("文件不完整，请重新选择。".into());
            }
        }
        let mut peers = self.peers.lock().await;
        let library = peers
            .values_mut()
            .map(|peer| &mut peer.library)
            .find(|lib| lib.pending.as_ref().is_some_and(|p| p.entry.meta.id == id))
            .ok_or(CLOSED)?;
        let pending = library.pending.take().ok_or(CLOSED)?;
        if !cancel {
            library
                .section(pending.kind)
                .as_mut()
                .ok_or(CLOSED)?
                .push(pending.entry);
            library.revision += 1;
        }
        Ok(())
    }
}

#[derive(Serialize, Deserialize)]
enum Query {
    List(Option<u64>),
    Info(String),
    Thumbnail(String),
    Page { id: String, offset: u32 },
    Read { id: String, offset: u64 },
}

// Separate keys per grant and direction. Bind each answer to the exact
// authenticated request, including its random nonce and byte offset.
fn key(secret: &[u8; 32], grant: &str, reply: bool) -> LessSafeKey {
    let mut mac = Hmac::<Sha256>::new_from_slice(secret).expect("session key");
    mac.update(b"autobackup/library/v1");
    mac.update(&[u8::from(reply)]);
    mac.update(grant.as_bytes());
    LessSafeKey::new(
        UnboundKey::new(&CHACHA20_POLY1305, &mac.finalize().into_bytes()).expect("32 bytes"),
    )
}

fn seal(key: LessSafeKey, aad: &[u8], mut body: Vec<u8>) -> Option<Vec<u8>> {
    let mut nonce = [0; 12];
    SystemRandom::new().fill(&mut nonce).ok()?;
    key.seal_in_place_append_tag(
        Nonce::assume_unique_for_key(nonce),
        Aad::from(aad),
        &mut body,
    )
    .ok()?;
    body.extend_from_slice(&nonce);
    Some(body)
}

fn open(key: LessSafeKey, aad: &[u8], mut body: Vec<u8>) -> Option<Vec<u8>> {
    let len = body.len().checked_sub(12)?;
    let nonce = Nonce::try_assume_unique_for_key(&body[len..]).ok()?;
    let plain = key
        .open_in_place(nonce, Aad::from(aad), &mut body[..len])
        .ok()?;
    let size = plain.len();
    body.truncate(size);
    Some(body)
}

pub(crate) async fn serve(
    State(receiver): State<Receiver>,
    ConnectInfo(source): ConnectInfo<SocketAddr>,
    Path(token): Path<String>,
    body: Bytes,
) -> Result<impl axum::response::IntoResponse, HttpError> {
    let denied = (StatusCode::FORBIDDEN, "共享请求无效");
    let gone = (StatusCode::GONE, MISSING);
    authorized(&receiver, &receiver.token)?;
    let sharing = receiver.sharing.as_ref().ok_or(denied)?;
    let _slot = receiver
        .slots
        .try_acquire()
        .map_err(|_| (StatusCode::TOO_MANY_REQUESTS, "设备繁忙"))?;
    let peers = sharing.peers.lock().await;
    let peer = peers
        .values()
        .find(|peer| peer.grant == token)
        .ok_or(denied)?;
    let link = &peer.device.link;
    if invite_url(link).and_then(|url| url.host_str()?.parse::<IpAddr>().ok()) != Some(source.ip())
    {
        return Err(denied);
    }
    let secret = peer.key;
    let plain = open(key(&secret, &token, false), &[], body.to_vec()).ok_or(denied)?;
    let query: Query = serde_json::from_slice(&plain).map_err(|_| denied)?;
    let library = &peer.library;
    let response = match query {
        Query::List(revision) => {
            let changed = revision != Some(library.revision);
            serde_json::to_vec(&changed.then(|| library.catalog())).map_err(|_| gone)?
        }
        Query::Page { id, offset } => {
            let entry = library.find(&id).filter(|e| e.meta.folder).ok_or(gone)?;
            let (root_id, root, directory) = library.location(entry).ok_or(gone)?;
            let link = link.clone();
            drop(peers);
            let list = sharing
                .library_provider
                .get()
                .ok_or(gone)?
                .list(root, directory, offset)
                .await
                .map_err(|_| gone)?;
            authorized(&receiver, &receiver.token)?;
            let mut peers = sharing.peers.lock().await;
            let library = &mut peers.get_mut(&link).ok_or(gone)?.library;
            library.find(&root_id).ok_or(gone)?;
            serde_json::to_vec(&library.cache(id, root_id, offset, list)).map_err(|_| gone)?
        }
        Query::Thumbnail(id) => {
            let entry = library
                .find(&id)
                .filter(|e| e.meta.thumbnail && !e.meta.folder)
                .ok_or(gone)?;
            let (_, root, key) = library.location(entry).ok_or(gone)?;
            let link = link.clone();
            drop(peers);
            let data = sharing
                .library_provider
                .get()
                .ok_or(gone)?
                .thumbnail(root, key)
                .await
                .map_err(|_| gone)?;
            authorized(&receiver, &receiver.token)?;
            sharing
                .peers
                .lock()
                .await
                .get(&link)
                .and_then(|p| p.library.find(&id))
                .ok_or(gone)?;
            if data.len() > BLOCK {
                return Err(gone);
            }
            data
        }
        Query::Info(id) => {
            serde_json::to_vec(&library.find(&id).ok_or(gone)?.meta).map_err(|_| gone)?
        }
        Query::Read { id, offset } => {
            let entry = library.find(&id).ok_or(gone)?;
            let count = entry
                .meta
                .bytes
                .checked_sub(offset)
                .ok_or(gone)?
                .min(BLOCK as u64);
            if entry.meta.folder {
                return Err(gone);
            }
            let staged = match &entry.content {
                Content::Staged(f) => Some(f.clone()),
                _ => None,
            };
            let location = library.location(entry);
            let link = link.clone();
            drop(peers);
            let mut bytes = vec![0; count as usize];
            let file = if let Some((_, root, item)) = location {
                let file = sharing
                    .library_provider
                    .get()
                    .ok_or(gone)?
                    .open(root, item)
                    .await
                    .map_err(|_| gone)?;
                Arc::new(Mutex::new(file))
            } else {
                staged.ok_or(gone)?
            };
            let mut file = file.lock().await;
            file.seek(SeekFrom::Start(offset)).await.map_err(|_| gone)?;
            file.read_exact(&mut bytes).await.map_err(|_| gone)?;
            // Recheck after waiting for disk I/O. No more blocks after revocation.
            authorized(&receiver, &receiver.token)?;
            sharing
                .peers
                .lock()
                .await
                .get(&link)
                .and_then(|p| p.library.find(&id))
                .ok_or(gone)?;
            receiver
                .traffic
                .fetch_add(count, std::sync::atomic::Ordering::Relaxed);
            bytes
        }
    };
    let encrypted = seal(key(&secret, &token, true), &body, response).ok_or(denied)?;
    Ok(([("cache-control", "no-store")], encrypted))
}

impl Sharing {
    async fn query_library(&self, link: &str, request: Query) -> Result<Vec<u8>, String> {
        let secret = self.screen_key(link).await?;
        let grant = link.rsplit('/').next().ok_or(CLOSED)?;
        let data = serde_json::to_vec(&request).map_err(|_| FAILED)?;
        let sealed = seal(key(&secret, grant, false), &[], data).ok_or(FAILED)?;
        let mut response = self
            .client()?
            .post(format!("{link}/library"))
            .body(sealed.clone())
            .timeout(Duration::from_secs(15))
            .send()
            .await
            .map_err(|_| FAILED)?;
        match response.status().as_u16() {
            200 => (),
            404 | 405 => return Err("对方版本暂不支持相册和文件同步。".into()),
            403 | 410 => return Err(MISSING.into()),
            _ => return Err(FAILED.into()),
        }
        let mut bytes = Vec::new();
        while let Some(chunk) = response.chunk().await.map_err(|_| FAILED)? {
            if bytes.len() + chunk.len() > BLOCK + 28 {
                return Err(FAILED.into());
            }
            bytes.extend_from_slice(&chunk);
        }
        if !self.peers.lock().await.contains_key(link) {
            return Err(CLOSED.into());
        }
        open(key(&secret, grant, true), &sealed, bytes).ok_or_else(|| FAILED.into())
    }

    pub async fn remote_library(
        &self,
        link: &str,
        revision: Option<u64>,
    ) -> Result<Option<Catalog>, String> {
        let bytes = self.query_library(link, Query::List(revision)).await?;
        let catalog: Option<Catalog> = serde_json::from_slice(&bytes).map_err(|_| FAILED)?;
        if let Some(list) = &catalog {
            for rows in [&list.photos, &list.files].into_iter().flatten() {
                if rows.len() > LIMIT || !rows.iter().all(Item::valid) {
                    return Err(FAILED.into());
                }
            }
        }
        Ok(catalog)
    }

    async fn library_info(&self, link: &str, id: &str) -> Result<Item, String> {
        if !valid_id(id) {
            return Err(MISSING.into());
        }
        let bytes = self.query_library(link, Query::Info(id.into())).await?;
        let meta: Item = serde_json::from_slice(&bytes).map_err(|_| FAILED)?;
        if !meta.valid() || meta.id != id || meta.folder {
            return Err(FAILED.into());
        }
        Ok(meta)
    }

    async fn copy_library(
        &self,
        link: &str,
        item: &Item,
        output: &mut (impl tokio::io::AsyncWrite + Unpin),
    ) -> Result<(), String> {
        let mut offset = 0;
        while offset < item.bytes {
            let data = self
                .query_library(
                    link,
                    Query::Read {
                        id: item.id.clone(),
                        offset,
                    },
                )
                .await?;
            if data.len() as u64 != (item.bytes - offset).min(BLOCK as u64) {
                return Err(FAILED.into());
            }
            output.write_all(&data).await.map_err(|_| STORAGE)?;
            offset += data.len() as u64;
            self.traffic
                .fetch_add(data.len() as u64, std::sync::atomic::Ordering::Relaxed);
        }
        output.flush().await.map_err(|_| STORAGE.into())
    }

    pub async fn library_thumbnail(&self, link: &str, id: &str) -> Result<Vec<u8>, String> {
        if !valid_id(id) {
            return Err(MISSING.into());
        }
        let data = self
            .query_library(link, Query::Thumbnail(id.into()))
            .await?;
        if !data.starts_with(&[0xff, 0xd8, 0xff]) {
            return Err(FAILED.into());
        }
        Ok(data)
    }

    pub async fn library_preview(&self, link: &str, id: &str) -> Result<Vec<u8>, String> {
        let meta = self.library_info(link, id).await?;
        if meta.bytes > 20 * 1024 * 1024 {
            return Err("文件超过 20 MiB，请保存后查看。".into());
        }
        let mut bytes = Vec::with_capacity(meta.bytes as usize);
        self.copy_library(link, &meta, &mut bytes).await?;
        Ok(bytes)
    }

    pub async fn library_save(
        &self,
        link: &str,
        id: &str,
        directory: &FsPath,
    ) -> Result<Record, String> {
        let item = self.library_info(link, id).await?;
        if item.bytes > MAX_BYTES {
            return Err("单个文件不能保存超过 10 GiB。".into());
        }
        tokio::fs::create_dir_all(directory)
            .await
            .map_err(|_| STORAGE)?;
        let temp = tempfile::tempdir_in(directory).map_err(|_| STORAGE)?;
        let mut file = File::create(temp.path().join("data"))
            .await
            .map_err(|_| STORAGE)?;
        self.copy_library(link, &item, &mut file).await?;
        file.sync_all().await.map_err(|_| STORAGE)?;
        drop(file);
        let record = Record {
            id: random_token(),
            name: item.name,
            bytes: item.bytes,
            received_at: SystemTime::now()
                .duration_since(SystemTime::UNIX_EPOCH)
                .unwrap_or_default()
                .as_secs(),
        };
        tokio::fs::write(
            temp.path().join("record.json"),
            serde_json::to_vec(&record).map_err(|_| STORAGE)?,
        )
        .await
        .map_err(|_| STORAGE)?;
        tokio::fs::rename(temp.path(), directory.join(&record.id))
            .await
            .map_err(|_| STORAGE)?;
        Ok(record)
    }
}

impl Item {
    fn valid(&self) -> bool {
        valid_id(&self.id)
            && safe_name(&self.name).as_ref() == Some(&self.name)
            && self.bytes < (1 << 53)
    }
}
