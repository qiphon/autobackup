use crate::lan_sharing::session_files;
#[cfg(desktop)]
use crate::lan_sharing::shared;
use autobackup_lan::sharing::Sharing;
use base64::{Engine, engine::general_purpose::STANDARD};
use ring::aead::{Aad, LessSafeKey, Nonce, UnboundKey, CHACHA20_POLY1305};
use ring::rand::SecureRandom;
use std::{sync::{Arc, atomic::{AtomicU64, Ordering}}, time::Duration};
use tauri::{AppHandle, Manager};
use tokio::sync::{Mutex, watch};

const MAX: usize = 1_500_000;
const JPEG_MAX: usize = MAX / 4 * 3;
// Never reuse a cursor on stop/start within the same paired connection.
static NEXT_FRAME: AtomicU64 = AtomicU64::new(1);

// Holding an Arc<Sharing> keeps its peer table alive after the owning Session
// has stopped. Follow both signals without reacquiring the Nearby lock.
#[derive(Clone)]
struct CastLifetime {
    shutdown: watch::Receiver<bool>,
    peer: watch::Receiver<()>,
}

impl CastLifetime {
    fn check(&self) -> Result<(), String> {
        if *self.shutdown.borrow() || self.shutdown.has_changed().unwrap_or(true) {
            return Err("共享已关闭。".into());
        }
        if self.peer.has_changed().unwrap_or(true) { return Err("设备已断开。".into()); }
        Ok(())
    }

    async fn run<T>(&mut self, task: impl std::future::Future<Output = Result<T, String>>) -> Result<T, String> {
        self.check()?;
        let result = tokio::select! {
            biased;
            _ = self.shutdown.changed() => return Err("共享已关闭。".into()),
            _ = self.peer.changed() => return Err("设备已断开。".into()),
            result = task => result,
        };
        // The task may have completed in the same poll as shutdown.
        self.check()?;
        result
    }
}

struct Sender {
    sharing: Arc<Sharing>,
    link: String,
    lifetime: CastLifetime,
    key: Arc<LessSafeKey>,
    id: uuid::Uuid,
    last: Option<Arc<[u8]>>,
}

#[derive(Default)]
pub struct Cast(Mutex<Option<Sender>>);

pub(crate) fn cipher(bytes: &[u8; 32]) -> LessSafeKey {
    LessSafeKey::new(UnboundKey::new(&CHACHA20_POLY1305, bytes).expect("32-byte key"))
}

// The legacy packet is also used by pointer input. Binary JPEG authenticates
// both a distinct protocol label and its cursor, keeping the old wire intact.
pub(crate) fn seal(key: &LessSafeKey, frame: String) -> Result<Vec<u8>, String> {
    encrypt(key, frame.into_bytes(), &[])
}

fn encrypt(key: &LessSafeKey, mut data: Vec<u8>, aad: &[u8]) -> Result<Vec<u8>, String> {
    encrypt_after(key, &mut data, 0, aad)?;
    Ok(data)
}

// Stream framing reserves two bytes before the encrypted payload. The
// existing nonce, tag and AAD format is identical to the HTTP payload.
#[cfg(any(target_os = "macos", test))]
pub(crate) fn seal_framed(key: &LessSafeKey, data: &mut Vec<u8>) -> Result<(), String> {
    encrypt_after(key, data, 2, &[])
}

fn encrypt_after(key: &LessSafeKey, data: &mut Vec<u8>, prefix: usize, aad: &[u8]) -> Result<(), String> {
    let plain = data.get_mut(prefix..).filter(|p| !p.is_empty() && p.len() <= MAX)
        .ok_or("投屏画面大小异常。")?;
    let mut nonce = [0u8; 12];
    ring::rand::SystemRandom::new().fill(&mut nonce).map_err(|_| "无法创建投屏会话。")?;
    let tag = key.seal_in_place_separate_tag(Nonce::assume_unique_for_key(nonce), Aad::from(aad), plain)
        .map_err(|_| "投屏加密失败。")?;
    data.extend_from_slice(tag.as_ref());
    data.extend_from_slice(&nonce);
    Ok(())
}

fn decrypt<'a>(key: &LessSafeKey, data: &'a mut [u8], aad: &[u8]) -> Result<&'a [u8], String> {
    if !(29..=MAX+28).contains(&data.len()) { return Err("投屏数据无效。".into()); }
    let (body, nonce) = data.split_at_mut(data.len() - 12);
    let nonce = Nonce::try_assume_unique_for_key(nonce).map_err(|_| "投屏数据无效。")?;
    let plain = key.open_in_place(nonce, Aad::from(aad), body).map_err(|_| "画面验证失败，请重新配对。")?;
    Ok(plain)
}

