//! Selected items belong to one live pairing. Nothing is published to the
//! browser room, and no filesystem path crosses the wire or the IPC boundary.
use super::*;
mod live;
pub(crate) use live::Saved;
pub use live::{Child, Listing, PAGE, Page, Provider, Root};
use live::{Content, Pages};
mod read;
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
// Reserve the authentication tag and nonce in the original read allocation.
const OVERHEAD: usize = 16 + 12;
const LIMIT: usize = 512;
const CLOSED: &str = "连接或共享已关闭。";
const MISSING: &str = "文件已移除或对方已停止同步。";
const FAILED: &str = "无法读取共享内容，请检查连接。";
const BUSY: &str = "对方正忙，请稍后重试。";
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
    active: Instant,
    kind: Kind,
    entry: Entry,
}

// A copy borrows one strong reference for its entire lifetime, including
// while waiting for a permit. Dropping the future releases both automatically.
struct Transfers {
    reads: tokio::sync::Semaphore,
    retry: Mutex<()>,
}

impl Default for Transfers {
    fn default() -> Self {
        Self {
            reads: tokio::sync::Semaphore::new(2),
            retry: Mutex::default(),
        }
    }
}

#[derive(Default)]
pub(super) struct Library {
    revision: u64,
    photos: Option<Vec<Entry>>,
    files: Option<Vec<Entry>>,
    pending: Option<Pending>,
    pages: Pages,
    handles: read::Handles,
    transfers: Arc<Transfers>,
    busy: Option<Instant>,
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
    pub(super) fn transferring(&self) -> bool {
        Arc::strong_count(&self.transfers) > 1
            || self.pending.as_ref().is_some_and(|item| {
                item.active.elapsed() < Duration::from_secs(40)
                    || matches!(&item.entry.content, Content::Staged(file) if Arc::strong_count(file) > 1)
            })
    }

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
            active: Instant::now(),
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
        let mut peers = self.peers.lock().await;
        let item = peers
            .values_mut()
            .filter_map(|peer| peer.library.pending.as_mut())
            .find(|p| p.entry.meta.id == id)
            .ok_or(CLOSED)?;
        let Content::Staged(file) = &item.entry.content else {
            return Err(CLOSED.into());
        };
        item.active = Instant::now();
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
    Page {
        id: String,
        offset: u32,
    },
    Read {
        id: String,
        offset: u64,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        length: Option<u32>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        version: Option<read::Version>,
    },
}

// Additional fields are inside the encrypted Info reply. Older clients see
// an Item. Peers without the exact flag use the original offset-only protocol.
#[derive(Serialize, Deserialize)]
struct Info {
    #[serde(flatten)]
    item: Item,
    #[serde(default)]
    version: Option<read::Version>,
    #[serde(default)]
    serial: bool,
    #[serde(default)]
    exact: bool,
}

fn read_count(size: u64, offset: u64, length: Option<u32>) -> Option<usize> {
    let available = size.checked_sub(offset)?.min(BLOCK as u64);
    let count = length.map(u64::from).unwrap_or(available);
    (count > 0 && count <= available).then_some(count as usize)
}

impl Info {
    fn request(&self, offset: u64, count: usize) -> Query {
        Query::Read {
            id: self.item.id.clone(),
            offset,
            length: self.exact.then_some(count as u32),
            version: self.version,
        }
    }
}

fn mac(secret: &[u8; 32]) -> ring::hmac::Context {
    ring::hmac::Context::with_key(&ring::hmac::Key::new(ring::hmac::HMAC_SHA256, secret))
}

