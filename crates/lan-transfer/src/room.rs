use std::time::Instant;
use super::*;
use axum::{Form, Json, extract::ConnectInfo, http::HeaderMap};
use crate::history::{History, Page};
use tokio::sync::Mutex;

#[derive(Clone, Serialize)]
pub struct Entry {
    sender: String,
    text: String,
    file: Option<Record>,
    #[serde(skip)]
    local: Option<Arc<tempfile::TempPath>>,
}

struct Cast {
    key: String,
    source: std::net::IpAddr,
    updated: std::time::Instant,
    jpeg: String,
}

impl Cast {
    fn live(&self) -> bool {
        self.updated.elapsed() < Duration::from_secs(if self.jpeg.is_empty() { 180 } else { 10 })
    }
}

struct Outgoing {
    active: Instant,
    record: Record,
    written: u64,
    file: fs::File,
    path: tempfile::TempPath,
}

pub struct Room {
    outgoing: Mutex<Option<Outgoing>>,
    cast: Mutex<Option<Cast>>,
    cast_seq: watch::Sender<u64>,
    pub code: String,
    entries: Mutex<History<Entry>>,
}

impl Default for Room {
    fn default() -> Self {
        Self {
            code: Uuid::new_v4().simple().to_string()[..12].to_owned(),
            entries: Mutex::default(),
            outgoing: Mutex::default(),
            cast: Mutex::default(),
            cast_seq: watch::channel(0).0,
        }
    }
}

impl Room {
    pub async fn cast_source(&self) -> Option<String> {
        let mut slot = self.cast.lock().await;
        if slot.as_ref().is_some_and(|cast| !cast.live()) { *slot = None; }
        slot.as_ref().filter(|cast| !cast.jpeg.is_empty()).map(|cast| cast.source.to_string())
    }

    pub async fn read_cast(&self, stop: bool) -> Option<String> {
        self.next_cast(stop, None).await?.1
    }

    pub async fn next_cast(&self, stop: bool, after: Option<u64>) -> Option<(u64, Option<String>)> {
        let mut changed = self.cast_seq.subscribe();
        let mut slot = self.cast.lock().await;
        if stop {
            *slot = None;
            self.cast_seq.send_modify(|seq| *seq += 1);
            return None;
        }
        let seq = *changed.borrow_and_update();
        if after == Some(seq) && slot.as_ref().is_some_and(Cast::live) {
            drop(slot);
            let _ = timeout(Duration::from_millis(900), changed.changed()).await;
            slot = self.cast.lock().await;
        }
        let cast = slot.as_ref().filter(|cast| cast.live() && !cast.jpeg.is_empty())?;
        let seq = *changed.borrow();
        Some((seq, (after != Some(seq)).then(|| cast.jpeg.clone())))
    }

    pub async fn list(&self) -> Vec<Entry> {
        self.page(None).await.items
    }

    pub async fn page(&self, after: Option<u64>) -> Page<Entry> {
        self.entries.lock().await.page(after)
    }

    pub async fn add(&self, sender: String, text: String, file: Option<Record>) -> Result<(), HttpError> {
        if text.trim().is_empty() || text.len() > 4096 {
            return Err((StatusCode::BAD_REQUEST, "消息不能为空或超过 4096 字节"));
        }
        self.publish(Entry { sender, text, file, local: None }).await;
        Ok(())
    }

    async fn publish(&self, entry: Entry) {
        self.entries.lock().await.push(entry);
    }

    // App files are temporary room offers, never part of the received-file archive.
    pub(crate) fn staging_file(&self) -> bool {
        self.outgoing.try_lock().map_or(true, |slot| {
            slot.as_ref().is_some_and(|item| item.active.elapsed() < Duration::from_secs(40))
        })
    }