pub(crate) fn open_packet<'a>(key: &LessSafeKey, data: &'a mut [u8]) -> Result<&'a [u8], String> {
    decrypt(key, data, &[])
}

pub(crate) fn open(key: &LessSafeKey, data: &mut [u8]) -> Result<String, String> {
    String::from_utf8(open_packet(key, data)?.to_vec()).map_err(|_| "投屏数据无效。".into())
}

fn label(seq: u64) -> String { format!("autobackup/jpeg-v1/{seq}") }

impl Sender {
    async fn publish(&mut self, bytes: &[u8]) -> Result<u8, String> {
        self.lifetime.check()?;
        if bytes.is_empty() || self.last.as_deref() == Some(bytes) {
            return self.lifetime.run(async { Ok(self.sharing.screen_pulse(&self.link).await) }).await;
        }
        if bytes.len() > JPEG_MAX || !bytes.starts_with(&[0xff, 0xd8, 0xff]) {
            return Err("投屏画面无效。".into());
        }
        let seq = NEXT_FRAME.fetch_add(1, Ordering::Relaxed);
        let packet = encrypt(&self.key, bytes.to_vec(), label(seq).as_bytes())?;
        let jpeg = Arc::<[u8]>::from(bytes);
        self.last = Some(jpeg.clone());
        let key = self.key.clone();
        self.lifetime.run(async {
            Ok(self.sharing.publish_jpeg(self.link.clone(), seq, packet, move || {
                seal(&key, STANDARD.encode(&jpeg))
            }).await)
        }).await
    }
}

async fn stop_session(app: &AppHandle, id: Option<uuid::Uuid>) {
    let state = app.state::<Cast>();
    let mut slot = state.0.lock().await;
    if id.is_some_and(|id| slot.as_ref().is_none_or(|s| s.id != id)) { return; }
    if let Some(sender) = slot.take() {
        sender.sharing.clear_screen().await;
        #[cfg(mobile)]
        let _ = crate::lan_sharing::native::<serde_json::Value>(app, "screenStop", ()).await;
    }
}

pub(crate) async fn stop(app: &AppHandle) { stop_session(app, None).await; }

#[tauri::command]
pub async fn screen_stop(app: AppHandle) { stop(&app).await; }

#[tauri::command]
pub async fn screen_active(app: AppHandle) -> bool {
    let state = app.state::<Cast>();
    let slot = state.0.lock().await;
    slot.as_ref().is_some_and(|sender| sender.lifetime.check().is_ok())
}

#[tauri::command]
pub async fn screen_start(
    app: AppHandle,
    link: String,
    edge: Option<u16>,
    audio: Option<bool>,
) -> Result<String, String> {
    #[cfg(desktop)]
    let _ = audio;
    let edge = edge.unwrap_or(1440);
    if !matches!(edge, 960 | 1440 | 1920 | 2560) { return Err("无效的投屏画质。".into()); }
    let (sharing, shutdown) = session_files(&app).await?;
    let (_, peer) = sharing.watch_connection(&link).await.ok_or("设备已断开。")?;
    let lifetime = CastLifetime { shutdown, peer };
    let key = Arc::new(cipher(&sharing.screen_key(&link).await?));
    let id = uuid::Uuid::new_v4();
    let state = app.state::<Cast>();
    {
        let mut slot = state.0.lock().await;
        lifetime.check()?;
        if slot.is_some() { return Err("请先停止当前投屏。".into()); }
        *slot = Some(Sender { sharing, link, lifetime: lifetime.clone(), key, id, last: None });
    }
    #[cfg(mobile)]
    {
        let mut lifetime = lifetime;
        let audio = audio.unwrap_or(false);
        let start = crate::lan_sharing::native::<serde_json::Value>(
            &app, "screenStart", serde_json::json!({ "edge": edge, "audio": audio }),
        );
        if lifetime.run(start).await.is_err() {
            stop_session(&app, Some(id)).await;
            return Err(if audio {
                "未能开始投屏。请确认连接、录屏及录音权限，或关闭共享声音后重试。"
            } else {
                "未能开始投屏，请确认连接和系统录屏授权。"
            }.into());
        }
        tauri::async_runtime::spawn(pump(app.clone(), id, lifetime));
    }
    Ok(id.to_string())
}

#[cfg(mobile)]
#[derive(serde::Deserialize)]
struct Capture {
    ended: bool,
    seq: u64,
    #[serde(default)]
    jpeg: String,
}