// Separate keys per grant and direction. Bind each answer to the exact
// authenticated request, including its random nonce and byte offset.
fn key(secret: &[u8; 32], grant: &str, reply: bool) -> LessSafeKey {
    let mut mac = mac(secret);
    mac.update(b"autobackup/library/v1");
    mac.update(&[u8::from(reply)]);
    mac.update(grant.as_bytes());
    LessSafeKey::new(UnboundKey::new(&CHACHA20_POLY1305, mac.sign().as_ref()).expect("32 bytes"))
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
            let entry = library.find(&id).ok_or(gone)?;
            let item = entry.meta.clone();
            let source = read::Source::new(entry, library, sharing).ok_or(gone)?;
            let serial = sharing.interactive() || receiver.slots.available_permits() < 2;
            let link = link.clone();
            drop(peers);
            let version = if source.stable_identity() {
                Some(source.version(&item, &secret).await.ok_or(gone)?)
            } else {
                None
            };
            authorized(&receiver, &receiver.token)?;
            sharing
                .peers
                .lock()
                .await
                .get(&link)
                .filter(|p| p.grant == token)
                .and_then(|p| p.library.find(&id))
                .ok_or(gone)?;
            serde_json::to_vec(&Info {
                item,
                version,
                exact: true,
                serial: serial || version.is_none(),
            })
            .map_err(|_| gone)?
        }
        Query::Read {
            id,
            offset,
            length,
            version,
        } => {
            let entry = library.find(&id).ok_or(gone)?;
            let item = entry.meta.clone();
            let count = read_count(item.bytes, offset, length).ok_or(gone)?;
            let source = read::Source::new(entry, library, sharing).ok_or(gone)?;
            let link = link.clone();
            drop(peers);
            let bytes = source
                .read(&item, &secret, version, offset, count)
                .await
                .ok_or(gone)?;
            // Recheck after waiting for disk I/O. No more blocks after revocation.
            authorized(&receiver, &receiver.token)?;
            sharing
                .peers
                .lock()
                .await
                .get(&link)
                .filter(|p| p.grant == token)
                .and_then(|p| p.library.find(&id))
                .ok_or(gone)?;
            receiver
                .traffic
                .fetch_add(count as u64, std::sync::atomic::Ordering::Relaxed);
            bytes
        }
    };
    let encrypted = seal(key(&secret, &token, true), &body, response).ok_or(denied)?;
    Ok(([("cache-control", "no-store")], encrypted))
}

impl Sharing {
    async fn query_library(&self, link: &str, request: Query) -> Result<Vec<u8>, String> {
        let (secret, mut lifetime) = {
            let peers = self.peers.lock().await;
            let peer = peers.get(link).ok_or(CLOSED)?;
            (peer.key, peer.lifetime.subscribe())
        };
        let send = async {
            // Never retry denial, bad authentication or I/O failure. Each busy
            // retry uses a new nonce and disables speculative work on this peer.
            let mut result = self.query_once(link, &secret, &request).await;
            if !matches!(&result, Err(e) if e == BUSY) {
                return result;
            }
            let transfers = {
                let mut peers = self.peers.lock().await;
                let library = &mut peers.get_mut(link).ok_or(CLOSED)?.library;
                library.busy = Some(Instant::now());
                library.transfers.clone()
            };
            let _retry = transfers.retry.lock().await;
            for delay in [40, 120] {
                tokio::time::sleep(Duration::from_millis(delay)).await;
                result = self.query_once(link, &secret, &request).await;
                if !matches!(&result, Err(e) if e == BUSY) {
                    break;
                }
            }
            result
        };
        tokio::select! {
            biased;
            _ = lifetime.changed() => Err(CLOSED.into()),
            result = send => result,
        }
    }

    async fn query_once(
        &self,
        link: &str,
        secret: &[u8; 32],
        request: &Query,
    ) -> Result<Vec<u8>, String> {
        let grant = link.rsplit('/').next().ok_or(CLOSED)?;
        let data = serde_json::to_vec(request).map_err(|_| FAILED)?;
        let sealed = seal(key(secret, grant, false), &[], data).ok_or(FAILED)?;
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
            429 | 503 => return Err(BUSY.into()),
            _ => return Err(FAILED.into()),
        }
        let capacity = response.content_length().unwrap_or(0);
        if capacity > (BLOCK + OVERHEAD) as u64 {
            return Err(FAILED.into());
        }
        let mut bytes = Vec::with_capacity(capacity as usize);
        while let Some(chunk) = response.chunk().await.map_err(|_| FAILED)? {
            if bytes.len() + chunk.len() > BLOCK + OVERHEAD {
                return Err(FAILED.into());
            }
            bytes.extend_from_slice(&chunk);
        }
        if self
            .peers
            .lock()
            .await
            .get(link)
            .is_none_or(|p| &p.key != secret)
        {
            return Err(CLOSED.into());
        }
        open(key(secret, grant, true), &sealed, bytes).ok_or_else(|| FAILED.into())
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