    pub async fn begin_file(&self, cache: &Path, name: &str, bytes: u64) -> Result<String, String> {
        let name = safe_name(name).ok_or("文件名无效。")?;
        if bytes > MAX_BYTES {
            return Err("单个文件不能超过 10 GiB。".into());
        }
        fs::create_dir_all(cache).await.map_err(|_| "无法创建共享缓存。")?;
        let (file, path) = tempfile::NamedTempFile::new_in(cache)
            .map_err(|_| "无法创建临时文件。")?.into_parts();
        let id = Uuid::new_v4().simple().to_string();
        *self.outgoing.lock().await = Some(Outgoing {
            record: Record { id: id.clone(), name, bytes, received_at: 0 },
            active: Instant::now(),
            written: 0,
            file: fs::File::from_std(file),
            path,
        });
        Ok(id)
    }

    pub async fn append_file(&self, id: &str, offset: u64, data: &[u8]) -> Result<(), String> {
        let mut slot = self.outgoing.lock().await;
        let item = slot.as_mut().filter(|item| item.record.id == id).ok_or("共享已失效。")?;
        if offset != item.written || data.is_empty() || data.len() > 1024 * 1024
            || data.len() as u64 > item.record.bytes - item.written {
            return Err("文件分片无效，请重新发送。".into());
        }
        if item.file.write_all(data).await.is_err() {
            slot.take();
            return Err("写入失败，请检查剩余空间。".into());
        }
        item.active = Instant::now();
        item.written += data.len() as u64;
        Ok(())
    }

    pub async fn finish_file(&self, id: &str, cancel: bool) -> Result<(), String> {
        let mut slot = self.outgoing.lock().await;
        let mut item = slot.take_if(|item| item.record.id == id).ok_or("共享已失效。")?;
        if cancel { return Ok(()); }
        if item.written != item.record.bytes { return Err("文件不完整，请重新发送。".into()); }
        item.file.flush().await.map_err(|_| "写入文件失败。")?;
        drop(item.file);
        item.record.received_at = SystemTime::now().duration_since(UNIX_EPOCH).unwrap_or_default().as_secs();
        self.publish(Entry {
            sender: "AutoBackup".into(),
            text: item.record.name.clone(),
            file: Some(item.record),
            local: Some(Arc::new(item.path)),
        }).await;
        Ok(())
    }
}

fn room(receiver: &Receiver, source: SocketAddr, headers: &HeaderMap) -> Result<Arc<sharing::Sharing>, HttpError> {
    authorized(receiver, &receiver.token)?;
    let sharing = receiver.sharing.clone().ok_or((StatusCode::NOT_FOUND, "未开启共享"))?;
    let address = sharing.browser_address();
    let host = headers.get(header::HOST).and_then(|v| v.to_str().ok());
    if !matches!(source, SocketAddr::V4(v) if lan_ip(*v.ip()))
        || host != Some(address)
        || headers.get(header::ORIGIN).is_some_and(|v| v.as_bytes() != format!("http://{address}").as_bytes())
    {
        return Err((StatusCode::FORBIDDEN, "请使用设备显示的局域网地址"));
    }
    Ok(sharing)
}

fn check(sharing: &sharing::Sharing, headers: &HeaderMap) -> Result<(), HttpError> {
    if headers.get("x-room-code").map(|v| v.as_bytes()) != Some(sharing.room.code.as_bytes()) {
        return Err((StatusCode::UNAUTHORIZED, "访问码错误或共享已重启"));
    }
    Ok(())
}

pub(super) async fn page(State(r): State<Receiver>, ConnectInfo(src): ConnectInfo<SocketAddr>, h: HeaderMap) -> Result<Response, HttpError> {
    room(&r, src, &h)?;
    Ok(([
        (header::CACHE_CONTROL, "no-store"),
        (header::REFERRER_POLICY, "same-origin"),
        (header::CONTENT_SECURITY_POLICY, "default-src 'none'; script-src 'unsafe-inline'; style-src 'unsafe-inline'; connect-src 'self'; img-src blob:; media-src blob:; form-action 'self'; frame-ancestors 'none'; base-uri 'none'"),
    ], Html(include_str!("room.html").replace("/*cast.js*/", &cast_script()))).into_response())
}

