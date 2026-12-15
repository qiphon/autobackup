use crate::{HttpError, Receiver, authorized, invite_url, lan_ip};
use axum::{
    Json,
    extract::{ConnectInfo, Path, State},
    http::StatusCode,
};
use hmac::{Hmac, Mac};
use serde::{Deserialize, Serialize};
use sha2::Sha256;
use std::{
    collections::HashMap,
    net::{IpAddr, Ipv4Addr, SocketAddr},
    time::{Duration, Instant},
};
use tokio::sync::Mutex;
use axum::body::Bytes;
use url::Url;

#[derive(Deserialize, Serialize)]
pub(crate) struct Registration {
    #[serde(flatten)]
    device: Connection,
    #[serde(default)]
    screen_proof: Vec<u8>,
}

type Screen = Option<(String, Instant, Bytes)>;

pub const SERVICE: &str = "_autobackup._tcp.local.";
pub const CLIPBOARD_LIMIT: usize = 65536;

#[derive(Clone, Debug, Deserialize, Serialize)]
pub struct Device {
    pub name: String,
    pub ip: Ipv4Addr,
    pub port: u16,
}

#[derive(Clone, Deserialize, Serialize)]
pub struct Connection {
    pub name: String,
    pub link: String,
}

#[derive(Deserialize, Serialize)]
pub(crate) struct Pair {
    nonce: String,
    proof: Vec<u8>,
}

#[derive(Deserialize, Serialize)]
pub(crate) struct Paired {
    device: Connection,
    proof: Vec<u8>,
}

fn proof(pin: &str, role: &str, nonce: &str, link: &str) -> Hmac<Sha256> {
    let mut mac =
        Hmac::<Sha256>::new_from_slice(pin.as_bytes()).expect("HMAC accepts arbitrary key sizes");
    for field in [role, nonce, link] {
        mac.update(field.as_bytes());
        mac.update(&[0]);
    }
    mac
}

pub struct Sharing {
    pub pin: String,
    own: Connection,
    peers: Mutex<HashMap<String, Connection>>,
    screen_keys: Mutex<HashMap<String, [u8; 32]>>,
    screen: Mutex<Screen>,
    attempts: Mutex<(Instant, u32)>,
    clipboard: Mutex<Option<String>>,
}

pub fn valid_name(name: &str) -> bool {
    !name.trim().is_empty() && name.len() <= 96 && !name.chars().any(char::is_control)
}

impl Sharing {
    pub(crate) fn new(name: String, url: String) -> Self {
        Self {
            pin: uuid::Uuid::new_v4().simple().to_string()[..12].to_owned(),
            own: Connection { name, link: url },
            peers: Mutex::default(),
            screen_keys: Mutex::default(),
            screen: Mutex::default(),
            attempts: Mutex::new((Instant::now(), 0)),
            clipboard: Mutex::default(),
        }
    }

    pub async fn connections(&self) -> Vec<Connection> {
        self.peers.lock().await.values().cloned().collect()
    }

    pub async fn received_clipboard(&self) -> Option<String> {
        self.clipboard.lock().await.clone()
    }

