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

pub struct Room {
    pub code: String,
    entries: Mutex<VecDeque<Entry>>,
}

impl Default for Room {
    fn default() -> Self {
        Self {
            code: Uuid::new_v4().simple().to_string()[..12].to_owned(),
            entries: Mutex::default(),
        }
    }
}

impl Room {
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
        (header::CONTENT_SECURITY_POLICY, "default-src 'none'; script-src 'unsafe-inline'; style-src 'unsafe-inline'; connect-src 'self'; form-action 'self'; frame-ancestors 'none'; base-uri 'none'"),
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
