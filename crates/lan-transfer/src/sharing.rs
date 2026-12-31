pub mod input;
use crate::{HttpError, Receiver, authorized, invite_url, lan_ip};
use axum::body::Bytes;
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
    sync::Arc,
    time::{Duration, Instant},
};
use tokio::sync::Mutex;
use url::Url;

#[derive(Deserialize, Serialize)]
pub(crate) struct Registration {
    #[serde(flatten)]
    device: Connection,
    #[serde(default)]
    screen_proof: Vec<u8>,
    #[serde(default)]
    sessions: bool,
}

mod screen;
pub(crate) use screen::serve as screen;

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
    #[serde(default)]
    sessions: bool,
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

#[derive(Clone, Serialize)]
pub struct Invitation {
    pub auto_pair: bool,
    pub id: String,
    pub name: String,
    pub ip: Ipv4Addr,
}

struct Request {
    info: Invitation,
    reply: tokio::sync::oneshot::Sender<(bool, bool)>,
}

#[derive(Deserialize, Serialize)]
pub(crate) struct Proposal {
    #[serde(default)]
    auto_pair: bool,
    public: Vec<u8>,
    name: String,
    nonce: String,
}

#[derive(Serialize, Deserialize)]
pub(crate) struct Accepted {
    #[serde(default)]
    auto_pair: bool,
    public: Vec<u8>,
    paired: Paired,
}

use ring::agreement::{EphemeralPrivateKey, UnparsedPublicKey, X25519};

fn ephemeral() -> Result<(EphemeralPrivateKey, Vec<u8>), &'static str> {
    let key = EphemeralPrivateKey::generate(&X25519, &ring::rand::SystemRandom::new())
        .map_err(|_| "无法生成会话密钥")?;
    let public = key.compute_public_key().map_err(|_| "无法生成公钥")?;
    Ok((key, public.as_ref().to_vec()))
}

fn session_secret(key: EphemeralPrivateKey, public: Vec<u8>, nonce: &str) -> Result<String, &'static str> {
    ring::agreement::agree_ephemeral(key, &UnparsedPublicKey::new(&X25519, public), |raw| {
        use sha2::Digest;
        format!("{:x}", Sha256::new().chain_update(b"autobackup-pair-v1").chain_update(raw)
            .chain_update(nonce.as_bytes()).finalize())
    }).map_err(|_| "会话密钥无效")
}

struct Approval {
    auto_pair: bool,
    resumed: Option<String>,
    secret: String,
    ip: Ipv4Addr,
    name: String,
    issued: Instant,
}

struct Pairing {
    approved: HashMap<String, Approval>,
    pin: String,
    pending: Option<(String, Instant)>,
}

impl Pairing {
    fn new() -> Self {
        Self {
            pin: random_token()[..12].to_owned(),
            pending: None,
            approved: HashMap::new(),
        }
    }
}

fn random_token() -> String {
    uuid::Uuid::new_v4().simple().to_string()
}

struct Peer {
    library: library::Library,
    trust_id: Option<String>,
    upload: Option<outgoing::Pending>,
    // Dropping this specific session wakes viewers even on remote leave or replacement.
    lifetime: tokio::sync::watch::Sender<()>,
    device: Connection,
    grant: String,
    key: [u8; 32],
    missed: u32,
    input: input::Channel,
    history: crate::history::History<Message>,
    last_incoming: u64,
    message_changed: Arc<tokio::sync::Notify>,
    sent: u64,
    received: u64,
}

type OnPair = Box<dyn Fn(&Connection) + Send + Sync>;

struct PairingTrust<'a> {
    dial: bool,
    secret: &'a str,
    resumed: Option<&'a str>,
}

const CONNECTIONS_FULL: &str = "连接数量已满。";
const DISCONNECTED: &str = "已断开连接。";

pub mod library;
mod outgoing;
pub mod trust;

pub struct Sharing {
    pub(crate) traffic: Arc<std::sync::atomic::AtomicU64>,
    pub message_changed: Arc<tokio::sync::Notify>,
    commits: Arc<()>,
    input_until: std::sync::atomic::AtomicU64,
    started: Instant,
    library_provider: std::sync::OnceLock<Arc<dyn library::Provider>>,
    trust_file: std::sync::OnceLock<std::path::PathBuf>,
    paused: trust::Pauses,
    pub room: crate::room::Room,
    on_pair: std::sync::OnceLock<OnPair>,
    http: std::sync::OnceLock<reqwest::Client>,
    pairing: Mutex<Pairing>,
    request: Mutex<Option<Request>>,
    requests: Mutex<(Instant, u32)>,
    resume_requests: Mutex<(Instant, u32)>,
    presence_requests: Mutex<(Instant, u32)>,
    own: Connection,
    peers: Mutex<HashMap<String, Peer>>,
    screen: screen::Screen,
    pointer: Mutex<Option<Pointer>>,
    clips: Mutex<Option<Pointer>>,
    attempts: Mutex<(Instant, u32)>,
    clipboard: Mutex<Option<String>>,
}

pub fn valid_name(name: &str) -> bool {
    !name.trim().is_empty() && name.len() <= 96 && !name.chars().any(char::is_control)
}

impl Sharing {
    // A short priority window covers bursts and drag keepalives. An idle
    // grant must not throttle another device for the remainder of a session.
    pub fn note_input(&self) {
        self.input_until.fetch_max(
            self.started.elapsed().as_millis() as u64 + 750,
            std::sync::atomic::Ordering::Relaxed,
        );
    }

    pub fn interactive(&self) -> bool {
        self.input_until.load(std::sync::atomic::Ordering::Relaxed)
            > self.started.elapsed().as_millis() as u64
    }

    pub fn browser_address(&self) -> &str {
        self.own.link.trim_start_matches("http://").split('/').next().unwrap_or_default()
    }

    pub fn on_pair(&self, handler: impl Fn(&Connection) + Send + Sync + 'static) {
        let _ = self.on_pair.set(Box::new(handler));
    }

    pub(crate) fn new(name: String, url: String) -> Self {
        Self {
            traffic: Default::default(),
            message_changed: Default::default(),
            commits: Arc::new(()),
            input_until: Default::default(),
            started: Instant::now(),
            library_provider: Default::default(),
            trust_file: Default::default(),
            paused: Default::default(),
            room: Default::default(),
            on_pair: Default::default(),
            http: std::sync::OnceLock::new(),
            pairing: Mutex::new(Pairing::new()),
            request: Mutex::default(),
            requests: Mutex::new((Instant::now(), 0)),
            resume_requests: Mutex::new((Instant::now(), 0)),
            presence_requests: Mutex::new((Instant::now(), 0)),
            own: Connection { name, link: url },
            peers: Mutex::default(),
            screen: Default::default(),
            pointer: Mutex::default(),
            clips: Mutex::default(),
            attempts: Mutex::new((Instant::now(), 0)),
            clipboard: Mutex::default(),
        }
    }

    // Registration and screen reads verify the socket source against the
    // advertised address. Keep all session traffic on that same interface.
    pub fn client(&self) -> Result<reqwest::Client, String> {
        if let Some(client) = self.http.get() {
            return Ok(client.clone());
        }
        let http = self.dedicated_client()?;
        Ok(self.http.get_or_init(|| http).clone())
    }

    /// A separate connection pool for I/O running on an independent runtime.
    /// Keep the same local interface, proxy and redirect restrictions.
    pub fn dedicated_client(&self) -> Result<reqwest::Client, String> {
        let ip = Url::parse(&self.own.link)
            .ok()
            .and_then(|url| url.host_str()?.parse::<Ipv4Addr>().ok())
            .ok_or("本机共享地址无效，请重新开启共享。")?;
        client(Some(IpAddr::V4(ip)))
    }

    pub async fn invitation(&self) -> Option<Invitation> {
        let slot = self.request.lock().await;
        slot.as_ref().filter(|r| !r.reply.is_closed()).map(|r| r.info.clone())
    }

    pub async fn answer(&self, id: &str, accept: bool) -> Result<(), String> {
        self.answer_with(id, accept, false).await
    }

