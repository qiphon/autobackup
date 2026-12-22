use super::*;
use axum::{Form, Json, extract::ConnectInfo, http::HeaderMap};
use std::collections::VecDeque;
use tokio::sync::Mutex;

#[derive(Clone, Serialize)]
pub struct Entry {
    sender: String,
    text: String,
    file: Option<Record>,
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

pub struct Room {
    cast: Mutex<Option<Cast>>,
    pub code: String,
    entries: Mutex<VecDeque<Entry>>,
}

impl Default for Room {
    fn default() -> Self {
        Self {
            code: Uuid::new_v4().simple().to_string()[..12].to_owned(),
            entries: Mutex::default(),
            cast: Mutex::default(),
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
        let mut slot = self.cast.lock().await;
        if stop { *slot = None; return None; }
        slot.as_ref().filter(|cast| cast.live() && !cast.jpeg.is_empty()).map(|cast| cast.jpeg.clone())
    }

    pub async fn list(&self) -> Vec<Entry> {
        self.entries.lock().await.iter().cloned().collect()
    }

    pub async fn add(&self, sender: String, text: String, file: Option<Record>) -> Result<(), HttpError> {
        if text.trim().is_empty() || text.len() > 4096 {
            return Err((StatusCode::BAD_REQUEST, "消息不能为空或超过 4096 字节"));
        }
        let mut entries = self.entries.lock().await;
        if entries.len() >= 100 {
            entries.pop_front();
        }
        entries.push_back(Entry { sender, text, file });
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
        (header::REFERRER_POLICY, "no-referrer"),
        (header::CONTENT_SECURITY_POLICY, "default-src 'none'; script-src 'unsafe-inline'; style-src 'unsafe-inline'; connect-src 'self'; media-src blob:; form-action 'self'; frame-ancestors 'none'; base-uri 'none'"),
    ], Html(include_str!("room.html"))).into_response())
}

pub(super) async fn list(State(r): State<Receiver>, ConnectInfo(src): ConnectInfo<SocketAddr>, h: HeaderMap) -> Result<Response, HttpError> {
    let s = room(&r, src, &h)?;
    check(&s, &h)?;
    Ok(([(header::CACHE_CONTROL, "no-store")], Json(s.room.list().await)).into_response())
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
    let record = s.room.list().await.into_iter().filter_map(|e| e.file)
        .find(|f| f.id == id).ok_or((StatusCode::NOT_FOUND, "文件已失效"))?;
    let file = fs::File::open(r.directory.join(id).join("data")).await.map_err(write_failed)?;
    let name = url::form_urlencoded::byte_serialize(record.name.as_bytes()).collect::<String>().replace('+', "%20");
    Ok(([
        (header::CONTENT_TYPE, "application/octet-stream".to_owned()),
        (header::CONTENT_DISPOSITION, format!("attachment; filename*=UTF-8''{name}")),
        (header::CONTENT_LENGTH, record.bytes.to_string()),
        (header::CACHE_CONTROL, "no-store".to_owned()),
    ], Body::from_stream(ReaderStream::new(file))).into_response())
}

pub(super) async fn cast_page(State(r): State<Receiver>, ConnectInfo(src): ConnectInfo<SocketAddr>, h: HeaderMap) -> Result<Response, HttpError> {
    let s = room(&r, src, &h)?;
    check(&s, &h)?;
    let mut slot = s.room.cast.lock().await;
    if slot.as_ref().is_some_and(|cast| cast.live() && (!cast.jpeg.is_empty() || cast.source != src.ip())) {
        return Err((StatusCode::CONFLICT, "已有浏览器正在准备或发送投屏"));
    }
    let key = Uuid::new_v4().simple().to_string();
    let page = include_str!("cast.html").replace("__HOST__", s.browser_address()).replace("__KEY__", &key);
    *slot = Some(Cast { key: key.clone(), source: src.ip(), updated: std::time::Instant::now(), jpeg: String::new() });
    if h.get(header::ACCEPT).and_then(|v| v.to_str().ok()) == Some("application/json") {
        return Ok(([(header::CACHE_CONTROL, "no-store")], Json(key)).into_response());
    }
    Ok(([(header::CACHE_CONTROL, "no-store"), (header::CONTENT_DISPOSITION, "attachment; filename=AutoBackup-Cast.html")], Html(page)).into_response())
}

pub(super) async fn frame(State(r): State<Receiver>, ConnectInfo(src): ConnectInfo<SocketAddr>, h: HeaderMap, jpeg: String) -> Result<StatusCode, HttpError> {
    let s = room(&r, src, &h)?;
    let mut slot = s.room.cast.lock().await;
    let cast = slot.as_mut().filter(|cast| cast.live() && cast.source == src.ip()
        && h.get("x-cast-key").map(|v| v.as_bytes()) == Some(cast.key.as_bytes()))
        .ok_or((StatusCode::UNAUTHORIZED, "投屏已结束，请重新下载投屏页"))?;
    if jpeg.is_empty() {
        *slot = None;
    } else {
        if !jpeg.starts_with("/9j/") || jpeg.len() % 4 != 0
            || !jpeg.bytes().all(|b| b.is_ascii_alphanumeric() || b"+/=".contains(&b)) {
            return Err((StatusCode::BAD_REQUEST, "画面格式无效"));
        }
        cast.jpeg = jpeg;
        cast.updated = std::time::Instant::now();
    }
    Ok(StatusCode::NO_CONTENT)
}