    async fn library_info(&self, link: &str, id: &str) -> Result<Info, String> {
        if !valid_id(id) {
            return Err(MISSING.into());
        }
        let bytes = self.query_library(link, Query::Info(id.into())).await?;
        let info: Info = serde_json::from_slice(&bytes).map_err(|_| FAILED)?;
        if !info.item.valid() || info.item.id != id || info.item.folder {
            return Err(FAILED.into());
        }
        Ok(info)
    }

    async fn prefetch_allowed(&self, link: &str) -> bool {
        if self.interactive() {
            return false;
        }
        let peers = self.peers.lock().await;
        peers.get(link).is_some_and(|p| {
            p.missed == 0
                && p.library
                    .busy
                    .is_none_or(|t| t.elapsed() >= Duration::from_secs(5))
        }) && peers.iter().all(|(key, p)| {
            p.upload.is_none()
                && Arc::strong_count(&p.library.transfers) <= if key == link { 2 } else { 1 }
        })
    }

    async fn copy_library(
        &self,
        link: &str,
        info: &Info,
        output: &mut (impl tokio::io::AsyncWrite + Unpin),
    ) -> Result<(), String> {
        use futures_util::{StreamExt, stream::FuturesOrdered};
        let (transfer, mut lifetime) = {
            let peers = self.peers.lock().await;
            let peer = peers.get(link).ok_or(CLOSED)?;
            (peer.library.transfers.clone(), peer.lifetime.subscribe())
        };
        let reads = &transfer.reads;
        let size = info.item.bytes;
        // Ordered futures own all pending reads. Cancellation or a failed block
        // drops both, including the second response if it finished first.
        let copy = async {
            let mut pending = FuturesOrdered::new();
            let (mut offset, mut requested) = (0, 0);
            let mut parallel = info.version.is_some() && !info.serial;
            while offset < size {
                if parallel {
                    parallel = self.prefetch_allowed(link).await;
                }
                let window = if parallel { 2 } else { 1 };
                while requested < size && pending.len() < window {
                    let count = read_count(size, requested, None).ok_or(FAILED)?;
                    let query = info.request(requested, count);
                    pending.push_back(async move {
                        let _permit = reads.acquire().await.map_err(|_| CLOSED)?;
                        self.query_library(link, query).await
                    });
                    requested += count as u64;
                }
                let data = pending.next().await.ok_or(FAILED)??;
                if Some(data.len()) != read_count(size, offset, None) {
                    return Err(FAILED.into());
                }
                output.write_all(&data).await.map_err(|_| STORAGE)?;
                offset += data.len() as u64;
                self.traffic
                    .fetch_add(data.len() as u64, std::sync::atomic::Ordering::Relaxed);
            }
            output.flush().await.map_err(|_| STORAGE.into())
        };
        tokio::select! {
            biased;
            _ = lifetime.changed() => Err(CLOSED.into()),
            result = copy => result,
        }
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
        if meta.item.bytes > 20 * 1024 * 1024 {
            return Err("文件超过 20 MiB，请保存后查看。".into());
        }
        let mut bytes = Vec::with_capacity(meta.item.bytes as usize);
        self.copy_library(link, &meta, &mut bytes).await?;
        Ok(bytes)
    }

    pub async fn library_save(
        &self,
        link: &str,
        id: &str,
        directory: &FsPath,
    ) -> Result<Record, String> {
        let info = self.library_info(link, id).await?;
        if info.item.bytes > MAX_BYTES {
            return Err("单个文件不能保存超过 10 GiB。".into());
        }
        tokio::fs::create_dir_all(directory)
            .await
            .map_err(|_| STORAGE)?;
        let temp = tempfile::tempdir_in(directory).map_err(|_| STORAGE)?;
        let mut file = File::create(temp.path().join("data"))
            .await
            .map_err(|_| STORAGE)?;
        self.copy_library(link, &info, &mut file).await?;
        let item = info.item;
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

#[cfg(test)]
mod tests;