    pub async fn answer_with(&self, id: &str, accept: bool, auto_pair: bool) -> Result<(), String> {
        let mut slot = self.request.lock().await;
        if !slot.as_ref().is_some_and(|r| r.info.id == id) {
            return Err("请求已失效。".into());
        }
        let request = slot.take().ok_or("请求已失效。")?;
        request.reply.send((accept, accept && request.info.auto_pair && auto_pair)).map_err(|_| "请求已过期。".to_owned())
    }

    pub async fn pin(&self) -> String {
        self.pairing.lock().await.pin.clone()
    }

    fn issue(&self, token: &str) -> Connection {
        let base = self.own.link.rsplit_once('/').unwrap().0;
        Connection {
            name: self.own.name.clone(),
            link: format!("{base}/{token}"),
        }
    }

    pub async fn watch_connection(&self, link: &str) -> Option<(String, tokio::sync::watch::Receiver<()>)> {
        let peers = self.peers.lock().await;
        let peer = peers.get(link)?;
        Some((peer.device.name.clone(), peer.lifetime.subscribe()))
    }

    pub async fn connections(&self) -> Vec<Connection> {
        self.peers
            .lock()
            .await
            .values()
            .map(|peer| peer.device.clone())
            .collect()
    }

    pub async fn reconnecting(&self) -> Vec<String> {
        self.peers
            .lock()
            .await
            .values()
            .filter(|peer| peer.missed >= 2)
            .map(|peer| peer.device.link.clone())
            .collect()
    }

    pub(super) async fn granted_link(&self, token: &str) -> Result<String, HttpError> {
        self.peers
            .lock()
            .await
            .values()
            .find(|peer| peer.grant == token)
            .map(|peer| peer.device.link.clone())
            .ok_or((StatusCode::GONE, "连接已失效"))
    }

    async fn remember(
        self: &Arc<Self>,
        device: Connection,
        grant: String,
        key: [u8; 32],
        sessions: bool,
        trust: Option<PairingTrust<'_>>,
    ) -> Result<(), String> {
        let link = device.link.clone();
        let mut peers = self.peers.lock().await;
        let endpoint = link.rsplit_once('/').unwrap().0;
        if peers.len() >= 32
            && !peers
                .keys()
                .any(|k| k.rsplit_once('/').unwrap().0 == endpoint)
        {
            return Err(CONNECTIONS_FULL.into());
        }
        // A disconnect can win while registration is in flight. Serialize the
        // final check and insertion with remove_peer, including across a roam.
        let paused = self.paused.lock().await;
        let trust_id = if let Some(trust) = trust {
            if trust.resumed.is_some_and(|id| paused.contains(id)) {
                return Err(DISCONNECTED.into());
            }
            Some(self.save_trust(&device, trust.dial, trust.secret, trust.resumed)?)
        } else { None };
        peers.retain(|k, p| k.rsplit_once('/').unwrap().0 != endpoint
            && (trust_id.is_none() || p.trust_id != trust_id));
        peers.insert(
            link.clone(),
            Peer {
                library: trust_id.as_deref().and_then(|id| self.trusted(id))
                    .map(|peer| library::Library::restore(peer.library)).unwrap_or_default(),
                trust_id,
                upload: None,
                lifetime: tokio::sync::watch::channel(()).0,
                device,
                grant,
                key,
                missed: 0,
                input: input::Channel::default(),
                history: Default::default(),
                last_incoming: 0,
                message_changed: self.message_changed.clone(),
                sent: 0,
                received: 0,
            },
        );
        let connected = peers[&link].device.clone();
        drop(paused);
        drop(peers);
        if let Some(handler) = self.on_pair.get() {
            handler(&connected);
        }
        if sessions {
            let weak = Arc::downgrade(self);
            let http = self.client()?;
            tokio::spawn(async move {
                loop {
                    tokio::time::sleep(Duration::from_secs(5)).await;
                    let Some(active) = weak.upgrade() else { break };
                    if !active.peers.lock().await.contains_key(&link) {
                        break;
                    }
                    let status = http
                        .get(format!("{link}/session"))
                        .send()
                        .await
                        .ok()
                        .map(|r| r.status());
                    active.record_status(&link, status).await;
                }
            });
        }
        Ok(())
    }

    async fn record_status(&self, link: &str, status: Option<StatusCode>) {
        let mut peers = self.peers.lock().await;
        let Some(peer) = peers.get_mut(link) else {
            return;
        };
        if status == Some(StatusCode::NO_CONTENT) {
            peer.missed = 0;
        } else if status == Some(StatusCode::GONE) || peer.missed >= 23 {
            peers.remove(link);
        } else {
            peer.missed += 1;
            peer.input = input::Channel::default();
        }
    }

    async fn remove_peer(&self, link: &str) -> Result<(), String> {
        let mut peers = self.peers.lock().await;
        let mut paused = self.paused.lock().await;
        let peer = peers.remove(link).ok_or("设备已断开。")?;
        if let Some(id) = peer.trust_id {
            paused.insert(id);
        }
        Ok(())
    }

    pub async fn disconnect(&self, link: &str) -> Result<(), String> {
        self.remove_peer(link).await?;
        // Local revocation takes effect even when the other side is offline.
        let _ = self
            .client()?
            .delete(format!("{link}/session"))
            .timeout(Duration::from_secs(2))
            .send()
            .await;
        Ok(())
    }

    pub async fn received_clipboard(&self) -> Option<String> {
        self.clipboard.lock().await.clone()
    }

    pub async fn connect(self: &Arc<Self>, peer: Device, pin: String) -> Result<(), String> {
        self.connect_with(peer, Some(pin)).await
    }

    pub async fn connect_with(self: &Arc<Self>, peer: Device, code: Option<String>) -> Result<(), String> {
        self.connect_preference(peer, code, false).await.map(|_| ())
    }

    pub async fn connect_preference(self: &Arc<Self>, peer: Device, code: Option<String>, auto_pair: bool) -> Result<bool, String> {
        self.connect_inner(peer, code, auto_pair, None).await
    }