    pub async fn connect(&self, peer: Device, pin: String) -> Result<(), String> {
        if !lan_ip(peer.ip)
            || peer.port == 0
            || !valid_name(&peer.name)
            || pin.len() != 12
            || !pin.bytes().all(|b| b.is_ascii_hexdigit())
        {
            return Err("设备或配对码无效。".into());
        }
        let client = client()?;
        let nonce = uuid::Uuid::new_v4().simple().to_string();
        let pin = pin.to_ascii_lowercase();
        let response = client
            .post(format!("http://{}:{}/pair", peer.ip, peer.port))
            .json(&Pair {
                proof: proof(&pin, "client", &nonce, "")
                    .finalize()
                    .into_bytes()
                    .to_vec(),
                nonce: nonce.clone(),
            })
            .send()
            .await
            .map_err(|_| "无法连接该设备。")?;
        if !response.status().is_success() {
            return Err("配对被拒绝，请核对配对码或稍后重试。".into());
        }
        let paired: Paired = response.json().await.map_err(|_| "配对响应无效。")?;
        let connection = paired.device;
        if proof(&pin, "server", &nonce, &connection.link)
            .verify_slice(&paired.proof)
            .is_err()
        {
            return Err("对方未能验证配对码。".into());
        }
        let link = invite_url(&connection.link).ok_or("配对响应无效。")?;
        if link.host() != Some(url::Host::Ipv4(peer.ip))
            || link.port() != Some(peer.port)
            || !valid_name(&connection.name)
        {
            return Err("配对响应与所选设备不匹配。".into());
        }
        let registered = client
            .post(format!("{}/peer", connection.link))
            .json(&Registration {
                device: self.own.clone(),
                screen_proof: proof(&pin, "screen-register", &self.own.link, &connection.link)
                    .finalize().into_bytes().to_vec(),
            })
            .send()
            .await
            .map_err(|_| "无法建立双向连接。")?;
        if !registered.status().is_success() {
            return Err("对方拒绝了双向连接。".into());
        }
        self.screen_keys.lock().await.insert(connection.link.clone(),
            proof(&pin, "screen-key", &self.own.link, &connection.link).finalize().into_bytes().into());
        self.peers
            .lock()
            .await
            .insert(connection.link.clone(), connection);
        Ok(())
    }

    pub async fn screen_key(&self, link: &str) -> Result<[u8; 32], String> {
        if !self.peers.lock().await.contains_key(link) {
            return Err("请先配对设备。".into());
        }
        self.screen_keys.lock().await.get(link).copied()
            .ok_or_else(|| "请在两端更新应用并重新配对。".into())
    }

    pub async fn publish_screen(&self, link: String, encrypted: Vec<u8>) {
        *self.screen.lock().await = Some((link, Instant::now(), encrypted.into()));
    }

    pub async fn clear_screen(&self) {
        self.screen.lock().await.take();
    }

    pub async fn send_clipboard(&self, link: &str, text: String) -> Result<(), String> {
        if text.is_empty() || text.len() > CLIPBOARD_LIMIT {
            return Err("剪贴板文本需要在 1 到 65536 字节之间。".into());
        }
        if !self.peers.lock().await.contains_key(link) {
            return Err("请先配对设备。".into());
        }
        let response = client()?
            .put(format!("{link}/clipboard"))
            .body(text)
            .send()
            .await
            .map_err(|_| "设备已断开或无法访问。")?;
        if !response.status().is_success() {
            return Err("对方已关闭共享或连接已失效。".into());
        }
        Ok(())
    }
}

fn client() -> Result<reqwest::Client, String> {
    reqwest::Client::builder()
        .no_proxy()
        .redirect(reqwest::redirect::Policy::none())
        .timeout(Duration::from_secs(6))
        .build()
        .map_err(|_| "无法初始化局域网连接。".into())
}

pub(crate) async fn pair(
    State(receiver): State<Receiver>,
    Json(request): Json<Pair>,
) -> Result<Json<Paired>, HttpError> {
    let sharing = receiver
        .sharing
        .as_ref()
        .ok_or((StatusCode::NOT_FOUND, "共享未开启"))?;
    authorized(&receiver, &receiver.token)?;
    let mut attempts = sharing.attempts.lock().await;
    if attempts.0.elapsed() >= Duration::from_secs(60) {
        *attempts = (Instant::now(), 0);
    }
    if attempts.1 >= 10 {
        return Err((StatusCode::TOO_MANY_REQUESTS, "请稍后重试"));
    }
    attempts.1 += 1;
    if !crate::valid_id(&request.nonce)
        || proof(&sharing.pin, "client", &request.nonce, "")
            .verify_slice(&request.proof)
            .is_err()
    {
        return Err((StatusCode::FORBIDDEN, "配对码错误"));
    }
    Ok(Json(Paired {
        proof: proof(&sharing.pin, "server", &request.nonce, &sharing.own.link)
            .finalize()
            .into_bytes()
            .to_vec(),
        device: sharing.own.clone(),
    }))
}

