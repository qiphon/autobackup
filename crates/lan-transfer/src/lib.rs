#[cfg(not(target_os = "ios"))]
pub mod beacon;
#[cfg(not(target_os = "ios"))]
pub mod discovery;
pub mod network;
pub mod sharing;
pub mod web;
pub use sharing::input;

use axum::{
    Router,
    body::Body,
    extract::{DefaultBodyLimit, Path as RoutePath, Request, State},
    http::{StatusCode, header},
    response::{Html, IntoResponse, Response},
    routing::{get, post, put},
};
use serde::{Deserialize, Serialize};
use std::{
    io,
    net::{Ipv4Addr, SocketAddr},
    path::{Path, PathBuf},
    sync::Arc,
    time::{Duration, SystemTime, UNIX_EPOCH},
};
use tokio::{
    fs,
    io::AsyncWriteExt,
    net::TcpListener,
    sync::{Semaphore, watch},
    time::timeout,
};
use tokio_util::io::ReaderStream;
use url::Url;
use uuid::Uuid;

const MAX_BYTES: u64 = 10 * 1024 * 1024 * 1024;
const SESSION_TTL: Duration = Duration::from_secs(15 * 60);
type HttpError = (StatusCode, &'static str);

#[derive(Clone, Debug, Deserialize, Serialize)]
pub struct Record {
    pub id: String,
    pub name: String,
    pub bytes: u64,
    pub received_at: u64,
}

#[derive(Clone)]
struct Receiver {
    token: String,
    directory: PathBuf,
    stop: watch::Receiver<bool>,
    slots: Arc<Semaphore>,
    sharing: Option<Arc<sharing::Sharing>>,
    web: Option<Arc<web::Room>>,
}

pub struct Session {
    pub url: String,
    pub sharing: Option<Arc<sharing::Sharing>>,
    stop: watch::Sender<bool>,
    web: std::sync::Weak<web::Room>,
}

impl Session {
    pub fn web(&self) -> Option<Arc<web::Room>> {
        self.web.upgrade().filter(|_| self.active())
    }

    pub fn active(&self) -> bool {
        !*self.stop.borrow()
    }

    pub async fn start(directory: PathBuf, ip: Ipv4Addr) -> io::Result<Self> {
        Self::bind(directory, ip, None).await
    }

    pub async fn share(directory: PathBuf, ip: Ipv4Addr, name: String) -> io::Result<Self> {
        Self::bind(directory, ip, Some(name)).await
    }

    async fn bind(directory: PathBuf, ip: Ipv4Addr, name: Option<String>) -> io::Result<Self> {
        if !lan_ip(ip) {
            return Err(io::Error::new(
                io::ErrorKind::AddrNotAvailable,
                "LAN IPv4 required",
            ));
        }
        let listener = TcpListener::bind((ip, 0)).await?;
        let address = listener.local_addr()?;
        let token = Uuid::new_v4().simple().to_string();
        let url = format!("http://{address}/{token}");
        let sharing = name.map(|name| Arc::new(sharing::Sharing::new(name, url.clone())));
        let expires = sharing.is_none();
        let (stop, stopped) = watch::channel(false);
        // Only the HTTP service owns the room, so expiry drops its temporary files
        // even when the app keeps the inactive Session until the next invitation.
        let room = expires.then(|| Arc::new(web::Room::new(directory.clone())));
        let web = room.as_ref().map(Arc::downgrade).unwrap_or_default();
        let receiver = Receiver {
            web: room,
            token: token.clone(),
            directory,
            stop: stopped.clone(),
            slots: Arc::new(Semaphore::new(4)),
            sharing: sharing.clone(),
        };
        let app = receiver_routes(receiver);
        let signal = stop.clone();
        let mut stopped = stopped;
        tokio::spawn(async move {
            let _ = axum::serve(listener, app.into_make_service_with_connect_info::<SocketAddr>())
                .with_graceful_shutdown(async move {
                    tokio::select! {
                        _ = tokio::time::sleep(SESSION_TTL), if expires => { let _ = signal.send(true); }
                        _ = stopped.wait_for(|stop| *stop) => {}
                    }
                })
                .await;
        });
        Ok(Self {
            url,
            sharing,
            stop,
            web,
        })
    }
}

impl Drop for Session {
    fn drop(&mut self) {
        let _ = self.stop.send(true);
    }
}

fn receiver_routes(receiver: Receiver) -> Router {
    let mut routes = Router::new();
    if receiver.web.is_some() {
        routes = routes
            .route(
                "/{token}/messages",
                get(web::messages)
                    .put(web::post_message)
                    .layer(DefaultBodyLimit::max(web::JSON_LIMIT)),
            )
            .route("/{token}/downloads/{id}", get(web::download));
    }
    routes
        .route(
            "/pair",
            post(sharing::pair).layer(DefaultBodyLimit::max(2048)),
        )
        .route(
            "/{token}/clipboard",
            put(sharing::clipboard).layer(DefaultBodyLimit::max(sharing::CLIPBOARD_LIMIT)),
        )
        .route(
            "/{token}/peer",
            post(sharing::register_peer).layer(DefaultBodyLimit::max(2048)),
        )
        .route("/{token}/session", get(sharing::heartbeat).delete(sharing::leave))
        .route("/{token}/screen", get(sharing::screen))
        .route(
            "/{token}/input",
            get(input::challenge).put(input::receive).layer(DefaultBodyLimit::max(input::MAX_PACKET)),
        )
        .route("/{token}", get(upload_page))
        .route("/{token}/files/{name}", put(receive))
        .with_state(receiver)
}

pub fn lan_ip(ip: Ipv4Addr) -> bool {
    // Only the isolated Linux socket fixture opts in to its loopback aliases.
    #[cfg(all(test, target_os = "linux"))]
    if socket_tests::FIXTURE.get() && matches!(ip.octets(), [127, 77, 0, 2..=4]) {
        return true;
    }
    ip.is_private() || ip.is_link_local()
}

#[cfg(all(test, target_os = "linux"))]
mod socket_tests;

pub fn invite_url(value: &str) -> Option<Url> {
    let url = Url::parse(value.trim()).ok()?;
    let token = url.path().strip_prefix('/')?;
    let lan = matches!(url.host(), Some(url::Host::Ipv4(ip)) if lan_ip(ip));
    (url.scheme() == "http"
        && lan
        && url.port().is_some()
        && url.username().is_empty()
        && url.password().is_none()
        && url.query().is_none()
        && url.fragment().is_none()
        && token.len() == 32
        && token.bytes().all(|byte| byte.is_ascii_hexdigit()))
    .then_some(url)
}

fn authorized(receiver: &Receiver, token: &str) -> Result<(), HttpError> {
    if receiver.token != token {
        return Err((StatusCode::NOT_FOUND, "链接无效"));
    }
    if *receiver.stop.borrow() {
        return Err((StatusCode::GONE, "接收已停止"));
    }
    Ok(())
}

// One-off browser uploads use the receiving session token. Paired devices
// each get a separate, revocable grant instead of the shared root token.
async fn authorize_data(receiver: &Receiver, token: &str) -> Result<(), HttpError> {
    if let Some(sharing) = &receiver.sharing {
        authorized(receiver, &receiver.token)?;
        sharing.granted_link(token).await.map(|_| ())
    } else {
        authorized(receiver, token)
    }
}

async fn upload_page(
    State(receiver): State<Receiver>,
    RoutePath(token): RoutePath<String>,
) -> Result<Response, HttpError> {
    authorize_data(&receiver, &token).await?;
    let page = if receiver.web.is_some() {
        include_str!("web.html")
    } else {
        include_str!("send.html")
    };
    Ok(([
        (header::CACHE_CONTROL, "no-store"),
        (header::REFERRER_POLICY, "no-referrer"),
        (header::CONTENT_SECURITY_POLICY, "default-src 'none'; script-src 'unsafe-inline'; style-src 'unsafe-inline'; connect-src 'self'; frame-ancestors 'none'"),
    ], Html(page)).into_response())
}

async fn receive(
    State(receiver): State<Receiver>,
    RoutePath((token, name)): RoutePath<(String, String)>,
    request: Request,
) -> Result<StatusCode, HttpError> {
    authorize_data(&receiver, &token).await?;
    let _slot = receiver
        .slots
        .try_acquire()
        .map_err(|_| (StatusCode::TOO_MANY_REQUESTS, "接收端繁忙，请重试"))?;
    let name = safe_name(&name).ok_or((StatusCode::BAD_REQUEST, "文件名无效"))?;
    let length: u64 = request
        .headers()
        .get(header::CONTENT_LENGTH)
        .and_then(|value| value.to_str().ok())
        .and_then(|value| value.parse().ok())
        .ok_or((StatusCode::LENGTH_REQUIRED, "缺少文件大小"))?;
    if length > MAX_BYTES {
        return Err((StatusCode::PAYLOAD_TOO_LARGE, "单个文件不能超过 10 GiB"));
    }

    let id = Uuid::new_v4().simple().to_string();
    let pending = receiver.directory.join(format!(".{id}"));
    let record = Record {
        id,
        name,
        bytes: length,
        received_at: SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default()
            .as_secs(),
    };
    fs::create_dir_all(&receiver.directory)
        .await
        .map_err(write_failed)?;
    fs::create_dir(&pending).await.map_err(write_failed)?;
    let result = store(&receiver, &pending, &record, request.into_body()).await;
    if result.is_err() {
        let _ = fs::remove_dir_all(&pending).await;
    } else if let Some(room) = &receiver.web {
        room.received(record).await;
    }
    result.map(|()| StatusCode::CREATED)
}

fn safe_name(name: &str) -> Option<String> {
    let name = name.trim();
    if name.is_empty()
        || name == "."
        || name == ".."
        || name.len() > 255
        || name.chars().any(|c| {
            c.is_control() || matches!(c, '/' | '\\' | ':' | '*' | '?' | '"' | '<' | '>' | '|')
        })
    {
        return None;
    }
    Some(name.to_owned())
}

async fn store(
    receiver: &Receiver,
    pending: &Path,
    record: &Record,
    mut body: Body,
) -> Result<(), HttpError> {
    use axum::body::HttpBody;
    let mut file = fs::File::create(pending.join("data"))
        .await
        .map_err(write_failed)?;
    let mut count = 0;
    let mut stop = receiver.stop.clone();
    loop {
        let frame = tokio::select! {
            _ = stop.wait_for(|stop| *stop) => return Err((StatusCode::GONE, "接收已停止")),
            next = timeout(Duration::from_secs(45), std::future::poll_fn(|cx| std::pin::Pin::new(&mut body).poll_frame(cx))) => {
                next.map_err(|_| (StatusCode::REQUEST_TIMEOUT, "传输超时"))?
            }
        };
        let Some(frame) = frame else { break };
        let frame = frame.map_err(|_| (StatusCode::BAD_REQUEST, "传输中断"))?;
        if let Some(chunk) = frame.data_ref() {
            count += chunk.len() as u64;
            if count > record.bytes {
                return Err((StatusCode::BAD_REQUEST, "文件长度不匹配"));
            }
            file.write_all(chunk).await.map_err(write_failed)?;
        }
    }
    if count != record.bytes {
        return Err((StatusCode::BAD_REQUEST, "文件不完整"));
    }
    file.sync_all().await.map_err(write_failed)?;
    drop(file);
    fs::write(
        pending.join("record.json"),
        serde_json::to_vec(record)
            .map_err(io::Error::other)
            .map_err(write_failed)?,
    )
    .await
    .map_err(write_failed)?;
    fs::rename(pending, receiver.directory.join(&record.id))
        .await
        .map_err(write_failed)
}

fn write_failed(_: io::Error) -> HttpError {
    (StatusCode::INTERNAL_SERVER_ERROR, "接收端无法保存文件")
}

pub async fn history(directory: &Path) -> io::Result<Vec<Record>> {
    let mut entries = match fs::read_dir(directory).await {
        Ok(entries) => entries,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(vec![]),
        Err(error) => return Err(error),
    };
    let mut records = Vec::new();
    while let Some(entry) = entries.next_entry().await? {
        let name = entry.file_name();
        let Some(id) = name.to_str() else { continue };
        if valid_id(id)
            && let Ok(record) = load_record(directory, id).await
        {
            records.push(record);
        }
    }
    records.sort_unstable_by(|a, b| {
        b.received_at
            .cmp(&a.received_at)
            .then_with(|| b.id.cmp(&a.id))
    });
    Ok(records)
}

fn valid_id(id: &str) -> bool {
    id.len() == 32 && Uuid::parse_str(id).is_ok()
}

async fn load_record(directory: &Path, id: &str) -> io::Result<Record> {
    if !valid_id(id) {
        return Err(io::ErrorKind::InvalidInput.into());
    }
    let record: Record =
        serde_json::from_slice(&fs::read(directory.join(id).join("record.json")).await?)?;
    if record.id != id || safe_name(&record.name).is_none() {
        return Err(io::ErrorKind::InvalidData.into());
    }
    Ok(record)
}

fn attachment(name: &str) -> String {
    let encoded = url::form_urlencoded::byte_serialize(name.as_bytes())
        .collect::<String>()
        .replace('+', "%20");
    format!("attachment; filename*=UTF-8''{encoded}")
}

/// Serve one file only on this device so its browser can export it to Downloads.
pub async fn download(directory: PathBuf, id: String) -> io::Result<String> {
    let record = load_record(&directory, &id).await?;
    let path = directory.join(id).join("data");
    let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).await?;
    let token = Uuid::new_v4().simple().to_string();
    let url = format!("http://{}/{token}", listener.local_addr()?);
    let disposition = attachment(&record.name);
    let app = Router::new().route(
        &format!("/{token}"),
        get(move || {
            let path = path.clone();
            let disposition = disposition.clone();
            async move {
                let file = fs::File::open(path).await.map_err(write_failed)?;
                Ok::<_, HttpError>(
                    (
                        [
                            (header::CONTENT_TYPE, "application/octet-stream".to_owned()),
                            (header::CONTENT_DISPOSITION, disposition),
                            (header::CONTENT_LENGTH, record.bytes.to_string()),
                            (header::CACHE_CONTROL, "no-store".to_owned()),
                        ],
                        Body::from_stream(ReaderStream::new(file)),
                    )
                        .into_response(),
                )
            }
        }),
    );
    tokio::spawn(async move {
        let _ = axum::serve(listener, app)
            .with_graceful_shutdown(tokio::time::sleep(Duration::from_secs(120)))
            .await;
    });
    Ok(url)
}