    async fn connect_inner(self: &Arc<Self>, peer: Device, code: Option<String>, auto_pair: bool, resume: Option<&trust::Trusted>) -> Result<bool, String> {
        if code.as_ref().is_some_and(|pin| pin.len() != 12 || !pin.bytes().all(|b| b.is_ascii_hexdigit())) {
            return Err("请输入对方显示的 12 位配对码。".into());
        }
        if !lan_ip(peer.ip) || peer.port == 0 || !valid_name(&peer.name) {
            return Err("设备或配对码无效。".into());
        }
        if self
            .own
            .link
            .starts_with(&format!("http://{}:{}/", peer.ip, peer.port))
        {
            return Err("请选择另一台设备。".into());
        }
        if self.own.link.starts_with(&format!("http://{}:", peer.ip)) {
            return Err("两端 IP 相同，请检查 VPN 并选择不同的局域网地址。".into());
        }
        let client = self.client()?;
        let nonce = uuid::Uuid::new_v4().simple().to_string();
        let request = code.is_none();
        let mut pin = code.unwrap_or_default().to_ascii_lowercase();
        let mut private = None;
        let builder = if request {
            let (key, public) = ephemeral()?;
            private = Some(key);
            let proposal = Proposal { public, name: self.own.name.clone(), nonce: nonce.clone(), auto_pair };
            if let Some(saved) = resume {
                let signature = saved.authenticate(&proposal).finalize().into_bytes().to_vec();
                client.post(format!("http://{}:{}/pair/resume", peer.ip, peer.port))
                    .json(&trust::Resume { id: saved.id(), signature, proposal })
            } else {
                client.post(format!("http://{}:{}/pair/request", peer.ip, peer.port))
                    .timeout(Duration::from_secs(50))
                    .json(&proposal)
            }
        } else {
            client
            .post(format!("http://{}:{}/pair", peer.ip, peer.port))
            .json(&Pair {
                proof: proof(&pin, "client", &nonce, "")
                    .finalize()
                    .into_bytes()
                    .to_vec(),
                nonce: nonce.clone(),
            })
        };
        let response = builder.send()
            .await
            .map_err(|e| {
                if request && e.is_timeout() { "配对请求超时，可改用配对码。" } else if e.is_timeout() {
                    "连接超时，请检查网段间双向路由、防火墙、VPN 和访客隔离。"
                } else {
                    "无法连接对方，请确认共享已开启，核对地址和端口，检查本机网络选择及局域网权限。"
                }
            })?;
        if !response.status().is_success() {
            return Err(match response.status() {
                StatusCode::FORBIDDEN if request => "对方拒绝了配对请求。",
                StatusCode::REQUEST_TIMEOUT => "对方未及时确认，请重新配对。",
                StatusCode::CONFLICT => "对方正在处理其他请求，请稍后重试。",
                StatusCode::NOT_FOUND | StatusCode::METHOD_NOT_ALLOWED if request => "对方不支持直接配对，请改用配对码。",
                StatusCode::FORBIDDEN => "配对码错误或已更新，请输入对方当前的 12 位配对码。",
                StatusCode::TOO_MANY_REQUESTS => "配对尝试过于频繁，请等一分钟再试。",
                StatusCode::NOT_FOUND | StatusCode::METHOD_NOT_ALLOWED => {
                    "请使用「附近设备与共享」的本机地址，勿使用临时接收链接。"
                }
                _ => "对方暂时无法配对，请重新开启共享。",
            }
            .into());
        }
        let mut enroll = false;
        let paired: Paired = if let Some(key) = private {
            let accepted: Accepted = response.json().await.map_err(|_| "配对响应无效。")?;
            pin = session_secret(key, accepted.public, &nonce)?;
            if let Some(saved) = resume {
                pin = saved.bind(&pin, &nonce);
            }
            enroll = auto_pair && accepted.auto_pair;
            accepted.paired
        } else {
            response.json().await.map_err(|_| "配对响应无效。")?
        };
        let connection = paired.device;
        if proof(&pin, if enroll { "server-auto" } else { "server" }, &nonce, &connection.link)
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
        let grant = random_token();
        let own = self.issue(&grant);
        let registered = client
            .post(format!("{}/peer", connection.link))
            .json(&Registration {
                device: own.clone(),
                sessions: true,
                screen_proof: proof(&pin, if enroll { "register-auto" } else { "screen-register" }, &own.link, &connection.link)
                    .finalize()
                    .into_bytes()
                    .to_vec(),
            })
            .send()
            .await
            .map_err(|_| "无法建立双向连接。")?;
        if !registered.status().is_success() {
            return Err(match registered.status() {
                StatusCode::BAD_REQUEST => {
                    "对方看到的来源地址与本机共享地址不同，请切换到同一局域网的网卡后重试。"
                }
                StatusCode::FORBIDDEN => "配对凭据已失效，请重新扫描二维码或输入最新配对码。",
                StatusCode::TOO_MANY_REQUESTS => "对方连接数量已满，请先断开闲置设备。",
                _ => "对方拒绝了双向连接。",
            }
            .into());
        }
        let key = proof(&pin, "screen-key", &own.link, &connection.link)
            .finalize()
            .into_bytes()
            .into();
        let resumed = resume.map(|s| s.id());
        let trust = (enroll || resumed.is_some()).then_some(PairingTrust {
            dial: true, secret: &pin, resumed: resumed.as_deref(),
        });
        let link = connection.link.clone();
        if let Err(error) = self.remember(connection, grant, key, paired.sessions, trust).await {
            // The remote may already have replaced the grant named by the
            // user's original DELETE. Revoke just the newly issued grant.
            if error == DISCONNECTED {
                let _ = client.delete(format!("{link}/session"))
                    .timeout(Duration::from_secs(2)).send().await;
            }
            return Err(error);
        }
        Ok(enroll)
    }

    pub async fn screen_key(&self, link: &str) -> Result<[u8; 32], String> {
        self.peers
            .lock()
            .await
            .get(link)
            .map(|peer| peer.key)
            .ok_or_else(|| "请先配对设备。".into())
    }