pub(super) async fn list(State(r): State<Receiver>, ConnectInfo(src): ConnectInfo<SocketAddr>, h: HeaderMap) -> Result<Response, HttpError> {
    let s = room(&r, src, &h)?;
    check(&s, &h)?;
    // Keep the original JSON array for browsers that predate cursors.
    let after = h.get("x-room-after").and_then(|v| v.to_str().ok()?.parse::<u64>().ok());
    let page = s.room.page(after).await;
    let mut response = if !page.reset && page.items.is_empty() {
        StatusCode::NO_CONTENT.into_response()
    } else {
        Json(page.items).into_response()
    };
    let headers = response.headers_mut();
    headers.insert(header::CACHE_CONTROL, "no-store".parse().unwrap());
    headers.insert("x-room-revision", page.revision.into());
    if !page.reset {
        headers.insert("x-room-delta", "1".parse().unwrap());
    }
    Ok(response)
}

pub(super) async fn message(State(r): State<Receiver>, ConnectInfo(src): ConnectInfo<SocketAddr>, h: HeaderMap, text: String) -> Result<StatusCode, HttpError> {
    let s = room(&r, src, &h)?;
    check(&s, &h)?;
    s.room.add(src.ip().to_string(), text, None).await?;
    Ok(StatusCode::CREATED)
}

pub(super) async fn upload(State(r): State<Receiver>, ConnectInfo(src): ConnectInfo<SocketAddr>, RoutePath(name): RoutePath<String>, req: Request) -> Result<StatusCode, HttpError> {
    let s = room(&r, src, req.headers())?;
    check(&s, req.headers())?;
    let record = save_upload(&r, name, req).await?;
    s.room.add(src.ip().to_string(), record.name.clone(), Some(record)).await?;
    Ok(StatusCode::CREATED)
}

#[derive(Deserialize)]
pub(super) struct Ticket {
    code: String,
}

pub(super) async fn download_file(State(r): State<Receiver>, ConnectInfo(src): ConnectInfo<SocketAddr>, RoutePath(id): RoutePath<String>, h: HeaderMap, Form(ticket): Form<Ticket>) -> Result<Response, HttpError> {
    let s = room(&r, src, &h)?;
    if ticket.code != s.room.code {
        return Err((StatusCode::UNAUTHORIZED, "访问码已失效"));
    }
    let permit = timeout(Duration::from_secs(5), r.slots.clone().acquire_owned()).await
        .ok().and_then(Result::ok).ok_or((StatusCode::TOO_MANY_REQUESTS, "传输繁忙，请重试"))?;
    authorized(&r, &r.token)?;
    let (record, local) = s.room.entries.lock().await.rows.iter()
        .find_map(|e| e.file.as_ref().filter(|f| f.id == id).map(|f| (f.clone(), e.local.clone())))
        .ok_or((StatusCode::NOT_FOUND, "文件已失效"))?;
    let file = match local {
        Some(path) => fs::File::open(&*path).await,
        None => fs::File::open(r.directory.join(id).join("data")).await,
    }.map_err(write_failed)?;
    let name = url::form_urlencoded::byte_serialize(record.name.as_bytes()).collect::<String>().replace('+', "%20");
    Ok(([
        (header::CONTENT_TYPE, "application/octet-stream".to_owned()),
        (header::CONTENT_DISPOSITION, format!("attachment; filename*=UTF-8''{name}")),
        (header::CONTENT_LENGTH, record.bytes.to_string()),
        (header::CACHE_CONTROL, "no-store".to_owned()),
    ], Body::from_stream({
        use futures_util::StreamExt;
        ReaderStream::with_capacity(file, 64 * 1024).inspect(move |chunk| {
            if let Ok(data) = chunk {
                r.traffic.fetch_add(data.len() as u64, std::sync::atomic::Ordering::Relaxed);
            }
        }).take_until(async move {
            let _permit = permit;
            let _ = r.stop.clone().wait_for(|v| *v).await;
        })
    })).into_response())
}