#[cfg(test)]
mod tests {
    use super::*;
    use tokio::{io::AsyncReadExt, net::TcpStream};

    async fn http(address: SocketAddr, request: &str) -> Vec<u8> {
        let mut client = TcpStream::connect(address).await.unwrap();
        client.write_all(request.as_bytes()).await.unwrap();
        let mut response = Vec::new();
        timeout(Duration::from_secs(5), client.read_to_end(&mut response))
            .await
            .unwrap()
            .unwrap();
        response
    }

    #[tokio::test]
    async fn transfers_files_over_tcp_and_keeps_independent_records() {
        let directory = std::env::temp_dir().join(Uuid::new_v4().simple().to_string());
        let (stop, stopped) = watch::channel(false);
        let receiver = Receiver {
            token: "test-token".into(),
            directory: directory.clone(),
            stop: stopped,
            slots: Arc::new(Semaphore::new(4)),
            sharing: None,
            web: None,
        };
        let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).await.unwrap();
        let address = listener.local_addr().unwrap();
        let server = tokio::spawn(async move {
            axum::serve(listener, receiver_routes(receiver))
                .await
                .unwrap();
        });
        let wrong = http(address, "PUT /wrong/files/file HTTP/1.1\r\nHost: localhost\r\nConnection: close\r\nContent-Length: 0\r\n\r\n").await;
        assert!(wrong.starts_with(b"HTTP/1.1 404"));
        let traversal = http(address, "PUT /test-token/files/a%2Fb HTTP/1.1\r\nHost: localhost\r\nConnection: close\r\nContent-Length: 0\r\n\r\n").await;
        assert!(traversal.starts_with(b"HTTP/1.1 400"));
        let path = "/test-token/files/%E7%85%A7%E7%89%87.png";
        for body in ["first", "second"] {
            let response = http(address, &format!("PUT {path} HTTP/1.1\r\nHost: localhost\r\nConnection: close\r\nContent-Length: {}\r\n\r\n{body}", body.len())).await;
            assert!(response.starts_with(b"HTTP/1.1 201"));
        }
        let records = history(&directory).await.unwrap();
        assert_eq!(records.len(), 2);
        assert!(records.iter().all(|record| record.name == "照片.png"));
        assert_ne!(records[0].id, records[1].id);
        let first = records.iter().find(|record| record.bytes == 5).unwrap();
        let url =
            Url::parse(&download(directory.clone(), first.id.clone()).await.unwrap()).unwrap();
        assert_eq!(url.host_str(), Some("127.0.0.1"));
        let response = http(
            SocketAddr::from((Ipv4Addr::LOCALHOST, url.port().unwrap())),
            &format!(
                "GET {} HTTP/1.1\r\nHost: localhost\r\nConnection: close\r\n\r\n",
                url.path()
            ),
        )
        .await;
        assert!(response.starts_with(b"HTTP/1.1 200"));
        assert!(response.ends_with(b"first"));
        let _ = stop.send(true);
        let closed = http(
            address,
            "GET /test-token HTTP/1.1\r\nHost: localhost\r\nConnection: close\r\n\r\n",
        )
        .await;
        assert!(closed.starts_with(b"HTTP/1.1 410"));
        server.abort();
        fs::remove_dir_all(directory).await.unwrap();
    }

    #[test]
    fn accepts_only_private_invite_urls() {
        let token = "0123456789abcdef0123456789abcdef";
        assert!(invite_url(&format!("http://192.168.1.4:8080/{token}")).is_some());
        for host in ["127.0.0.1", "8.8.8.8", "example.com", "user@192.168.1.4"] {
            assert!(invite_url(&format!("http://{host}:8080/{token}")).is_none());
        }
        assert!(invite_url(&format!("http://192.168.1.4:8080/{token}?redirect=1")).is_none());
    }
}

#[cfg(test)]
mod input_tests {
    use super::*;

    #[test]
    fn checks_file_names_before_writing() {
        assert_eq!(safe_name(" 旅行.jpg ").as_deref(), Some("旅行.jpg"));
        for invalid in ["", "  ", ".", "..", "../a", "a\\b", "a:b", "a\nb"] {
            assert!(safe_name(invalid).is_none());
        }
        assert!(safe_name(&"a".repeat(255)).is_some());
        assert!(safe_name(&"a".repeat(256)).is_none());
    }

    #[test]
    fn validates_display_name_in_utf8_bytes() {
        assert!(sharing::valid_name(&"图".repeat(32)));
        for invalid in ["  ", "a\tb", &"图".repeat(33)] {
            assert!(!sharing::valid_name(invalid));
        }
    }

    #[test]
    fn rejects_invalid_transfer_record_ids() {
        assert!(valid_id(&Uuid::new_v4().simple().to_string()));
        for invalid in ["../record", "", &"z".repeat(32)] {
            assert!(!valid_id(invalid));
        }
    }
}