    pub async fn send_clipboard(&self, link: &str, text: String) -> Result<(), String> {
        if text.is_empty() || text.len() > CLIPBOARD_LIMIT {
            return Err("剪贴板文本需要在 1 到 65536 字节之间。".into());
        }
        if !self.peers.lock().await.contains_key(link) {
            return Err("请先配对设备。".into());
        }
        let response = self
            .client()?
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

fn client(local: Option<IpAddr>) -> Result<reqwest::Client, String> {
    reqwest::Client::builder()
        .local_address(local)
        .no_proxy()
        .redirect(reqwest::redirect::Policy::none())
        .timeout(Duration::from_secs(6))
        .build()
        .map_err(|_| "无法初始化局域网连接。".into())
}

pub(crate) async fn request_pair(
    State(receiver): State<Receiver>,
    ConnectInfo(source): ConnectInfo<SocketAddr>,
    Json(proposal): Json<Proposal>,
) -> Result<Json<Accepted>, HttpError> {
    authorized(&receiver, &receiver.token)?;
    let sharing = receiver.sharing.as_ref().ok_or((StatusCode::NOT_FOUND, "共享未开启"))?;
    let IpAddr::V4(ip) = source.ip() else { return Err((StatusCode::BAD_REQUEST, "地址无效")); };
    if !lan_ip(ip) || !valid_name(&proposal.name) || !crate::valid_id(&proposal.nonce) {
        return Err((StatusCode::BAD_REQUEST, "设备无效"));
    }
    {
        let mut count = sharing.requests.lock().await;
        if count.0.elapsed() >= Duration::from_secs(60) {
            *count = (Instant::now(), 0);
        }
        if count.1 >= 10 {
            return Err((StatusCode::TOO_MANY_REQUESTS, "请求过于频繁"));
        }
        count.1 += 1;
    }
    let (key, public) = ephemeral().map_err(|e| (StatusCode::INTERNAL_SERVER_ERROR, e))?;
    let secret = session_secret(key, proposal.public, &proposal.nonce)
        .map_err(|e| (StatusCode::BAD_REQUEST, e))?;
    let (reply, answer) = tokio::sync::oneshot::channel();
    {
        let mut slot = sharing.request.lock().await;
        if slot.as_ref().is_some_and(|r| !r.reply.is_closed()) {
            return Err((StatusCode::CONFLICT, "等待确认"));
        }
        *slot = Some(Request {
            info: Invitation { id: random_token(), name: proposal.name.clone(), ip, auto_pair: proposal.auto_pair && sharing.trust_file.get().is_some() },
            reply,
        });
    }
    let auto_pair = match tokio::time::timeout(Duration::from_secs(45), answer).await {
        Ok(Ok((true, enabled))) => enabled,
        Ok(Ok((false, _))) => return Err((StatusCode::FORBIDDEN, "已拒绝")),
        _ => return Err((StatusCode::REQUEST_TIMEOUT, "请求超时")),
    };
    authorized(&receiver, &receiver.token)?;
    let approval = Approval { auto_pair, resumed: None, secret, ip, name: proposal.name, issued: Instant::now() };
    approve(sharing, approval, public, &proposal.nonce).await
}

pub(crate) async fn resume_pair(
    State(receiver): State<Receiver>,
    ConnectInfo(source): ConnectInfo<SocketAddr>,
    Json(request): Json<trust::Resume>,
) -> Result<Json<Accepted>, HttpError> {
    authorized(&receiver, &receiver.token)?;
    let sharing = receiver.sharing.as_ref().ok_or((StatusCode::NOT_FOUND, "共享未开启"))?;
    let denied = (StatusCode::FORBIDDEN, "需要重新配对");
    let IpAddr::V4(ip) = source.ip() else { return Err(denied) };
    let proposal = request.proposal;
    if !lan_ip(ip) || !valid_name(&proposal.name) || !crate::valid_id(&proposal.nonce)
        || request.id.len() != 64 || sharing.paused.lock().await.contains(&request.id) {
        return Err(denied);
    }
    {
        let mut requests = sharing.resume_requests.lock().await;
        if requests.0.elapsed() >= Duration::from_secs(10) {
            *requests = (Instant::now(), 0);
        }
        if requests.1 >= 64 {
            return Err((StatusCode::TOO_MANY_REQUESTS, "配对尝试过于频繁"));
        }
        requests.1 += 1;
    }
    let saved = sharing.trusted(&request.id).filter(|r| !r.dial).ok_or(denied)?;
    saved.authenticate(&proposal).verify_slice(&request.signature).map_err(|_| denied)?;
    let (key, public) = ephemeral().map_err(|_| denied)?;
    let secret = session_secret(key, proposal.public, &proposal.nonce).map_err(|_| denied)?;
    let approval = Approval {
        auto_pair: false, resumed: Some(request.id), secret: saved.bind(&secret, &proposal.nonce),
        ip, name: proposal.name, issued: Instant::now(),
    };
    approve(sharing, approval, public, &proposal.nonce).await
}

async fn approve(sharing: &Sharing, approval: Approval, public: Vec<u8>, nonce: &str) -> Result<Json<Accepted>, HttpError> {
    let token = random_token();
    let device = sharing.issue(&token);
    let auto_pair = approval.auto_pair;
    let signature = proof(&approval.secret, if auto_pair { "server-auto" } else { "server" }, nonce, &device.link)
        .finalize().into_bytes().to_vec();
    let mut pairing = sharing.pairing.lock().await;
    pairing.approved.retain(|_, a| a.issued.elapsed() < Duration::from_secs(15)
        && (approval.resumed.is_none() || a.resumed != approval.resumed));
    if pairing.approved.len() >= 32 {
        return Err((StatusCode::TOO_MANY_REQUESTS, "等待中的配对请求过多"));
    }
    pairing.approved.insert(token, approval);
    Ok(Json(Accepted { auto_pair, public, paired: Paired { device, proof: signature, sessions: true } }))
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
    let mut pairing = sharing.pairing.lock().await;
    if !crate::valid_id(&request.nonce)
        || proof(&pairing.pin, "client", &request.nonce, "")
            .verify_slice(&request.proof)
            .is_err()
    {
        return Err((StatusCode::FORBIDDEN, "配对码错误"));
    }
    let token = random_token();
    let device = sharing.issue(&token);
    pairing.pending = Some((token, Instant::now()));
    Ok(Json(Paired {
        proof: proof(&pairing.pin, "server", &request.nonce, &device.link)
            .finalize()
            .into_bytes()
            .to_vec(),
        device,
        sessions: true,
    }))
}

pub(crate) async fn register_peer(
    State(receiver): State<Receiver>,
    ConnectInfo(source): ConnectInfo<SocketAddr>,
    Path(token): Path<String>,
    Json(registration): Json<Registration>,
) -> Result<StatusCode, HttpError> {
    let device = registration.device;
    authorized(&receiver, &receiver.token)?;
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
    let mut pairing = sharing.pairing.lock().await;
    let own = sharing.issue(&token);
    let approval = pairing.approved.get(&token).filter(|a| a.name == device.name && IpAddr::V4(a.ip) == source.ip()
        && a.issued.elapsed() < Duration::from_secs(15));
    let enroll = approval.is_some_and(|a| a.auto_pair);
    let resumed = approval.and_then(|a| a.resumed.as_deref());
    let secret = if let Some(grant) = approval {
        &grant.secret
    } else if matches!(&pairing.pending, Some((pending, issued)) if *pending == token && issued.elapsed() < Duration::from_secs(30)) {
        &pairing.pin
    } else {
        return Err((StatusCode::FORBIDDEN, "配对凭据已失效"));
    };
    if proof(secret, if enroll { "register-auto" } else { "screen-register" }, &device.link, &own.link)
            .verify_slice(&registration.screen_proof)
            .is_err()
    {
        return Err((StatusCode::FORBIDDEN, "配对凭据已失效"));
    }
    let key = proof(secret, "screen-key", &device.link, &own.link)
        .finalize()
        .into_bytes()
        .into();
    let was_resume = resumed.is_some();
    let trust = (enroll || was_resume).then_some(PairingTrust { dial: false, secret, resumed });
    let result = sharing.remember(device, token.clone(), key, registration.sessions, trust).await;
    pairing.approved.remove(&token);
    result.map_err(|e| match e.as_str() {
        CONNECTIONS_FULL => (StatusCode::TOO_MANY_REQUESTS, "连接数量已满"),
        DISCONNECTED => (StatusCode::FORBIDDEN, "已断开连接"),
        _ => (StatusCode::FORBIDDEN, "无法恢复自动配对"),
    })?;
    if !was_resume {
        pairing.pin = random_token()[..12].to_owned();
        pairing.pending = None;
    }
    Ok(StatusCode::NO_CONTENT)
}

pub(crate) async fn heartbeat(
    State(receiver): State<Receiver>,
    Path(token): Path<String>,
) -> Result<StatusCode, HttpError> {
    crate::authorize_data(&receiver, &token).await?;
    Ok(StatusCode::NO_CONTENT)
}

pub(crate) async fn leave(
    State(receiver): State<Receiver>,
    Path(token): Path<String>,
) -> Result<StatusCode, HttpError> {
    let sharing = receiver
        .sharing
        .as_ref()
        .ok_or((StatusCode::NOT_FOUND, "未开启共享"))?;
    let link = sharing.granted_link(&token).await?;
    let _ = sharing.remove_peer(&link).await;
    Ok(StatusCode::NO_CONTENT)
}

/// Permission belongs to the validated endpoint at delivery time, not to
/// whatever permission the same peer may have when the native thread wakes.
#[derive(Debug, PartialEq, Eq)]
pub struct InputFrame {
    /// Local monotonic clock. Never sent on the wire.
    pub admitted_at: Instant,
    pub challenge: String,
    pub body: Bytes,
    pub keyboard: bool,
    /// Local consent for fixed desktop gestures, independent of the sender's endpoint.
    pub swipes: bool,
}

struct Pointer {
    // Parsed once for this immutable link. The peer grant remains revocable.
    source_ip: Option<IpAddr>,
    stream: Option<tokio::sync::oneshot::Sender<()>>,
    requested_keyboard: Option<Instant>,
    channel: Channel,
    swipes: bool,
    link: String,
    challenge: String,
    tx: tokio::sync::mpsc::Sender<InputFrame>,
}

impl Sharing {
    pub async fn allow_pointer(
        &self,
        link: String,
    ) -> tokio::sync::mpsc::Receiver<InputFrame> {
        self.allow_input(link, false).await
    }

    pub async fn allow_input(
        &self,
        link: String,
        keyboard: bool,
    ) -> tokio::sync::mpsc::Receiver<InputFrame> {
        self.allow_input_with_swipes(link, keyboard, false).await
    }

    pub async fn allow_input_with_swipes(
        &self,
        link: String,
        keyboard: bool,
        swipes: bool,
    ) -> tokio::sync::mpsc::Receiver<InputFrame> {
        let channel = if keyboard {
            Channel::Keyboard
        } else {
            Channel::Mouse
        };
        Self::subscribe(&self.pointer, link, channel, keyboard || swipes).await
    }

    pub async fn keyboard_request(&self) -> Option<String> {
        let slot = self.pointer.lock().await;
        let session = slot.as_ref()?;
        let recent = session.requested_keyboard?.elapsed() < Duration::from_secs(60);
        (recent && !session.tx.is_closed()).then(|| session.link.clone())
    }

    /// Called only after local approval. Keep the queue and challenge intact
    /// so a pointer-only crossing can finish (including any held buttons).
    pub async fn upgrade_pointer(&self, link: &str) -> bool {
        self.update_mouse(link, |session| {
            session.channel = Channel::Keyboard;
            session.swipes = true;
            session.requested_keyboard = None;
        })
        .await
    }

    /// A switch on the receiver changes only future desktop gesture permission.
    pub async fn set_pointer_swipes(&self, link: &str, enabled: bool) -> bool {
        self.update_mouse(link, |session| session.swipes = enabled)
            .await
    }

    async fn update_mouse(&self, link: &str, update: impl FnOnce(&mut Pointer)) -> bool {
        let mut slot = self.pointer.lock().await;
        let Some(session) = slot.as_mut() else {
            return false;
        };
        if session.link != link
            || session.channel != Channel::Mouse
            || !self.peers.lock().await.contains_key(link)
            || session.tx.is_closed()
        {
            return false;
        }
        update(session);
        true
    }

    pub async fn allow_typing(&self, link: String) -> tokio::sync::mpsc::Receiver<InputFrame> {
        Self::subscribe(&self.pointer, link, Channel::Typing, false).await
    }

    pub async fn allow_clips(&self, link: String) -> tokio::sync::mpsc::Receiver<InputFrame> {
        Self::subscribe(&self.clips, link, Channel::Clipboard, false).await
    }

    async fn subscribe(
        slot: &Mutex<Option<Pointer>>,
        link: String,
        channel: Channel,
        swipes: bool,
    ) -> tokio::sync::mpsc::Receiver<InputFrame> {
        let (tx, rx) = tokio::sync::mpsc::channel(8);
        let source_ip = invite_url(&link).and_then(|url| match url.host()? {
            url::Host::Ipv4(ip) => Some(IpAddr::V4(ip)),
            _ => None,
        });
        *slot.lock().await = Some(Pointer {
            source_ip,
            stream: None,
            requested_keyboard: None,
            channel,
            swipes,
            link,
            challenge: uuid::Uuid::new_v4().to_string(),
            tx,
        });
        rx
    }
}

pub mod pointer_stream;
pub(crate) use pointer_stream::{keyboard, pointer};

pub(crate) async fn typing(
    State(receiver): State<Receiver>,
    ConnectInfo(source): ConnectInfo<SocketAddr>,
    Path(token): Path<String>,
    body: Bytes,
) -> Result<String, HttpError> {
    deliver(receiver, source, token, body, Channel::Typing).await
}

pub(crate) async fn clips(
    State(receiver): State<Receiver>,
    ConnectInfo(source): ConnectInfo<SocketAddr>,
    Path(token): Path<String>,
    body: Bytes,
) -> Result<String, HttpError> {
    deliver(receiver, source, token, body, Channel::Clipboard).await
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Channel { Mouse, Keyboard, Typing, Clipboard }

async fn deliver(receiver: Receiver, source: SocketAddr, token: String, body: Bytes, channel: Channel) -> Result<String, HttpError> {
    admit(&receiver, source, &token, body, channel, None).await
}

async fn admit(
    receiver: &Receiver,
    source: SocketAddr,
    token: &str,
    body: Bytes,
    channel: Channel,
    stream: Option<(&str, u64)>,
) -> Result<String, HttpError> {
    use tokio::sync::mpsc::error::TrySendError;

    let denied = (StatusCode::FORBIDDEN, "未允许鼠标共享");
    let sharing = receiver.sharing.as_ref().ok_or(denied)?;
    authorized(receiver, &receiver.token)?;
    let subscription = match channel {
        Channel::Clipboard => &sharing.clips,
        _ => &sharing.pointer,
    };
    let mut slot = subscription.lock().await;
    let session = slot.as_mut().ok_or(denied)?;
    if session.tx.is_closed() || session.source_ip != Some(source.ip()) {
        return Err(denied);
    }
    // Take the same subscription → peers lock order as update_mouse.
    // One indexed lookup per packet. Never cache permission across packets.
    let mut peers = sharing.peers.lock().await;
    let check = |peers: &HashMap<String, Peer>, link: &str| {
        if peers.get(link).is_some_and(|peer| peer.grant == token) {
            Ok(())
        } else if peers.values().any(|peer| peer.grant == token) {
            Err(denied)
        } else {
            Err((StatusCode::GONE, "连接已失效"))
        }
    };
    check(&peers, &session.link)?;
    authorized(receiver, &receiver.token)?;
    // An empty probe can notify the receiver, never extend a grant. Typing
    // alone and clipboard sync are independent of cross-screen control.
    if channel == Channel::Keyboard && session.channel == Channel::Mouse && body.is_empty() {
        session.requested_keyboard = Some(Instant::now());
    }
    if channel != session.channel && !(channel == Channel::Mouse && session.channel == Channel::Keyboard) {
        return Err(denied);
    }
    if body.is_empty() {
        return Ok(session.challenge.clone());
    }
    if stream.is_some_and(|(id, _)| session.stream.is_none() || id != session.challenge) {
        return Err(denied);
    }
    let tx = session.tx.clone();
    let challenge = match stream {
        Some((id, _)) => std::borrow::Cow::Borrowed(id),
        None => std::borrow::Cow::Owned(session.challenge.clone()),
    };
    let swipes = session.swipes;
    let permit = match tx.try_reserve() {
        Ok(permit) => permit,
        Err(TrySendError::Full(_)) if matches!(channel, Channel::Mouse | Channel::Keyboard) => {
            // Backpressure stays within the sender's 450 ms deadline. Never
            // block a new grant or skip an action while waiting for space.
            drop(peers);
            drop(slot);
            let permit = tokio::time::timeout(Duration::from_millis(120), tx.reserve())
                .await
                .map_err(|_| (StatusCode::SERVICE_UNAVAILABLE, "接收端输入繁忙"))?
                .map_err(|_| denied)?;
            slot = subscription.lock().await;
            peers = sharing.peers.lock().await;
            let current = slot.as_ref().filter(|s| s.tx.same_channel(&tx)).ok_or(denied)?;
            check(&peers, &current.link)?;
            permit
        }
        Err(_) => return Err(denied),
    };
    let session = slot.as_mut().filter(|s| {
        s.tx.same_channel(&tx) && !tx.is_closed() && s.challenge == challenge
    }).ok_or(denied)?;
    authorized(receiver, &receiver.token)?;
    if matches!(channel, Channel::Mouse | Channel::Keyboard | Channel::Typing) {
        sharing.note_input();
    }
    permit.send(InputFrame {
        admitted_at: Instant::now(),
        challenge: match stream {
            Some((id, seq)) => pointer_stream::challenge(id, channel == Channel::Keyboard, seq),
            None => challenge.into_owned(),
        },
        body,
        keyboard: matches!(channel, Channel::Keyboard | Channel::Typing),
        // A blocked request must still have permission when space becomes
        // available and cannot inherit a grant made while it was waiting.
        swipes: swipes && session.swipes,
    });
    drop(peers);
    if stream.is_some() {
        return Ok(String::new());
    }
    session.stream.take();
    session.challenge = uuid::Uuid::new_v4().to_string();
    Ok(session.challenge.clone())
}

pub(crate) async fn clipboard(
    State(receiver): State<Receiver>,
    Path(token): Path<String>,
    text: String,
) -> Result<StatusCode, HttpError> {
    crate::authorize_data(&receiver, &token).await?;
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

#[derive(Clone, Serialize)]
pub struct Message {
    pub timestamp: u64,
    pub mine: bool,
    pub text: String,
    // Download IDs are assigned locally after the receiver has persisted a file.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub file_id: Option<String>,
    // A local upload handle lets the sender find its own File, never a download.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub sent_id: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub file_bytes: Option<u64>,
}

impl Sharing {
    pub(super) async fn received_file(&self, grant: &str, record: crate::Record) {
        if let Some(peer) = self.peers.lock().await.values_mut().find(|peer| peer.grant == grant) {
            peer.record(false, record.name, Some((record.bytes, record.id)));
        }
    }
}

impl Peer {
    fn append(&mut self, mine: bool, text: String) {
        self.record(mine, text, None);
    }

    fn record(&mut self, mine: bool, text: String, file: Option<(u64, String)>) {
        let timestamp = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap_or_default()
            .as_millis() as u64;
        let (file_bytes, local_id) = file.unzip();
        let (file_id, sent_id) = if mine { (None, local_id) } else { (local_id, None) };
        self.history.push(Message { mine, text, timestamp, file_id, sent_id, file_bytes });
        if !mine {
            self.last_incoming = self.history.revision;
            self.message_changed.notify_one();
        }
    }
}

use ring::aead::{Aad, CHACHA20_POLY1305, LessSafeKey, Nonce, UnboundKey};

fn chat_key(secret: &[u8; 32], grant: &str) -> LessSafeKey {
    let mut mac = Hmac::<Sha256>::new_from_slice(secret).expect("session key");
    mac.update(b"autobackup/chat/v1:");
    mac.update(grant.as_bytes());
    LessSafeKey::new(
        UnboundKey::new(&CHACHA20_POLY1305, &mac.finalize().into_bytes()).expect("32 bytes"),
    )
}

impl Sharing {
    pub async fn message_versions(&self) -> HashMap<String, (u64, u64)> {
        self.peers.lock().await.iter()
            .map(|(link, p)| (link.clone(), (p.history.revision, p.last_incoming)))
            .collect()
    }

    pub async fn message_page(&self, link: &str, after: Option<u64>) -> Option<crate::history::Page<Message>> {
        self.peers.lock().await.get(link).map(|p| p.history.page(after))
    }

    pub async fn messages(&self, link: &str) -> Vec<Message> {
        self.peers
            .lock()
            .await
            .get(link)
            .map(|p| p.history.page(None).items)
            .unwrap_or_default()
    }

    pub async fn send_message(&self, link: &str, text: String) -> Result<(), String> {
        if text.trim().is_empty() || text.len() > 4096 {
            return Err("消息不能为空或超过 4096 字节。".into());
        }
        let (secret, seq) = {
            let mut peers = self.peers.lock().await;
            let peer = peers.get_mut(link).ok_or("设备已断开。")?;
            peer.sent += 1;
            (peer.key, peer.sent)
        };
        let grant = link.rsplit('/').next().ok_or("设备地址无效")?;
        let mut body = text.as_bytes().to_vec();
        let mut nonce = [0; 12];
        nonce[4..].copy_from_slice(&seq.to_be_bytes());
        chat_key(&secret, grant)
            .seal_in_place_append_tag(Nonce::assume_unique_for_key(nonce), Aad::empty(), &mut body)
            .map_err(|_| "消息加密失败")?;
        body.extend_from_slice(&seq.to_be_bytes());
        let response = self
            .client()?
            .post(format!("{link}/message"))
            .body(body)
            .send()
            .await
            .map_err(|_| "未收到发送确认，请检查连接。")?;
        if response.status() != StatusCode::NO_CONTENT {
            return Err("发送失败，请确认双方已更新并重新配对。".into());
        }
        if let Some(peer) = self
            .peers
            .lock()
            .await
            .get_mut(link)
            .filter(|p| p.key == secret)
        {
            peer.append(true, text);
        }
        Ok(())
    }
}

pub(crate) async fn message(
    State(receiver): State<Receiver>,
    ConnectInfo(source): ConnectInfo<SocketAddr>,
    Path(token): Path<String>,
    body: Bytes,
) -> Result<StatusCode, HttpError> {
    crate::authorize_data(&receiver, &token).await?;
    let denied = (StatusCode::FORBIDDEN, "消息无效");
    let sharing = receiver.sharing.as_ref().ok_or(denied)?;
    let mut peers = sharing.peers.lock().await;
    let peer = peers
        .values_mut()
        .find(|p| p.grant == token)
        .ok_or(denied)?;
    if !(25..=4120).contains(&body.len())
        || !matches!(invite_url(&peer.device.link).and_then(|url|url.host_str().map(str::to_owned)),Some(ip) if ip==source.ip().to_string())
    {
        return Err(denied);
    }
    let (ciphertext, counter) = body.split_at(body.len() - 8);
    let seq = u64::from_be_bytes(counter.try_into().map_err(|_| denied)?);
    if seq <= peer.received {
        return Err(denied);
    }
    let mut nonce = [0; 12];
    nonce[4..].copy_from_slice(counter);
    let mut data = ciphertext.to_vec();
    let plain = chat_key(&peer.key, &token)
        .open_in_place(Nonce::assume_unique_for_key(nonce), Aad::empty(), &mut data)
        .map_err(|_| denied)?;
    let text = std::str::from_utf8(plain).map_err(|_| denied)?;
    if text.trim().is_empty() {
        return Err(denied);
    }
    peer.received = seq;
    peer.append(false, text.to_owned());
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

    pub(super) async fn input_pair() -> (Receiver, SocketAddr, String, String) {
        let token = random_token();
        let grant = random_token();
        let source = "192.168.1.3:8081".parse().unwrap();
        let link = format!("http://{source}/{}", random_token());
        let sharing = Arc::new(Sharing::new("本机".into(), format!("http://192.168.1.2:8080/{token}")));
        let peer = Connection { name: "电脑".into(), link: link.clone() };
        sharing.remember(peer, grant.clone(), [1; 32], false, None).await.unwrap();
        let receiver = Receiver {
            traffic: Default::default(),
            token,
            directory: PathBuf::new(),
            stop: watch::channel(false).1,
            slots: Arc::new(Semaphore::new(4)),
            sharing: Some(sharing),
            web: None,
        };
        (receiver, source, grant, link)
    }

    #[tokio::test]
    async fn keyboard_requests_are_scoped_to_an_active_mouse_grant() {
        let (receiver, source, grant, link) = input_pair().await;
        let sharing = receiver.sharing.as_ref().unwrap();
        let probe = |ip, body| deliver(receiver.clone(), ip, grant.clone(), body, Channel::Keyboard);
        let _typing = sharing.allow_typing(link.clone()).await;
        assert_eq!(probe(source, Bytes::new()).await.unwrap_err().0, StatusCode::FORBIDDEN);
        assert!(!sharing.upgrade_pointer(&link).await);
        assert_eq!(sharing.keyboard_request().await, None);
        let mouse = sharing.allow_pointer(link.clone()).await;
        assert!(probe("192.168.1.4:8081".parse().unwrap(), Bytes::new()).await.is_err());
        assert!(probe(source, Bytes::from_static(b"key")).await.is_err());
        assert_eq!(sharing.keyboard_request().await, None);
        assert!(probe(source, Bytes::new()).await.is_err());
        assert_eq!(sharing.keyboard_request().await.as_ref(), Some(&link));
        assert!(!sharing.upgrade_pointer("another peer").await);
        assert!(probe(source, Bytes::new()).await.is_err());
        drop(mouse);
        assert_eq!(sharing.keyboard_request().await, None);
        assert!(!sharing.upgrade_pointer(&link).await);
    }

    #[tokio::test]
    async fn live_mouse_swipe_grant_preserves_challenge_and_never_enables_keys() {
        let (receiver, source, grant, link) = input_pair().await;
        let sharing = receiver.sharing.as_ref().unwrap();
        let send = |body| {
            deliver(
                receiver.clone(),
                source,
                grant.clone(),
                body,
                Channel::Mouse,
            )
        };
        assert!(!sharing.set_pointer_swipes(&link, true).await);
        let mut inbox = sharing.allow_pointer(link.clone()).await;
        assert!(!sharing.set_pointer_swipes("another peer", true).await);
        let first = send(Bytes::new()).await.unwrap();
        let second = send(Bytes::from_static(b"down")).await.unwrap();
        assert!(sharing.set_pointer_swipes(&link, true).await);
        assert_eq!(send(Bytes::new()).await.unwrap(), second);
        let key = deliver(
            receiver.clone(),
            source,
            grant.clone(),
            Bytes::new(),
            Channel::Keyboard,
        );
        assert_eq!(key.await.unwrap_err().0, StatusCode::FORBIDDEN);
        let third = send(Bytes::from_static(b"drag")).await.unwrap();
        assert!(sharing.set_pointer_swipes(&link, false).await);
        assert_eq!(send(Bytes::new()).await.unwrap(), third);
        send(Bytes::from_static(b"up")).await.unwrap();
        for (challenge, swipes) in [(first, false), (second, true), (third, false)] {
            let frame = inbox.try_recv().unwrap();
            assert_eq!(frame.challenge, challenge);
            assert_eq!(frame.swipes, swipes);
            assert!(!frame.keyboard);
        }
        drop(inbox);
        assert!(!sharing.set_pointer_swipes(&link, true).await);
        let _inbox = sharing.allow_pointer(link.clone()).await;
        sharing.remove_peer(&link).await.unwrap();
        assert!(!sharing.set_pointer_swipes(&link, true).await);
    }

    #[tokio::test]
    async fn swipe_permission_follows_local_mouse_grant_not_sender_endpoint() {
        let (receiver, source, grant, link) = input_pair().await;
        let sharing = receiver.sharing.as_ref().unwrap();
        let send = |channel| {
            deliver(
                receiver.clone(),
                source,
                grant.clone(),
                Bytes::from_static(b"frame"),
                channel,
            )
        };
        let mut mouse = sharing
            .allow_input_with_swipes(link.clone(), false, true)
            .await;
        send(Channel::Mouse).await.unwrap();
        let frame = mouse.try_recv().unwrap();
        assert!(frame.swipes && !frame.keyboard);
        for upgrade in [false, true] {
            let mut inbox = sharing.allow_input(link.clone(), !upgrade).await;
            if upgrade {
                send(Channel::Mouse).await.unwrap();
                assert!(sharing.upgrade_pointer(&link).await);
                assert!(!inbox.try_recv().unwrap().swipes);
            }
            assert!(!sharing.set_pointer_swipes(&link, false).await);
            for channel in [Channel::Mouse, Channel::Keyboard] {
                send(channel).await.unwrap();
                let frame = inbox.try_recv().unwrap();
                assert!(frame.swipes);
                assert_eq!(frame.keyboard, channel == Channel::Keyboard);
            }
        }
        let mut typed = sharing.allow_typing(link.clone()).await;
        let mut clips = sharing.allow_clips(link.clone()).await;
        assert!(!sharing.set_pointer_swipes(&link, true).await);
        assert_eq!(
            send(Channel::Mouse).await.unwrap_err().0,
            StatusCode::FORBIDDEN
        );
        send(Channel::Typing).await.unwrap();
        send(Channel::Clipboard).await.unwrap();
        assert!(!typed.try_recv().unwrap().swipes);
        assert!(!clips.try_recv().unwrap().swipes);
    }

    #[tokio::test]
    async fn waiting_for_queue_capacity_cannot_extend_a_swipe_grant() {
        let (receiver, source, grant, link) = input_pair().await;
        let sharing = receiver.sharing.as_ref().unwrap();
        let send = || {
            deliver(
                receiver.clone(),
                source,
                grant.clone(),
                Bytes::from_static(b"drag"),
                Channel::Mouse,
            )
        };
        for initial in [false, true] {
            let mut inbox = sharing
                .allow_input_with_swipes(link.clone(), false, initial)
                .await;
            while inbox.capacity() > 0 {
                send().await.unwrap();
            }
            let (reply, ()) = tokio::join!(biased; send(), async {
                assert!(sharing.set_pointer_swipes(&link, !initial).await);
                assert_eq!(inbox.try_recv().unwrap().swipes, initial);
            });
            reply.unwrap();
            while inbox.len() > 1 {
                assert_eq!(inbox.try_recv().unwrap().swipes, initial);
            }
            assert!(!inbox.try_recv().unwrap().swipes);
        }
    }

    #[tokio::test]
    async fn trackpad_burst_waits_for_injection_and_preserves_challenge_order() {
        let (receiver, source, grant, link) = input_pair().await;
        let sharing = receiver.sharing.as_ref().unwrap();
        for channel in [Channel::Mouse, Channel::Keyboard] {
            let mut inbox = sharing.allow_input(link.clone(), channel == Channel::Keyboard).await;
            let send = |body| deliver(receiver.clone(), source, grant.clone(), body, channel);
            let mut expected = std::collections::VecDeque::new();
            let verify = |frame: InputFrame, (challenge, body)| {
                assert!(frame.admitted_at <= Instant::now());
                assert_eq!(frame.challenge, challenge);
                assert_eq!(frame.body, body);
                assert_eq!(frame.keyboard, channel == Channel::Keyboard);
                assert_eq!(frame.swipes, channel == Channel::Keyboard);
            };
            let mut challenge = send(Bytes::new()).await.unwrap();
            while inbox.capacity() > 0 {
                let body = Bytes::from(vec![inbox.capacity() as u8]);
                expected.push_back((challenge, body.clone()));
                challenge = send(body).await.unwrap();
            }
            // Poll the next request while the queue is full, then make room.
            let body = Bytes::from_static(b"scroll");
            let (reply, ()) = tokio::join!(biased; send(body.clone()), async {
                assert_eq!(send(Bytes::new()).await.unwrap(), challenge);
                verify(inbox.try_recv().unwrap(), expected.pop_front().unwrap());
            });
            let next = reply.unwrap();
            assert_ne!(next, challenge);
            assert_eq!(send(Bytes::new()).await.unwrap(), next);
            expected.push_back((challenge, body));
            for packet in expected {
                verify(inbox.try_recv().unwrap(), packet);
            }
            assert!(inbox.is_empty());
        }
    }

    #[tokio::test]
    async fn delayed_pointer_input_cannot_outlive_its_grant_or_connection() {
        let (receiver, source, grant, link) = input_pair().await;
        let sharing = receiver.sharing.as_ref().unwrap();
        let send = |body| deliver(receiver.clone(), source, grant.clone(), body, Channel::Mouse);
        for disconnect in [false, true] {
            let mut inbox = sharing.allow_pointer(link.clone()).await;
            while inbox.capacity() > 0 {
                send(Bytes::from_static(b"motion")).await.unwrap();
            }
            let challenge = send(Bytes::new()).await.unwrap();
            let error = send(Bytes::from_static(b"stalled")).await.unwrap_err();
            assert_eq!(error.0, StatusCode::SERVICE_UNAVAILABLE);
            assert_eq!(send(Bytes::new()).await.unwrap(), challenge);

            let mut replacement = None;
            let (reply, ()) = tokio::join!(biased; send(Bytes::from_static(b"stale")), async {
                if disconnect {
                    sharing.remove_peer(&link).await.unwrap();
                } else {
                    replacement = Some(sharing.allow_pointer(link.clone()).await);
                }
                inbox.try_recv().unwrap();
            });
            assert_eq!(reply.unwrap_err().0, if disconnect { StatusCode::GONE } else { StatusCode::FORBIDDEN });
            assert_eq!(inbox.len(), inbox.max_capacity() - 1);
            assert!(replacement.is_none_or(|rx| rx.is_empty()));
        }
    }

    #[tokio::test]
    async fn screen_access_requires_registered_peer_and_matching_address() {
        let token = uuid::Uuid::new_v4().simple().to_string();
        let own = format!("http://192.168.1.2:8080/{token}");
        let link = format!("http://192.168.1.3:8081/{}", uuid::Uuid::new_v4().simple());
        let sharing = Arc::new(Sharing::new("发送端".into(), own.clone()));
        let (_stop, receiver_stop) = watch::channel(false);
        let receiver = Receiver {
            traffic: Default::default(),
            token: token.clone(),
            directory: PathBuf::new(),
            stop: receiver_stop,
            slots: Arc::new(Semaphore::new(4)),
            sharing: Some(sharing.clone()),
            web: None,
        };
        assert!(sharing.screen_key(&link).await.is_err());
        let source: SocketAddr = "192.168.1.3:8081".parse().unwrap();
        let pin = sharing.pin().await;
        sharing.pairing.lock().await.pending = Some((token.clone(), Instant::now()));
        let registration = Registration {
            sessions: true,
            device: Connection {
                name: "手机".into(),
                link: link.clone(),
            },
            screen_proof: proof(&pin, "screen-register", &link, &own)
                .finalize()
                .into_bytes()
                .to_vec(),
        };
        register_peer(
            State(receiver.clone()),
            ConnectInfo(source),
            Path(token.clone()),
            Json(registration),
        )
        .await
        .unwrap();
        let expected: [u8; 32] = proof(&pin, "screen-key", &link, &own)
            .finalize()
            .into_bytes()
            .into();
        assert_eq!(sharing.screen_key(&link).await.unwrap(), expected);
        let send = |ip, bytes| {
            deliver(receiver.clone(), ip, token.clone(), bytes, Channel::Mouse)
        };
        assert!(send(source, Bytes::new()).await.is_err());
        let mut inbox = sharing.allow_pointer(link.clone()).await;
        assert!(
            send("192.168.1.4:8081".parse().unwrap(), Bytes::new())
                .await
                .is_err()
        );
        let challenge = send(source, Bytes::new()).await.unwrap();
        let next = send(source, Bytes::from_static(b"packet")).await.unwrap();
        assert_ne!(challenge, next);
        assert_eq!(inbox.recv().await.unwrap().challenge, challenge);
        drop(inbox);
        assert!(send(source, Bytes::new()).await.is_err());
        let keys = || deliver(receiver.clone(), source, token.clone(), Bytes::new(), Channel::Keyboard);
        let clip = || clips(State(receiver.clone()), ConnectInfo(source), Path(token.clone()), Bytes::new());
        let _mouse = sharing.allow_pointer(link.clone()).await;
        assert!(keys().await.is_err());
        assert!(clip().await.is_err());
        let _keys = sharing.allow_input(link.clone(), true).await;
        assert!(keys().await.is_ok());
        assert!(clip().await.is_err());
        let clips_rx = sharing.allow_clips(link.clone()).await;
        assert_ne!(keys().await.unwrap(), clip().await.unwrap());
        drop(clips_rx);
        assert!(clip().await.is_err());
        assert!(keys().await.is_ok());
        let typing_only = || typing(State(receiver.clone()), ConnectInfo(source), Path(token.clone()), Bytes::new());
        assert!(typing_only().await.is_err());
        let mut typed = sharing.allow_typing(link.clone()).await;
        assert!(keys().await.is_err());
        assert!(send(source, Bytes::new()).await.is_err());
        let challenge = typing_only().await.unwrap();
        let next = typing(State(receiver.clone()), ConnectInfo(source), Path(token.clone()), Bytes::from_static(b"key")).await.unwrap();
        assert_ne!(challenge, next);
        let frame = typed.recv().await.unwrap();
        assert!(frame.keyboard);
        assert_eq!(frame.challenge, challenge);
        drop(typed);
        assert!(typing_only().await.is_err());
        sharing.publish_screen(link, vec![1, 2, 3]).await;
        let read = |ip| {
            screen(
                State(receiver.clone()),
                ConnectInfo(ip),
                Path(token.clone()),
                Default::default(),
            )
        };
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
            traffic: Default::default(),
            token,
            directory: PathBuf::new(),
            stop: receiver_stop,
            slots: Arc::new(Semaphore::new(4)),
            sharing: Some(sharing.clone()),
            web: None,
        };
        let server = tokio::spawn(async move {
            axum::serve(
                listener,
                receiver_routes(receiver).into_make_service_with_connect_info::<SocketAddr>(),
            )
            .await
            .unwrap();
        });

        let client = client(None).unwrap();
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
        let pin = sharing.pin().await;
        let request = Pair {
            proof: proof(&pin, "client", &nonce, "")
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
        assert_ne!(accepted.device.link, link);
        let link = accepted.device.link;
        let grant = link.rsplit_once('/').unwrap().1.to_owned();
        assert!(sharing.granted_link(&grant).await.is_err());
        assert!(
            proof(&pin, "server", &nonce, &link)
                .verify_slice(&accepted.proof)
                .is_ok()
        );
        assert!(
            proof(&pin, "server", &nonce, "other")
                .verify_slice(&accepted.proof)
                .is_err()
        );

        let remote = Connection {
            name: "电脑".into(),
            link: "http://192.168.1.1:9123/0123456789abcdef0123456789abcdef".into(),
        };
        sharing
            .remember(remote, grant, [1; 32], false, None)
            .await
            .unwrap();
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
    #[tokio::test]
    async fn single_use_pairing_is_bound_to_grant_and_revoked_independently() {
        let token = random_token();
        let sharing = Arc::new(Sharing::new(
            "电脑".into(),
            format!("http://192.168.1.1:8000/{token}"),
        ));
        let (_stop, stop) = watch::channel(false);
        let receiver = Receiver {
            traffic: Default::default(),
            token,
            directory: PathBuf::new(),
            stop,
            slots: Arc::new(Semaphore::new(4)),
            sharing: Some(sharing.clone()),
            web: None,
        };
        let pin = sharing.pin().await;
        let nonce = random_token();
        let request = || {
            Json(Pair {
                nonce: nonce.clone(),
                proof: proof(&pin, "client", &nonce, "")
                    .finalize()
                    .into_bytes()
                    .to_vec(),
            })
        };
        let issued = pair(State(receiver.clone()), request())
            .await
            .unwrap()
            .0
            .device
            .link;
        let grant = issued.rsplit_once('/').unwrap().1.to_owned();
        let source: SocketAddr = "192.168.1.2:4567".parse().unwrap();
        let link = format!("http://192.168.1.2:8765/{}", random_token());
        let register = |key: &str| {
            register_peer(
                State(receiver.clone()),
                ConnectInfo(source),
                Path(grant.clone()),
                Json(Registration {
                    device: Connection {
                        name: "手机".into(),
                        link: link.clone(),
                    },
                    screen_proof: proof(key, "screen-register", &link, &issued)
                        .finalize()
                        .into_bytes()
                        .to_vec(),
                    sessions: true,
                }),
            )
        };
        assert!(register("wrong").await.is_err());
        assert!(sharing.connections().await.is_empty());
        assert!(register(&pin).await.is_ok());
        assert_ne!(sharing.pin().await, pin);
        assert!(register(&pin).await.is_err());
        assert!(pair(State(receiver.clone()), request()).await.is_err());
        let other = random_token();
        let tablet = Connection {
            name: "平板".into(),
            link: format!("http://192.168.1.3:8765/{}", random_token()),
        };
        sharing
            .remember(tablet.clone(), other.clone(), [5; 32], false, None)
            .await
            .unwrap();
        assert!(
            heartbeat(State(receiver.clone()), Path(grant.clone()))
                .await
                .is_ok()
        );
        leave(State(receiver.clone()), Path(grant.clone()))
            .await
            .unwrap();
        assert!(
            heartbeat(State(receiver.clone()), Path(grant.clone()))
                .await
                .is_err()
        );
        assert!(
            clipboard(State(receiver.clone()), Path(grant), "stale".into())
                .await
                .is_err()
        );
        assert!(sharing.screen_key(&link).await.is_err());
        assert!(sharing.screen_key(&tablet.link).await.is_ok());
        assert!(heartbeat(State(receiver), Path(other)).await.is_ok());
    }

    #[tokio::test]
    async fn temporary_outage_recovers_but_closed_or_expired_session_is_not_restored() {
        let sharing = Arc::new(Sharing::new(
            "本机".into(),
            format!("http://192.168.1.3:8000/{}", random_token()),
        ));
        for closed in [false, true] {
            let device = Connection {
                name: "手机".into(),
                link: format!("http://192.168.1.4:8001/{}", random_token()),
            };
            let link = device.link.clone();
            sharing
                .remember(device, random_token(), [3; 32], false, None)
                .await
                .unwrap();
            sharing.record_status(&link, None).await;
            assert!(sharing.reconnecting().await.is_empty());
            sharing.record_status(&link, None).await;
            assert_eq!(sharing.reconnecting().await, vec![link.clone()]);
            sharing
                .record_status(&link, Some(StatusCode::NO_CONTENT))
                .await;
            assert!(sharing.reconnecting().await.is_empty());
            assert_eq!(sharing.screen_key(&link).await.unwrap(), [3; 32]);
            if closed {
                sharing.record_status(&link, Some(StatusCode::GONE)).await;
            } else {
                for _ in 0..24 {
                    sharing.record_status(&link, None).await;
                }
            }
            sharing
                .record_status(&link, Some(StatusCode::NO_CONTENT))
                .await;
            assert!(sharing.connections().await.is_empty());
        }
    }
}