pub(crate) async fn register_peer(
    State(receiver): State<Receiver>,
    ConnectInfo(source): ConnectInfo<SocketAddr>,
    Path(token): Path<String>,
    Json(registration): Json<Registration>,
) -> Result<StatusCode, HttpError> {
    let device = registration.device;
    authorized(&receiver, &token)?;
    let sharing = receiver
        .sharing
        .as_ref()
        .ok_or((StatusCode::NOT_FOUND, "共享未开启"))?;
    let url: Url = invite_url(&device.link).ok_or((StatusCode::BAD_REQUEST, "设备地址无效"))?;
    if !valid_name(&device.name)
        || !matches!((url.host(), source.ip()), (Some(url::Host::Ipv4(a)), IpAddr::V4(b)) if a == b)
    {
        return Err((StatusCode::BAD_REQUEST, "设备地址不匹配"));
    }
    let mut peers = sharing.peers.lock().await;
    if peers.len() >= 32 && !peers.contains_key(&device.link) {
        return Err((StatusCode::TOO_MANY_REQUESTS, "连接数量已满"));
    }
    if proof(&sharing.pin, "screen-register", &device.link, &sharing.own.link)
        .verify_slice(&registration.screen_proof).is_ok()
    {
        sharing.screen_keys.lock().await.insert(device.link.clone(),
            proof(&sharing.pin, "screen-key", &device.link, &sharing.own.link)
                .finalize().into_bytes().into());
    }
    peers.insert(device.link.clone(), device);
    Ok(StatusCode::NO_CONTENT)
}

pub(crate) async fn screen(
    State(receiver): State<Receiver>,
    ConnectInfo(source): ConnectInfo<SocketAddr>,
    Path(token): Path<String>,
) -> Result<impl axum::response::IntoResponse, HttpError> {
    authorized(&receiver, &token)?;
    let sharing = receiver.sharing.as_ref().ok_or((StatusCode::NOT_FOUND, "未开启共享"))?;
    let current = sharing.screen.lock().await;
    let (target, time, bytes) = current.as_ref().ok_or((StatusCode::NOT_FOUND, "未投屏"))?;
    if time.elapsed() > Duration::from_secs(3)
        || !matches!(invite_url(target).and_then(|url| url.host_str().map(str::to_owned)), Some(ip) if ip == source.ip().to_string())
    {
        return Err((StatusCode::NOT_FOUND, "未投屏"));
    }
    Ok(([("cache-control", "no-store")], bytes.clone()))
}