#[cfg(mobile)]
async fn pump(app: AppHandle, id: uuid::Uuid, mut lifetime: CastLifetime) {
    let start = std::time::Instant::now();
    let mut next = tokio::time::Instant::now();
    let mut after = 0;
    let mut pressure = 0u8;
    loop {
        let frame = lifetime.run(async {
            tokio::time::sleep_until(next).await;
            next = tokio::time::Instant::now() + Duration::from_millis(67 + 30 * u64::from(pressure));
            let args = serde_json::json!({ "after": after, "pressure": pressure });
            crate::lan_sharing::native::<Capture>(&app, "screenFrame", args).await
        }).await;
        let state = app.state::<Cast>();
        let mut slot = state.0.lock().await;
        let Some(sender) = slot.as_mut().filter(|s| s.id == id) else { return };
        let Ok(frame) = frame else { break };
        if frame.ended || (frame.seq == 0 && start.elapsed() >= Duration::from_secs(10)) { break; }
        let jpeg = if frame.seq > after {
            if frame.jpeg.is_empty() || frame.jpeg.len() > MAX { break; }
            let Ok(bytes) = STANDARD.decode(frame.jpeg) else { break };
            after = frame.seq;
            bytes
        } else {
            Vec::new()
        };
        let Ok(level) = sender.publish(&jpeg).await else { break };
        pressure = level;
    }
    stop_session(&app, Some(id)).await;
}

#[tauri::command]
pub async fn screen_frame(app: AppHandle, request: tauri::ipc::Request<'_>) -> Result<u8, String> {
    let id = request.headers().get("x-cast-id").and_then(|v| v.to_str().ok())
        .and_then(|id| uuid::Uuid::parse_str(id).ok()).ok_or("投屏标识无效。")?;
    let decoded;
    let bytes = match request.body() {
        tauri::ipc::InvokeBody::Raw(data) => data,
        tauri::ipc::InvokeBody::Json(serde_json::Value::Array(values)) if values.len() <= JPEG_MAX => {
            decoded = values.iter().map(|v| v.as_u64().and_then(|n| u8::try_from(n).ok()))
                .collect::<Option<Vec<_>>>().ok_or("投屏画面无效。")?;
            &decoded
        }
        _ => return Err("投屏画面无效。".into()),
    };
    let state = app.state::<Cast>();
    let mut slot = state.0.lock().await;
    let sender = slot.as_mut().filter(|s| s.id == id).ok_or("投屏已停止。")?;
    sender.publish(bytes).await
}

fn unpack(key: &LessSafeKey, mut data: Vec<u8>, seq: u64) -> Result<Vec<u8>, String> {
    let jpeg = if seq == 0 {
        STANDARD.decode(decrypt(key, &mut data, &[])?).map_err(|_| "画面格式无效。")?
    } else {
        let size = decrypt(key, &mut data, label(seq).as_bytes())?.len();
        data.truncate(size);
        data
    };
    if jpeg.len() > JPEG_MAX || !jpeg.starts_with(&[0xff, 0xd8, 0xff]) {
        return Err("画面格式无效。".into());
    }
    Ok(jpeg)
}

#[tauri::command]
pub async fn screen_read(app: AppHandle, link: String, after: Option<u64>) -> Result<tauri::ipc::Response, String> {
    let (sharing, shutdown) = session_files(&app).await?;
    let (_, peer) = sharing.watch_connection(&link).await.ok_or("设备已断开。")?;
    let mut lifetime = CastLifetime { shutdown, peer };
    let key = cipher(&sharing.screen_key(&link).await?);
    let task = async {
        let after = after.unwrap_or(0);
        let mut response = sharing.client()?.get(format!("{link}/screen"))
            .header("x-cast-format", "jpeg-v1").header("x-cast-after", after)
            .timeout(Duration::from_secs(3)).send().await.map_err(|_| "设备无法连接。")?;
        if !response.status().is_success() { return Err("等待对方向本机投屏…".into()); }
        let seq = match response.headers().get("x-cast-seq") {
            Some(v) => v.to_str().ok().and_then(|v| v.parse::<u64>().ok()).filter(|n| *n != 0)
                .ok_or("画面序号无效。")?,
            None => 0, // Legacy sender ignored the format request.
        };
        let age = response.headers().get("x-cast-age-ms")
            .and_then(|v| v.to_str().ok()?.parse::<u64>().ok()).unwrap_or(0).min(u32::MAX as u64) as u32;
        let mut data = Vec::new();
        let mut interval = 0;
        if response.status() == reqwest::StatusCode::NO_CONTENT {
            if seq == 0 || seq != after { return Err("画面序号无效。".into()); }
        } else {
            if seq != 0 && seq <= after { return Err("画面序号无效。".into()); }
            let max = if seq == 0 { MAX } else { JPEG_MAX };
            while let Some(chunk) = response.chunk().await.map_err(|_| "画面中断。")? {
                if data.len() + chunk.len() > max + 28 { return Err("投屏画面过大。".into()); }
                data.extend_from_slice(&chunk);
            }
            // Pace actual encrypted payload to ~20 Mbit/s, ~8 Mbit/s while input is active.
            interval = (data.len() as u32).div_ceil(if sharing.interactive() { 1000 } else { 2500 });
            data = unpack(&key, data, seq)?;
        }
        // Binary IPC trailer (big endian): u64 cursor, u32 frame age, u32 minimum period.
        data.extend_from_slice(&seq.to_be_bytes());
        data.extend_from_slice(&age.to_be_bytes());
        data.extend_from_slice(&interval.to_be_bytes());
        Ok(tauri::ipc::Response::new(data))
    };
    lifetime.run(task).await
}

