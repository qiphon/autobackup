//! Local, user-initiated camera previews. Opt-in recording uses the same stream. No HTTP listener or
//! credentials in the player URL. The webview pulls one access unit at a time.
mod discovery;
#[cfg(test)]
mod fixture;
pub(crate) mod memory;
mod mp4;
mod onvif;
pub(crate) mod qihoo;
pub(crate) mod recording;
mod route;
mod store;

use futures_util::StreamExt;
use retina::{
    client::{
        Credentials, Demuxed, InitialSequenceNumberPolicy, PlayOptions, ReceiverReportPolicy,
        Session, SessionOptions, SetupOptions, TeardownPolicy, Transport,
    },
    codec::{CodecItem, FrameFormat, ParametersRef, VideoParametersCodec},
};
use roxmltree::{Document, ParsingOptions};
use std::{
    collections::HashMap,
    net::Ipv4Addr,
    sync::{Arc, Mutex},
    time::Duration,
};
use tauri::{Manager, State, WebviewWindow, ipc::Response};
use tokio::{
    sync::{Mutex as AsyncMutex, mpsc, oneshot},
    time::{Instant, timeout},
};
use url::Url;
use uuid::Uuid;

const ADDRESS: &str = "请输入内网 IPv4 地址的 ONVIF 或 RTSP 链接，账号密码请分开填写。";
const OFFLINE: &str = "视频流已断开，请检查摄像头和网络后重试。";
const TRANSPORT: &str = "视频流传输异常，请检查摄像头和网络后重试。";
const STOPPED: &str = "播放已停止。";
// Match the maximum number of replies processed in one discovery pass.
const MAX_PREVIEWS: usize = 256;
const READER_TIMEOUT: Duration = Duration::from_secs(4);
const PREVIEW_GRACE: Duration = Duration::from_millis(100);
const PREVIEW_STALL_LIMIT: Duration = Duration::from_secs(15);

fn main_only(window: &WebviewWindow) -> Result<(), String> {
    if window.label() != "main" {
        return Err("只能从主窗口预览摄像头。".into());
    }
    Ok(())
}

fn xml(data: &str) -> Result<Document<'_>, String> {
    Document::parse_with_options(
        data.trim(),
        ParsingOptions {
            nodes_limit: 16_384,
            ..Default::default()
        },
    )
    .map_err(|_| "无法读取摄像头的 ONVIF 回复。".into())
}

#[cfg(target_os = "android")]
async fn request_lan(window: &WebviewWindow) -> Result<(), String> {
    // The user can open this panel without turning on peer sharing first.
    let permission: serde_json::Value =
        crate::lan_sharing::native(window.app_handle(), "requestLan", ()).await?;
    if permission["granted"].as_bool() != Some(true) {
        return Err("请允许局域网访问后再连接摄像头。".into());
    }
    Ok(())
}

// Require literal private addresses at every hop. An ONVIF response must
// never redirect credentials to another device (including via a DNS name).
fn endpoint(value: &str, expected: Option<Ipv4Addr>) -> Result<(Url, Ipv4Addr), String> {
    if value.len() > 2048 || value.chars().any(char::is_control) {
        return Err(ADDRESS.into());
    }
    let url = Url::parse(value.trim()).map_err(|_| ADDRESS)?;
    let ip: Ipv4Addr = url
        .host_str()
        .ok_or(ADDRESS)?
        .parse()
        .map_err(|_| ADDRESS)?;
    if !ip.is_private()
        || expected.is_some_and(|v| v != ip)
        || !matches!(url.scheme(), "rtsp" | "http" | "https")
        || !url.username().is_empty()
        || url.password().is_some()
        || url.port() == Some(0)
        || url.fragment().is_some()
    {
        return Err(ADDRESS.into());
    }
    Ok((url, ip))
}