// The embedded room and downloaded file both use a single classic script.
fn cast_script() -> String {
    let audio = include_str!("cast-audio.js").replace("export function capturePlayback", "function capturePlayback");
    format!("{audio}\n{}", include_str!("cast.js"))
}

pub(super) async fn cast_page(State(r): State<Receiver>, ConnectInfo(src): ConnectInfo<SocketAddr>, h: HeaderMap) -> Result<Response, HttpError> {
    let s = room(&r, src, &h)?;
    check(&s, &h)?;
    let mut slot = s.room.cast.lock().await;
    if slot.as_ref().is_some_and(|cast| cast.live() && (!cast.jpeg.is_empty() || cast.source != src.ip())) {
        return Err((StatusCode::CONFLICT, "已有浏览器正在准备或发送投屏"));
    }
    let key = Uuid::new_v4().simple().to_string();
    let page = include_str!("cast.html").replace("/*cast.js*/", &cast_script()).replace("__HOST__", s.browser_address()).replace("__KEY__", &key);
    *slot = Some(Cast { key: key.clone(), source: src.ip(), updated: std::time::Instant::now(), jpeg: String::new() });
    if h.get(header::ACCEPT).and_then(|v| v.to_str().ok()) == Some("application/json") {
        return Ok(([(header::CACHE_CONTROL, "no-store")], Json(key)).into_response());
    }
    Ok(([(header::CACHE_CONTROL, "no-store"), (header::CONTENT_DISPOSITION, "attachment; filename=AutoBackup-Cast.html")], Html(page)).into_response())
}

pub(super) async fn frame(State(r): State<Receiver>, ConnectInfo(src): ConnectInfo<SocketAddr>, h: HeaderMap, body: axum::body::Bytes) -> Result<StatusCode, HttpError> {
    let s = room(&r, src, &h)?;
    let mut slot = s.room.cast.lock().await;
    let cast = slot.as_mut().filter(|cast| cast.live() && cast.source == src.ip()
        && h.get("x-cast-key").map(|v| v.as_bytes()) == Some(cast.key.as_bytes()))
        .ok_or((StatusCode::UNAUTHORIZED, "投屏已结束，请重新下载投屏页"))?;
    if body.is_empty() {
        if h.get("x-cast-pulse").is_some_and(|v| v == "1") && !cast.jpeg.is_empty() {
            cast.updated = std::time::Instant::now();
        } else {
            *slot = None;
            s.room.cast_seq.send_modify(|seq| *seq += 1);
        }
    } else {
        use base64::{Engine, engine::general_purpose::STANDARD};
        let invalid = (StatusCode::BAD_REQUEST, "画面格式无效");
        let jpeg = if h.get(header::CONTENT_TYPE).is_some_and(|v| v == "image/jpeg") {
            if body.len() > 600_000 || !body.starts_with(&[0xff, 0xd8, 0xff]) { return Err(invalid); }
            STANDARD.encode(body)
        } else {
            let jpeg = std::str::from_utf8(&body).map_err(|_| invalid)?;
            if !jpeg.starts_with("/9j/") || jpeg.len() % 4 != 0
                || !jpeg.bytes().all(|b| b.is_ascii_alphanumeric() || b"+/=".contains(&b)) {
                return Err(invalid);
            }
            jpeg.to_owned()
        };
        if jpeg != cast.jpeg {
            cast.jpeg = jpeg;
            s.room.cast_seq.send_modify(|seq| *seq += 1);
        }
        cast.updated = std::time::Instant::now();
    }
    Ok(StatusCode::NO_CONTENT)
}