pub(crate) async fn clipboard(
    State(receiver): State<Receiver>,
    Path(token): Path<String>,
    text: String,
) -> Result<StatusCode, HttpError> {
    authorized(&receiver, &token)?;
    let sharing = receiver
        .sharing
        .as_ref()
        .ok_or((StatusCode::NOT_FOUND, "共享未开启"))?;
    if text.is_empty() {
        return Err((StatusCode::BAD_REQUEST, "文本不能为空"));
    }
    *sharing.clipboard.lock().await = Some(text);
    Ok(StatusCode::NO_CONTENT)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::receiver_routes;
    use std::{path::PathBuf, sync::Arc};
    use tokio::{
        net::TcpListener,
        sync::{Semaphore, watch},
    };

    #[tokio::test]
    async fn screen_access_requires_registered_peer_and_matching_address() {
        let token = uuid::Uuid::new_v4().simple().to_string();
        let own = format!("http://192.168.1.2:8080/{token}");
        let link = format!("http://192.168.1.3:8081/{}", uuid::Uuid::new_v4().simple());
        let sharing = Arc::new(Sharing::new("发送端".into(), own.clone()));
        let (_stop, receiver_stop) = watch::channel(false);
        let receiver = Receiver {
            token: token.clone(),
            directory: PathBuf::new(),
            stop: receiver_stop,
            slots: Arc::new(Semaphore::new(4)),
            sharing: Some(sharing.clone()),
        };
        assert!(sharing.screen_key(&link).await.is_err());
        let source: SocketAddr = "192.168.1.3:8081".parse().unwrap();
        let registration = Registration {
            device: Connection { name: "手机".into(), link: link.clone() },
            screen_proof: proof(&sharing.pin, "screen-register", &link, &own)
                .finalize().into_bytes().to_vec(),
        };
        register_peer(State(receiver.clone()), ConnectInfo(source), Path(token.clone()), Json(registration))
            .await.unwrap();
        let expected: [u8; 32] = proof(&sharing.pin, "screen-key", &link, &own)
            .finalize().into_bytes().into();
        assert_eq!(sharing.screen_key(&link).await.unwrap(), expected);
        sharing.publish_screen(link, vec![1, 2, 3]).await;
        let read = |ip| screen(State(receiver.clone()), ConnectInfo(ip), Path(token.clone()));
        assert!(read(source).await.is_ok());
        assert!(read("192.168.1.4:8081".parse().unwrap()).await.is_err());
        sharing.clear_screen().await;
        assert!(read(source).await.is_err());
    }

    #[tokio::test]
    async fn verifies_pairing_proof_and_stops_clipboard_access() {
        let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).await.unwrap();
        let address = listener.local_addr().unwrap();
        let token = uuid::Uuid::new_v4().simple().to_string();
        let link = format!("http://{address}/{token}");
        let sharing = Arc::new(Sharing::new("接收设备".into(), link.clone()));
        let (stop, receiver_stop) = watch::channel(false);
        let receiver = Receiver {
            token,
            directory: PathBuf::new(),
            stop: receiver_stop,
            slots: Arc::new(Semaphore::new(4)),
            sharing: Some(sharing.clone()),
        };
        let server = tokio::spawn(async move {
            axum::serve(
                listener,
                receiver_routes(receiver).into_make_service_with_connect_info::<SocketAddr>(),
            )
            .await
            .unwrap();
        });

        let client = client().unwrap();
        let nonce = uuid::Uuid::new_v4().simple().to_string();
        let url = format!("http://{address}/pair");
        let denied = client
            .post(&url)
            .json(&Pair {
                nonce: nonce.clone(),
                proof: vec![0; 32],
            })
            .send()
            .await
            .unwrap();
        assert_eq!(denied.status(), StatusCode::FORBIDDEN);
        let request = Pair {
            proof: proof(&sharing.pin, "client", &nonce, "")
                .finalize()
                .into_bytes()
                .to_vec(),
            nonce: nonce.clone(),
        };
        let accepted: Paired = client
            .post(url)
            .json(&request)
            .send()
            .await
            .unwrap()
            .json()
            .await
            .unwrap();
        assert_eq!(accepted.device.link, link);
        assert!(
            proof(&sharing.pin, "server", &nonce, &link)
                .verify_slice(&accepted.proof)
                .is_ok()
        );
        assert!(
            proof(&sharing.pin, "server", &nonce, "other")
                .verify_slice(&accepted.proof)
                .is_err()
        );

        let url = format!("{link}/clipboard");
        let result = client.put(&url).body("剪贴板文字").send().await.unwrap();
        assert_eq!(result.status(), StatusCode::NO_CONTENT);
        assert_eq!(
            sharing.received_clipboard().await.as_deref(),
            Some("剪贴板文字")
        );
        stop.send(true).unwrap();
        let denied = client.put(url).body("已关闭").send().await.unwrap();
        assert_eq!(denied.status(), StatusCode::GONE);
        server.abort();
    }
}