// Retina errors can include response headers, packet data and the RTSP URL.
// Only expose this fixed vocabulary to the UI and its diagnostic events.
fn rtsp_error(error: retina::Error, fallback: &'static str) -> &'static str {
    match error.status_code() {
        Some(401 | 403) => "摄像头拒绝访问，请核对 RTSP 账号和密码。",
        Some(404 | 410) => "摄像头视频流地址无效，请检查 RTSP 路径。",
        Some(453 | 503) => "RTSP 会话资源不足，请稍后重试。",
        Some(454 | 455) => "RTSP 会话已失效，请重新连接。",
        Some(461) => "摄像头不支持 RTSP over TCP，请检查设备传输设置。",
        _ => fallback,
    }
}

async fn connect(
    url: Url,
    local_ip: Ipv4Addr,
    creds: Option<Credentials>,
) -> Result<Demuxed, String> {
    let describe = |teardown| {
        let options = SessionOptions::default()
            .bind(Some(local_ip.into()))
            .teardown(teardown)
            .receiver_reports(ReceiverReportPolicy::Always)
            .creds(creds.clone())
            .max_message_size(512 * 1024);
        Session::describe(url.clone(), options)
    };
    let describe_error = |e| rtsp_error(e, "无法打开 RTSP，请检查视频流地址和网络。");
    let mut session = describe(TeardownPolicy::Auto)
        .await
        .map_err(describe_error)?;
    // In Retina 0.4.23, TCP Auto sends TEARDOWN only on the original
    // connection, *except* for old live555. In that case it may reconnect
    // to an untrusted Content-Base. Discard the uninitialized descriptor
    // before SETUP and describe the original URL with teardown disabled.
    if session
        .tool()
        .is_some_and(|tool| tool.has_live555_tcp_bug())
    {
        drop(session);
        session = describe(TeardownPolicy::Never)
            .await
            .map_err(describe_error)?;
    }
    let index = session
        .streams()
        .iter()
        .position(|s| s.media() == "video" && matches!(s.encoding_name(), "h264" | "h265"))
        .ok_or("没有可播放的视频轨道，请在摄像头设置中开启 H.264。")?;
    // MP4 samples go straight to the optional recorder. The preview copy
    // below converts their length prefixes to WebCodecs Annex B start codes.
    session
        .setup(
            index,
            SetupOptions::default()
                .transport(Transport::Tcp(Default::default()))
                .frame_format(FrameFormat::MP4),
        )
        .await
        .map_err(|e| rtsp_error(e, "无法建立 RTSP 播放会话，请确认摄像头支持 TCP 传输。"))?;
    session
        // Some cameras reuse the last session's sequence in RTP-Info.
        // Start from the packets actually received on this TCP connection.
        .play(PlayOptions::default().initial_seq(InitialSequenceNumberPolicy::Ignore))
        .await
        .map_err(|e| rtsp_error(e, "无法启动 RTSP 播放，请稍后重试。"))?
        .demuxed()
        .map_err(|_| "没有可播放的视频轨道，请尝试 H.264 子码流。".into())
}

fn append_nals(packet: &mut Vec<u8>, mut data: &[u8]) -> Result<(), String> {
    while !data.is_empty() {
        let n = u32::from_be_bytes(*data.first_chunk::<4>().ok_or(OFFLINE)?) as usize;
        if n == 0 || n > data.len() - 4 {
            return Err(OFFLINE.into());
        }
        packet.extend_from_slice(&[0, 0, 0, 1]);
        packet.extend_from_slice(&data[4..4 + n]);
        data = &data[4 + n..];
    }
    Ok(())
}

async fn next_frame(
    stream: &mut Demuxed,
    first: bool,
    recorder: &recording::Recorder,
    id: &str,
) -> Result<Vec<u8>, String> {
    let mut interrupted = false;
    let mut bad_packets = 0;
    while let Some(item) = stream.next().await {
        let frame = match item {
            Ok(CodecItem::VideoFrame(frame)) => frame,
            Ok(_) => continue,
            Err(error) => {
                // Retina only exposes a typed status for RTSP responses. These
                // specific validation errors consume a packet before it reaches
                // the depacketizer. Never continue after a socket or codec error.
                let description = error.to_string();
                if bad_packets >= 8
                    || ![
                        "Out-of-order packet or large loss;",
                        "corrupt RTP header while expecting seq=",
                        "wrong ssrc after ",
                    ]
                    .iter()
                    .any(|p| description.starts_with(p))
                {
                    return Err(rtsp_error(error, TRANSPORT).into());
                }
                bad_packets += 1;
                interrupted = true;
                continue;
            }
        };
        let key = frame.is_random_access_point();
        interrupted |= frame.loss() > 0;
        if (first || interrupted) && !key {
            continue;
        }
        let params = match stream.streams()[frame.stream_id()].parameters() {
            Some(ParametersRef::Video(params)) => params,
            _ => continue,
        };
        let codec = if key { params.rfc6381_codec() } else { "" };
        let micros = (frame.timestamp().elapsed_secs() * 1_000_000.0) as i64;
        if frame.data().len() > 8 * 1024 * 1024 || codec.len() > 255 {
            return Err("视频帧过大，请切换至低码率视频流。".into());
        }
        // [codec length, zero for delta][timestamp us, LE i64][codec][Annex B].
        let mut packet = Vec::with_capacity(9 + codec.len() + frame.data().len());
        packet.push(codec.len() as u8);
        packet.extend_from_slice(&micros.to_le_bytes());
        packet.extend_from_slice(codec.as_bytes());
        // Keep keyframes self-contained for new or reset WebCodecs decoders.
        if key || frame.has_new_parameters() {
            let mut param = |nal: &[u8]| {
                packet.extend_from_slice(&[0, 0, 0, 1]);
                packet.extend_from_slice(nal);
            };
            match params.codec_params() {
                VideoParametersCodec::H264 { sps, pps } => {
                    param(sps);
                    param(pps);
                }
                VideoParametersCodec::H265 { vps, sps, pps } => {
                    param(vps);
                    param(sps);
                    param(pps);
                }
                _ => return Err(OFFLINE.into()),
            }
        }
        append_nals(&mut packet, frame.data())?;
        recorder.capture(id, frame, params, micros, interrupted);
        return Ok(packet);
    }
    Err(OFFLINE.into())
}

type Packet = Result<Vec<u8>, String>;

async fn play(
    url: Url,
    ip: Ipv4Addr,
    local_ip: Ipv4Addr,
    creds: Option<Credentials>,
    tx: &mpsc::Sender<Packet>,
    recorder: &recording::Recorder,
    id: &str,
) -> Result<(), String> {
    let mut stream = timeout(Duration::from_secs(20), async {
        let stream = if url.scheme() == "rtsp" {
            url
        } else {
            onvif::resolve(url, ip, local_ip, creds.as_ref()).await?
        };
        connect(stream, local_ip, creds).await
    })
    .await
    .map_err(|_| "连接摄像头超时，请检查地址和网络。")??;
    let mut first = true;
    let mut stalled: Option<Instant> = None;
    loop {
        let packet = timeout(
            Duration::from_secs(12),
            next_frame(&mut stream, first, recorder, id),
        )
        .await
        .map_err(|_| "等待画面超时，请检查摄像头的视频流配置。")??;
        first = false;
        // A slow WebView must not block RTSP keepalives, receiver reports
        // or recording. Only discard preview frames, then resume at a key.
        if let Some(since) = stalled {
            if since.elapsed() >= PREVIEW_STALL_LIMIT {
                if tx.capacity() == 0 {
                    // An abandoned page must not keep the camera alive indefinitely.
                    return Ok(());
                }
                return Err("等待画面超时，请缩短摄像头关键帧间隔。".into());
            }
            if tx.capacity() == 0 || packet[0] == 0 {
                continue;
            }
        }
        match timeout(PREVIEW_GRACE, tx.send(Ok(packet))).await {
            Ok(Ok(())) => stalled = None,
            Ok(Err(_)) => return Ok(()),
            Err(_) => stalled = Some(Instant::now()),
        }
    }
}

struct Live {
    frames: Arc<AsyncMutex<mpsc::Receiver<Packet>>>,
    // Dropping this entry interrupts even a pending connection or frame read.
    _stop: oneshot::Sender<()>,
}

#[derive(Default)]
pub struct Preview(
    Arc<Mutex<HashMap<String, Live>>>,
    pub(crate) recording::Recorder,
);

impl Drop for Preview {
    fn drop(&mut self) {
        self.1.reset();
    }
}

impl Preview {
    fn open(
        &self,
        url: Url,
        ip: Ipv4Addr,
        local_ip: Ipv4Addr,
        creds: Option<Credentials>,
    ) -> Result<String, String> {
        let id = Uuid::new_v4().to_string();
        let (tx, rx) = mpsc::channel(2);
        let (stop, cancelled) = oneshot::channel();
        {
            let mut sessions = self.0.lock().map_err(|_| STOPPED)?;
            if sessions.len() >= MAX_PREVIEWS {
                return Err("摄像头预览数量已达上限，请先停止部分画面。".into());
            }
            sessions.insert(
                id.clone(),
                Live {
                    frames: Arc::new(AsyncMutex::new(rx)),
                    _stop: stop,
                },
            );
        }

        let sessions = Arc::downgrade(&self.0);
        let key = id.clone();
        let recorder = self.1.clone();
        tokio::spawn(async move {
            let stream = async {
                if let Err(error) = play(url, ip, local_ip, creds, &tx, &recorder, &key).await {
                    // A connection can fail before the webview's first frame request.
                    // Wait for the queue to drain, but never retain it for an absent reader.
                    let _ = timeout(READER_TIMEOUT, async {
                        if tx.send(Err(error)).await.is_ok() {
                            let _ = tx.reserve_many(tx.max_capacity()).await;
                        }
                    })
                    .await;
                }
            };
            tokio::select! {
                biased;
                _ = cancelled => return,
                _ = stream => {}
            }
            if let Some(sessions) = sessions.upgrade()
                && let Ok(mut sessions) = sessions.lock()
            {
                sessions.remove(&key);
                recorder.end(&key);
            }
        });
        Ok(id)
    }

    async fn frame(&self, id: &str) -> Packet {
        // Clone only this receiver. A slow camera must never hold the registry
        // lock while awaiting network data or block another camera's stop.
        let frames = self
            .0
            .lock()
            .map_err(|_| STOPPED)?
            .get(id)
            .ok_or(STOPPED)?
            .frames
            .clone();
        frames.lock().await.recv().await.ok_or(STOPPED)?
    }

    fn stop(&self, id: &str) -> Result<(), String> {
        self.0.lock().map_err(|_| STOPPED)?.remove(id);
        self.1.end(id);
        Ok(())
    }
}

#[tauri::command]
pub async fn camera_discover(
    window: WebviewWindow,
    local_ip: Option<Ipv4Addr>,
) -> Result<Vec<discovery::Camera>, String> {
    main_only(&window)?;
    #[cfg(target_os = "android")]
    request_lan(&window).await?;
    discovery::discover(local_ip).await
}

fn check_account(username: &str, password: &str) -> Result<(), String> {
    if username.len() > 256
        || password.len() > 1024
        || (username.is_empty() && !password.is_empty())
    {
        return Err("请检查摄像头账号和密码。".into());
    }
    Ok(())
}

#[derive(serde::Serialize)]
pub struct CameraSession {
    id: String,
    subnet: memory::Subnet,
}

#[tauri::command]
pub async fn camera_open(
    window: WebviewWindow,
    state: State<'_, Preview>,
    address: String,
    username: String,
    password: String,
    resume: Option<bool>,
    local_ip: Option<Ipv4Addr>,
) -> Result<CameraSession, String> {
    main_only(&window)?;
    let (url, ip) = endpoint(&address, None)?;
    check_account(&username, &password)?;
    #[cfg(target_os = "android")]
    request_lan(&window).await?;
    let (nic, creds) = if resume == Some(true) {
        if !username.is_empty() {
            return Err("请重新填写摄像头账号和密码。".into());
        }
        window
            .state::<memory::Memory>()
            .resume(local_ip, &address, ip)
            .await?
    } else {
        (
            route::select(local_ip, ip, false)?,
            (!username.is_empty()).then_some(Credentials { username, password }),
        )
    };
    let id = state.open(url, ip, nic.ip, creds)?;
    Ok(CameraSession {
        id,
        subnet: memory::Subnet::of(&nic),
    })
}

#[tauri::command]
pub async fn camera_frame(
    window: WebviewWindow,
    state: State<'_, Preview>,
    id: String,
) -> Result<Response, String> {
    main_only(&window)?;
    state.frame(&id).await.map(Response::new)
}

#[tauri::command]
pub fn camera_stop(
    window: WebviewWindow,
    state: State<'_, Preview>,
    id: String,
) -> Result<(), String> {
    main_only(&window)?;
    state.stop(&id)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn addresses_are_private_ipv4_only_and_never_include_userinfo() {
        for url in [
            "rtsp://user:pass@10.0.0.1/sub",
            "http://127.0.0.1",
            "http://169.254.169.254",
            "rtsp://camera.local:8554/",
            "https://example.org",
            "file:///video",
            "rtsp://[::1]",
            "rtsp://8.8.8.8:554/",
        ] {
            assert!(endpoint(url, None).is_err());
        }
        let (_, ip) = endpoint("http://192.168.2.9/onvif/device_service", None).unwrap();
        assert!(endpoint("rtsp://192.168.2.9:8554/stream?channel=1", Some(ip)).is_ok());
        assert!(endpoint("rtsp://192.168.2.10/stream", Some(ip)).is_err());
    }
}