#[cfg(test)]
mod stream_tests;

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn only_selected_peer_can_open_intact_frames() {
        let key = cipher(&[1; 32]);
        let mut packet = seal(&key, "jpeg".into()).unwrap();
        assert_eq!(open(&key, &mut packet.clone()).unwrap(), "jpeg");
        assert!(open(&cipher(&[2; 32]), &mut packet.clone()).is_err());
        packet[0] ^= 1;
        assert!(open(&key, &mut packet).is_err());
    }
}

#[tauri::command]
pub fn screen_platform() -> &'static str { std::env::consts::OS }

// Each peer owns one opaque window label. Never expose connection URLs in labels.
#[cfg(desktop)]
#[derive(Default)]
pub struct Viewer(Mutex<std::collections::HashMap<String, String>>);

#[cfg(desktop)]
#[tauri::command]
pub async fn open_cast_window(
    window: tauri::WebviewWindow,
    viewer: tauri::State<'_, Viewer>,
    link: String,
    close: bool,
) -> Result<(), String> {
    if window.label() != "main" {
        return Err("请从主窗口打开投屏。".into());
    }
    let mut windows = viewer.0.lock().await;
    let app = window.app_handle();
    let existing = windows.get(&link).and_then(|label| app.get_webview_window(label));
    if close {
        if let Some(existing) = existing {
            existing.close().map_err(|e| e.to_string())?;
        }
        windows.remove(&link);
    } else if let Some(existing) = existing {
        existing.unminimize().map_err(|e| e.to_string())?;
        existing.set_focus().map_err(|e| e.to_string())?;
    } else {
        let (sharing, shutdown) = session_files(app).await?;
        let (name, peer) = sharing.watch_connection(&link).await.ok_or("设备已断开。")?;
        let mut lifetime = CastLifetime { shutdown, peer };
        lifetime.check()?;
        let label = format!("cast-viewer-{}", uuid::Uuid::new_v4());
        let child = tauri::WebviewWindowBuilder::new(app, label.clone(), tauri::WebviewUrl::App("index.html".into()))
            .title(name)
            .inner_size(960.0, 640.0)
            .min_inner_size(360.0, 300.0)
            .build()
            .map_err(|e| e.to_string())?;
        let (closed, mut destroyed) = tokio::sync::watch::channel(());
        child.on_window_event(move |event| {
            if matches!(event, tauri::WindowEvent::Destroyed) {
                let _ = closed.send(());
            }
        });
        windows.insert(link, label.clone());
        let handle = app.clone();
        tauri::async_runtime::spawn(async move {
            let closed = async { let _ = destroyed.changed().await; Ok(()) };
            if lifetime.run(closed).await.is_err() {
                if let Some(view) = handle.get_webview_window(&label) {
                    let _ = view.destroy();
                }
            }
            let state = handle.state::<Viewer>();
            state.0.lock().await.retain(|_, current| *current != label);
        });
    }
    Ok(())
}

#[cfg(desktop)]
#[tauri::command]
pub async fn cast_window_peers(
    window: tauri::WebviewWindow,
    viewer: tauri::State<'_, Viewer>,
) -> Result<(Vec<autobackup_lan::sharing::Connection>, Vec<String>), String> {
    let link = {
        let mut windows = viewer.0.lock().await;
        if window.label() == "main" {
            windows.retain(|_, label| window.app_handle().get_webview_window(label).is_some());
            return Ok((Vec::new(), windows.keys().cloned().collect()));
        }
        windows.iter().find_map(|(link, label)| {
            (label.as_str() == window.label()).then(|| link.clone())
        }).ok_or("未找到对应的投屏窗口。")?
    };
    let mut peers = match shared(window.app_handle()).await {
        Ok(sharing) => sharing.connections().await,
        Err(_) => Vec::new(),
    };
    peers.retain(|peer| peer.link == link);
    if peers.is_empty() { let _ = window.destroy(); }
    Ok((peers, vec![link]))
}
