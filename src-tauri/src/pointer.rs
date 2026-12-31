#[cfg(any(target_os = "macos", test))]
mod capture;
mod gesture;
mod input;
#[cfg(target_os = "macos")]
mod mac;
#[cfg(any(target_os = "macos", test))]
mod mac_contacts;
#[cfg(target_os = "macos")]
mod mac_hid;
#[cfg(any(target_os = "macos", test))]
mod mac_swipe;
mod modifiers;
mod motion;
#[cfg(any(target_os = "macos", test))]
mod panel_motion;
#[cfg(target_os = "macos")]
mod quartz;
mod receiver;
#[cfg(any(target_os = "macos", test))]
mod stream;
#[cfg(any(target_os = "macos", test))]
mod timing;
#[cfg(any(target_os = "macos", test))]
mod transmit;
#[cfg(any(windows, test))]
mod touchpad;
#[cfg(windows)]
mod windows;
#[cfg(any(windows, test))]
mod windows_swipe;
#[cfg(test)]
use crate::cast::open;
use crate::{
    cast::{cipher, open_packet, seal},
    lan_sharing::session_files,
};
use enigo::{Axis, Button, Coordinate, Direction, Enigo, Mouse, Settings};
use motion::{Capture, window_offset};
use serde::{Deserialize, Serialize};
use std::{
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
    },
    time::{Duration, Instant},
};
use tauri::{Manager, PhysicalPosition, State, WebviewWindow};
use tokio::sync::watch;
#[cfg(windows)]
pub(crate) use windows_swipe::release_pending as release_windows_swipe;

#[derive(Default)]
pub struct Receiver(Mutex<Option<Grant>>);

struct Grant {
    link: String,
    clock: watch::Sender<Instant>,
    swipes: Arc<AtomicBool>,
    feedback: watch::Receiver<Option<receiver::SwipeStatus>>,
}

const LEASE: Duration = Duration::from_secs(2);
const DRAG_TIMEOUT: Duration = Duration::from_millis(600);

// Wake on input or revocation. A background thread sleeping in a polling loop
// can miss many frames when the system coalesces timers.
async fn next_input<T>(
    lease: &mut watch::Receiver<Instant>,
    inbox: &mut tokio::sync::mpsc::Receiver<T>,
    drag: Option<Instant>,
) -> Option<T> {
    loop {
        let expires = *lease.borrow_and_update() + LEASE;
        let deadline = drag.map_or(expires, |last| expires.min(last + DRAG_TIMEOUT));
        if Instant::now() >= deadline {
            return None;
        }
        tokio::select! {
            biased;
            renewed = lease.changed() => renewed.ok()?,
            _ = tokio::time::sleep_until(deadline.into()) => return None,
            packet = inbox.recv() => return packet,
        }
    }
}

#[derive(Serialize, Deserialize)]
pub struct Packet {
    x: u16,
    y: u16,
    buttons: u8,
    wheel: i8,
    #[serde(default)]
    horizontal: i8,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    stroke: Option<input::Stroke>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    gesture: Option<gesture::Gesture>,
    // Keep line deltas for receivers without pixel scrolling.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pixels: Option<[i16; 2]>,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    gesture_keys: bool,
    // Like TwinDesk's final meaning, this accompanies the last animation
    // sample. Older peers can still read the original Dock frame.
    #[serde(
        default,
        rename = "dockAction",
        skip_serializing_if = "Option::is_none"
    )]
    dock_action: Option<gesture::Swipe>,
}

impl Packet {
    fn desktop_action(&self) -> Option<gesture::Swipe> {
        let frame = self.gesture.filter(|g| g.desktop_swipe())?;
        match frame {
            gesture::Gesture::Swipe { action } => Some(action),
            _ => self.dock_action.filter(|a| Some(*a) == frame.dock_action()),
        }
    }

    fn prepare_gesture(&mut self, keyboard: bool) {
        self.gesture_keys = self.gesture.is_some() && keyboard;
        self.dock_action = self.gesture.and_then(gesture::Gesture::dock_action);
    }
}

fn pointer_cipher(secret: &[u8; 32]) -> ring::aead::LessSafeKey {
    let key = ring::hmac::Key::new(ring::hmac::HMAC_SHA256, secret);
    let tag = ring::hmac::sign(&key, b"AutoBackup/mouse/v1");
    cipher(tag.as_ref().try_into().expect("SHA-256 tag is 32 bytes"))
}

fn main_only(window: &WebviewWindow) -> Result<(), String> {
    if window.label() != "main" {
        return Err("仅主窗口可操作鼠标".into());
    }
    if cfg!(target_os = "linux") && std::env::var("XDG_SESSION_TYPE").as_deref() == Ok("wayland") {
        return Err("鼠标共享需要 X11 会话。".into());
    }
    Ok(())
}

const BUTTONS: [(u8, Button); 3] = [(1, Button::Left), (2, Button::Right), (4, Button::Middle)];

fn apply(
    mouse: &mut impl Mouse,
    held: &mut u8,
    last_position: &mut Option<(u16, u16)>,
    packet: &Packet,
    typing: bool,
) -> enigo::InputResult<()> {
    // Only the receiver's local consent determines whether pointer data applies.
    if typing {
        return Ok(());
    }
    // A synthetic mouse-moved event between every two gesture frames
    // interrupts some native gesture recognizers.
    let position = (packet.x, packet.y);
    if *last_position != Some(position)
        || *held != packet.buttons
        || (packet.gesture.is_none() && packet.pixels.is_none())
    {
        let (w, h) = mouse.main_display()?;
        let pixel = |v: u16, size: i32| (i64::from(v) * i64::from(size - 1) / 65535) as i32;
        mouse.move_mouse(pixel(packet.x, w), pixel(packet.y, h), Coordinate::Abs)?;
        *last_position = Some(position);
    }
    for (bit, button) in BUTTONS {
        if (*held ^ packet.buttons) & bit != 0 {
            mouse.button(
                button,
                if packet.buttons & bit == 0 {
                    Direction::Release
                } else {
                    Direction::Press
                },
            )?;
            *held ^= bit;
        }
    }
    #[cfg(target_os = "macos")]
    if let Some(pixels) = packet.pixels
        && quartz::scroll(pixels)
    {
        return Ok(());
    }
    if packet.horizontal != 0 {
        mouse.scroll(i32::from(packet.horizontal.clamp(-8, 8)), Axis::Horizontal)?;
    }
    if packet.wheel != 0 {
        mouse.scroll(i32::from(packet.wheel.clamp(-8, 8)), Axis::Vertical)?;
    }
    Ok(())
}

#[tauri::command]
pub async fn mouse_allow(
    window: WebviewWindow,
    state: State<'_, Receiver>,
    link: String,
    keyboard: Option<bool>,
    typing: Option<bool>,
    upgrade: Option<bool>,
    swipes: Option<bool>,
) -> Result<(), String> {
    main_only(&window)?;
    let (sharing, mut shutdown) = session_files(window.app_handle()).await?;
    let key = pointer_cipher(&sharing.screen_key(&link).await?);
    let typing = typing.unwrap_or(false);
    let keyboard = keyboard.unwrap_or(false);
    if upgrade == Some(true) {
        let expired = "鼠标授权已结束，请重新允许对方控制本机鼠标和键盘。";
        let live = {
            let slot = state.0.lock().map_err(|_| "鼠标服务不可用")?;
            let grant = slot
                .as_ref()
                .filter(|g| {
                    !typing
                        && g.link == link
                        && !g.clock.is_closed()
                        && g.clock.borrow().elapsed() < LEASE
                })
                .ok_or(expired)?;
            grant.swipes.clone()
        };
        let changed = if keyboard {
            sharing.upgrade_pointer(&link).await
        } else if cfg!(windows)
            && let Some(enabled) = swipes
        {
            sharing.set_pointer_swipes(&link, enabled).await
        } else {
            false
        };
        if !changed {
            return Err(expired.into());
        }
        live.store(keyboard || swipes == Some(true), Ordering::Release);
        return Ok(());
    }
    let (_, mut connection) = sharing.watch_connection(&link).await.ok_or("设备已断开。")?;
    let enabled = cfg!(windows) && !typing && (keyboard || swipes == Some(true));
    let mut inbox = if typing {
        if !keyboard {
            return Err("请先允许键盘共享。".into());
        }
        sharing.allow_typing(link.clone()).await
    } else {
        sharing
            .allow_input_with_swipes(link.clone(), keyboard, enabled)
            .await
    };
    let (clock, mut lease) = watch::channel(Instant::now());
    let (notify, feedback) = watch::channel(None);
    let live = Arc::new(AtomicBool::new(enabled));
    let runtime = tokio::runtime::Handle::try_current().map_err(|_| "鼠标服务不可用")?;
    *state.0.lock().map_err(|_| "鼠标服务不可用")? = Some(Grant {
        link,
        clock,
        swipes: live.clone(),
        feedback,
    });
    #[cfg(windows)]
    let app = window.app_handle().clone();
    // Keep the native input handle on one thread. The UI must renew its lease.
    std::thread::spawn(move || {
        let Ok(mut mouse) = Enigo::new(&Settings::default()) else {
            return;
        };
        #[cfg(windows)]
        let mut timing = crate::log_event::MouseTiming::default();
        let mut playback = receiver::Playback::new(cfg!(windows));
        // The HTTP routes and ordered stream share the same packet bound.
        let mut scratch = [0u8; autobackup_lan::sharing::pointer_stream::LIMIT];
        loop {
            // On Windows an interrupted drag releases only the pressed buttons,
            // leaving the grant in force until the owner stops renewing it.
            let drag = playback.fatal_drag();
            let next = async {
                tokio::select! {
                    biased;
                    _ = shutdown.changed() => None,
                    _ = connection.changed() => None,
                    frame = next_input(&mut lease, &mut inbox, drag) => frame,
                }
            };
            // A sender may exit on Escape without a final packet. Finish the
            // gesture independently of the receiver's longer-lived grant.
            let item = if let Some(deadline) = playback.deadline() {
                match runtime
                    .block_on(async { tokio::time::timeout_at(deadline.into(), next).await })
                {
                    Ok(item) => item,
                    Err(_) => {
                        playback.expire(&mut mouse, Instant::now());
                        continue;
                    }
                }
            } else {
                runtime.block_on(next)
            };
            let Some(frame) = item else { break };
            #[cfg(windows)]
            timing.receive_queue.observe(frame.admitted_at.elapsed());
            let Some(body) = scratch.get_mut(..frame.body.len()) else {
                break;
            };
            body.copy_from_slice(&frame.body);
            let Ok(data) = open_packet(&key, body) else {
                break;
            };
            let Ok((nonce, packet)) = serde_json::from_slice::<(&str, Packet)>(data) else {
                break;
            };
            if nonce != frame.challenge
                || *shutdown.borrow()
                || shutdown.has_changed().unwrap_or(true)
                || connection.has_changed().unwrap_or(true)
                || lease.has_changed().is_err()
                || lease.borrow().elapsed() >= LEASE
                || inbox.is_closed()
            {
                break;
            }
            // Check both the grant at admission and the live switch. Queued
            // swipes must neither inherit new access nor outlive revocation.
            playback.allow_swipes = frame.swipes && live.load(Ordering::Acquire);
            #[cfg(windows)]
            let begin = Instant::now();
            let result = playback.deliver(&mut mouse, &packet, typing, frame.keyboard);
            #[cfg(windows)]
            {
                timing.injection.observe(begin.elapsed());
                timing.failures += u64::from(result.is_err() || playback.blocked);
            }
            if result.is_err() {
                break;
            }
            if let Some(status) = playback.notice {
                let _ = notify.send(Some(status));
            }
        }
        playback.interrupt(&mut mouse);
        #[cfg(windows)]
        if timing.received()
            && let Ok(dir) = crate::system_log::directory(&app)
        {
            timing.record(&dir);
        }
    });
    Ok(())
}

#[tauri::command]
pub async fn mouse_lease(window: WebviewWindow, stop: bool) -> serde_json::Value {
    let inactive = serde_json::Value::Bool(false);
    if window.label() != "main" {
        return inactive;
    }
    let notice = {
        let state = window.state::<Receiver>();
        let Ok(mut slot) = state.0.lock() else {
            return inactive;
        };
        if stop {
            slot.take();
            return inactive;
        }
        let Some(grant) = slot.as_mut() else {
            return inactive;
        };
        let expired = grant.clock.borrow().elapsed() >= LEASE;
        if expired || grant.clock.send(Instant::now()).is_err() {
            return inactive;
        }
        if grant.feedback.has_changed().unwrap_or(false) {
            *grant.feedback.borrow_and_update()
        } else {
            None
        }
    };
    // Delay the reply, never revocation. Only surface new feedback, without
    // sending any information about the receiving desktop back to the peer.
    #[cfg(any(windows, target_os = "macos"))]
    tokio::time::sleep(Duration::from_millis(400)).await;
    match notice {
        Some(status) => serde_json::json!({ "swipe": status }),
        None => serde_json::Value::Bool(true),
    }
}

#[tauri::command]
pub async fn mouse_send(
    window: WebviewWindow,
    link: String,
    challenge: String,
    packet: Option<Packet>,
    keyboard: Option<bool>,
    typing: Option<bool>,
) -> Result<Option<String>, String> {
    main_only(&window)?;
    let (sharing, mut shutdown) = session_files(window.app_handle()).await?;
    let sender = PointerSender::new(
        &sharing,
        sharing.client()?,
        &link,
        keyboard.unwrap_or(false),
        typing.unwrap_or(false),
    )
    .await?;
    tokio::select! {
        biased;
        _ = shutdown.changed() => Err("共享已关闭。".into()),
        result = sender.send(challenge, packet) => result.map(|(reply, _)| reply),
    }
}

// A crossing owns its client and key for the lifetime of this authenticated
// connection. Never contend with discovery or settings polling for every move.
struct PointerSender {
    sharing: std::sync::Weak<autobackup_lan::sharing::Sharing>,
    client: reqwest::Client,
    endpoint: &'static str,
    url: String,
    key: ring::aead::LessSafeKey,
}

impl PointerSender {
    async fn new(
        sharing: &Arc<autobackup_lan::sharing::Sharing>,
        client: reqwest::Client,
        link: &str,
        keyboard: bool,
        typing: bool,
    ) -> Result<Self, String> {
        let key = pointer_cipher(&sharing.screen_key(link).await?);
        let endpoint = match (typing, keyboard) {
            (true, false) => return Err("请先开启键盘共享。".into()),
            (true, true) => "typing",
            (false, true) => "keyboard",
            (false, false) => "pointer",
        };
        Ok(Self {
            sharing: Arc::downgrade(sharing),
            client,
            endpoint,
            url: format!("{link}/{endpoint}"),
            key,
        })
    }

    fn prepare(&self, packet: &mut Packet) -> Option<gesture::Swipe> {
        if let Some(sharing) = self.sharing.upgrade() {
            sharing.note_input();
        }
        packet.prepare_gesture(self.endpoint == "keyboard");
        packet.desktop_action()
    }

    fn encode(
        &self,
        challenge: &str,
        mut packet: Packet,
    ) -> Result<(Vec<u8>, Option<gesture::Swipe>), String> {
        let swipe = self.prepare(&mut packet);
        let json = serde_json::to_string(&(challenge, packet)).map_err(|_| "鼠标数据无效")?;
        Ok((seal(&self.key, json)?, swipe))
    }

    async fn send(
        &self,
        challenge: String,
        packet: Option<Packet>,
    ) -> Result<(Option<String>, Option<gesture::Swipe>), String> {
        let probe = packet.is_none();
        let timeout = if probe && self.endpoint != "typing" {
            Duration::from_secs(2)
        } else {
            Duration::from_millis(450)
        };
        let mut request = self.client.post(&self.url).timeout(timeout);
        let mut swipe = None;
        if let Some(packet) = packet {
            let nonce = challenge.strip_prefix("stream:").unwrap_or(&challenge);
            let (data, action) = self.encode(nonce, packet)?;
            swipe = action;
            request = request.body(data);
        }
        let response = request.send().await;
        // The webview passes this opaque ticket back to the native sender
        // after entry. Never advertise the upgrade on a typing-only session.
        use autobackup_lan::sharing::pointer_stream::{PROTOCOL, SUPPORT};
        let stream = cfg!(any(target_os = "macos", test))
            && !probe
            && self.endpoint != "typing"
            && response
                .as_ref()
                .is_ok_and(|r| r.headers().get(SUPPORT).is_some_and(|v| v == PROTOCOL));
        let reply = mouse_reply(response, self.endpoint, probe).await?;
        let ticket = reply.map(|id| if stream { format!("stream:{id}") } else { id });
        Ok((ticket, swipe))
    }
}

// Null tells the controller to negotiate a fresh pointer-only challenge.
// Never retry a packet, a typing-only request, or a transport failure.
async fn mouse_reply(
    reply: reqwest::Result<reqwest::Response>,
    endpoint: &str,
    probe: bool,
) -> Result<Option<String>, String> {
    use reqwest::StatusCode;
    if probe && endpoint == "keyboard" && reply.as_ref().is_ok_and(|response| {
        matches!(response.status(), StatusCode::FORBIDDEN | StatusCode::NOT_FOUND | StatusCode::METHOD_NOT_ALLOWED)
    }) {
        return Ok(None);
    }
    let mut response = reply
        .and_then(reqwest::Response::error_for_status)
        .map_err(|err| {
            if endpoint == "typing" {
                "请确认双方已升级，并在对方设备上选择「仅允许键盘输入」。"
            } else if err.is_timeout() {
                "跨屏连接超时，请检查两台设备的网络。"
            } else if err.status() == Some(reqwest::StatusCode::SERVICE_UNAVAILABLE) {
                "对方设备处理输入超时，请稍后重试。"
            } else if err.status() == Some(reqwest::StatusCode::FORBIDDEN) {
                if endpoint == "keyboard" {
                    "请在对方电脑上重新允许控制鼠标和键盘。"
                } else {
                    "请在对方电脑上选择「允许对方控制本机鼠标」。"
                }
            } else {
                "请确认双方已连接，对方已允许鼠标控制。如需键盘，请双方升级并勾选键盘共享。"
            }
        })?;
    let mut data = Vec::new();
    while let Some(chunk) = response.chunk().await.map_err(|_| "鼠标连接中断")? {
        if data.len() + chunk.len() > 36 {
            return Err("鼠标响应无效".into());
        }
        data.extend_from_slice(&chunk);
    }
    let nonce = String::from_utf8(data).map_err(|_| "鼠标响应无效")?;
    uuid::Uuid::parse_str(&nonce).map_err(|_| "鼠标响应无效")?;
    Ok(Some(nonce))
}

#[derive(Default, Serialize)]
pub struct Sample {
    x: f64,
    y: f64,
    displays: Vec<[f64; 5]>,
    #[serde(rename = "edgeModifiers", skip_serializing_if = "Option::is_none")]
    edge_modifiers: Option<u8>,
    #[cfg(target_os = "macos")]
    background: bool,
    #[cfg(any(windows, target_os = "macos"))]
    #[serde(skip_serializing_if = "Option::is_none")]
    session: Option<u32>,
    #[cfg(windows)]
    #[serde(skip_serializing_if = "Option::is_none")]
    swipe: Option<gesture::Gesture>,
    #[cfg(target_os = "macos")]
    #[serde(rename = "gestureTap", skip_serializing_if = "Option::is_none")]
    gesture_tap: Option<bool>,
    #[cfg(target_os = "macos")]
    #[serde(rename = "capturedSwipe", skip_serializing_if = "Option::is_none")]
    captured_swipe: Option<gesture::Swipe>,
    #[cfg(target_os = "macos")]
    #[serde(rename = "swipeDelivered", skip_serializing_if = "std::ops::Not::not")]
    swipe_delivered: bool,
    #[cfg(target_os = "macos")]
    #[serde(skip_serializing_if = "Option::is_none")]
    locked: Option<bool>,
}

// On macOS Tao reports the global cursor at the primary scale, but a
// monitor's bounds and a window's origin at their own backing scales.
fn ratio(primary: f64, local: f64) -> f64 {
    if cfg!(target_os = "macos") {
        primary / local
    } else {
        1.0
    }
}

#[derive(Default)]
pub struct CursorAnchor(tokio::sync::Mutex<Option<Capture>>);

const POSITION_ERROR: &str = "无法读取或移动鼠标，请检查系统权限。";

fn focused(window: &WebviewWindow) -> Result<bool, String> {
    #[cfg(windows)]
    {
        // WebView2 takes keyboard focus from the parent HWND. Check the
        // foreground top-level window, never another window of this process.
        let owner = window.hwnd().map_err(|_| POSITION_ERROR)?;
        let foreground =
            unsafe { windows_sys::Win32::UI::WindowsAndMessaging::GetForegroundWindow() };
        Ok(!foreground.is_null() && foreground == owner.0)
    }
    #[cfg(not(windows))]
    window.is_focused().map_err(|_| POSITION_ERROR.to_owned())
}

fn cursor(window: &WebviewWindow) -> Result<[f64; 2], String> {
    let p = window.cursor_position().map_err(|_| POSITION_ERROR)?;
    Ok([p.x, p.y])
}

#[cfg(target_os = "macos")]
#[tauri::command]
pub async fn mouse_show_error(window: WebviewWindow) -> Result<(), String> {
    main_only(&window)?;
    let fail = |_| "无法显示跨屏错误。".to_owned();
    if window.is_minimized().map_err(fail)? {
        window.unminimize().map_err(fail)?;
        window.show().map_err(fail)?;
        window.set_focus().map_err(fail)?;
    }
    Ok(())
}

pub(crate) fn desktop_swipe(
    device: &mut impl enigo::Keyboard,
    name: &str,
) -> enigo::InputResult<bool> {
    use gesture::Swipe;
    let action = match name {
        "spaceLeft" => Swipe::SpaceLeft,
        "spaceRight" => Swipe::SpaceRight,
        "overview" => Swipe::Overview,
        "appWindows" => Swipe::AppWindows,
        "desktop" => Swipe::Desktop,
        "launcher" => Swipe::Launcher,
        _ => return Ok(false),
    };
    #[cfg(all(windows, not(test)))]
    if action != Swipe::Launcher {
        windows_swipe::send(action)?;
        return Ok(true);
    }
    action.perform(device, cfg!(target_os = "macos"));
    Ok(true)
}

#[cfg(target_os = "macos")]
#[tauri::command]
pub async fn mouse_gesture_access(
    window: WebviewWindow,
    request: bool,
    permission: Option<quartz::Permission>,
) -> Result<quartz::Access, String> {
    main_only(&window)?;
    on_main(&window, move |_| quartz::access(request, permission)).await?
}

// The webview cannot supply a path. Reveal the running bundle so the user
// can replace stale entries for other copies in macOS Privacy & Security.
#[cfg(target_os = "macos")]
#[tauri::command]
pub async fn mouse_reveal_app(window: WebviewWindow) -> Result<(), String> {
    main_only(&window)?;
    let exe = std::env::current_exe().map_err(|_| "无法定位当前应用。")?;
    let app = exe
        .parent()
        .filter(|dir| dir.ends_with("Contents/MacOS"))
        .and_then(|dir| dir.parent()?.parent())
        .filter(|dir| dir.extension().is_some_and(|ext| ext == "app"))
        .ok_or("未找到当前应用程序包。")?;
    std::process::Command::new("/usr/bin/open")
        .arg("-R")
        .arg(app)
        .status()
        .ok()
        .filter(|s| s.success())
        .map(|_| ())
        .ok_or_else(|| "无法在访达中显示当前应用。".into())
}

#[cfg(target_os = "macos")]
async fn on_main<T: Send + 'static>(
    window: &WebviewWindow,
    task: impl FnOnce(objc2::MainThreadMarker) -> T + Send + 'static,
) -> Result<T, String> {
    let (tx, rx) = tokio::sync::oneshot::channel();
    window
        .run_on_main_thread(move || {
            if let Some(mtm) = objc2::MainThreadMarker::new() {
                let _ = tx.send(task(mtm));
            }
        })
        .map_err(|_| POSITION_ERROR)?;
    rx.await.map_err(|_| POSITION_ERROR.to_owned())
}

#[cfg(target_os = "macos")]
fn guard_session(window: WebviewWindow, session: u32) {
    // Never leave an input surface behind if the webview hangs or is unloaded.
    tauri::async_runtime::spawn(async move {
        loop {
            tokio::time::sleep(Duration::from_secs(1)).await;
            if on_main(&window, move |_| mac::expire(session))
                .await
                .unwrap_or(true)
            {
                break;
            }
        }
    });
}

#[cfg(target_os = "macos")]
#[tauri::command]
pub async fn mouse_stream(
    window: WebviewWindow,
    session: u32,
    link: String,
    challenge: String,
    route: stream::Route,
) -> Result<bool, String> {
    main_only(&window)?;
    let result = drive_panel(&window, session, link, challenge, route).await;
    let target = result.as_ref().ok().copied().flatten();
    on_main(&window, move |_| mac::finish(session, target)).await??;
    result.map(|point| point.is_some())
}

#[cfg(target_os = "macos")]
async fn drive_panel(
    window: &WebviewWindow,
    id: u32,
    link: String,
    challenge: String,
    route: stream::Route,
) -> Result<Option<[f64; 2]>, String> {
    let keyboard = route.keyboard;
    let state = stream::Stream::new(route)?;
    let (sharing, mut shutdown) = session_files(window.app_handle()).await?;
    let (_, connection) = sharing
        .watch_connection(&link)
        .await
        .ok_or("设备已断开。")?;
    let sender = PointerSender::new(&sharing, sharing.dedicated_client()?, &link, keyboard, false)
        .await?;
    drop(sharing);
    // Stop accepting local input before any wait for the main run loop,
    // including on lost connections, cancellation and transport errors.
    struct Controller<'a> {
        app: &'a tauri::AppHandle,
        output: Arc<capture::Output>,
    }
    impl Drop for Controller<'_> {
        fn drop(&mut self) {
            self.output.stop(Ok(()));
            self.output.timing.report(self.app);
        }
    }
    let controller = Controller {
        app: window.app_handle(),
        output: on_main(window, move |_| mac::attach(id, state)).await??,
    };
    if *shutdown.borrow() || shutdown.has_changed().unwrap_or(true) {
        return Err("共享已关闭。".into());
    }
    let wait = transmit::start(controller.output.clone(), sender, challenge, connection)?;
    tokio::select! {
        biased;
        _ = shutdown.changed() => Err("共享已关闭。".into()),
        result = wait => result.map_err(|_| "跨屏发送线程已退出。")?,
    }
}

#[tauri::command]
pub async fn mouse_position(
    window: WebviewWindow,
    anchor: State<'_, CursorAnchor>,
    mode: String,
    target: Option<[f64; 2]>,
    session: Option<u32>,
    keyboard: Option<bool>,
    delay: Option<u64>,
    check_modifiers: Option<bool>,
) -> Result<Sample, String> {
    main_only(&window)?;
    let fail = |_| POSITION_ERROR.to_owned();
    let mut sample = Sample::default();
    #[cfg(not(target_os = "macos"))]
    let _ = (session, keyboard, delay);
    #[cfg(windows)]
    {
        if mode != "release" && !crate::input_desktop::available() {
            return Err("Windows 输入桌面已失去焦点。".into());
        }
        if mode == "touchpad" && keyboard == Some(true) && focused(&window)? {
            let owner = window.hwnd().map_err(fail)?.0 as usize;
            let (tx, rx) = tokio::sync::oneshot::channel();
            window
                .run_on_main_thread(move || {
                    let _ = tx.send(windows::start(owner));
                })
                .map_err(fail)?;
            if let Ok(Some(id)) = rx.await {
                sample.session = Some(id);
                // Release the raw input subscription even if the view disappears.
                tauri::async_runtime::spawn(async move {
                    loop {
                        tokio::time::sleep(LEASE).await;
                        let (tx, rx) = tokio::sync::oneshot::channel();
                        if window
                            .run_on_main_thread(move || {
                                let _ = tx.send(windows::release(id, true));
                            })
                            .is_err()
                            || rx.await != Ok(false)
                        {
                            break;
                        }
                    }
                });
            }
            return Ok(sample);
        }
        if let Some(id) = session
            && mode == "release"
        {
            window
                .run_on_main_thread(move || {
                    windows::release(id, false);
                })
                .map_err(fail)?;
            return Ok(sample);
        }
    }
    #[cfg(target_os = "macos")]
    {
        // Hidden WKWebViews throttle JS timers. Pace the next sample natively.
        if let Some(ms) = delay {
            tokio::time::sleep(Duration::from_millis(ms.min(35))).await;
        }
        if mode == "capture" {
            let (id, gesture_tap) = on_main(&window, move |mtm| {
                mac::start(mtm, keyboard.unwrap_or(false))
            })
            .await??;
            guard_session(window.clone(), id);
            sample.gesture_tap = Some(gesture_tap);
            sample.session = Some(id);
            return Ok(sample);
        }
        if let Some(id) = session {
            match mode.as_str() {
                "renew" => {
                    // Pace the lease in Rust so a throttled JS timer cannot
                    // stall motion. A late ping cannot renew a newer panel.
                    tokio::time::sleep(Duration::from_millis(400)).await;
                    if let Some((available, swipe, delivered, locked)) =
                        on_main(&window, move |_| mac::renew(id)).await?
                    {
                        sample.session = Some(id);
                        sample.gesture_tap = Some(available);
                        sample.captured_swipe = swipe;
                        sample.swipe_delivered = delivered;
                        sample.locked = Some(locked);
                    }
                }
                "release" => on_main(&window, move |_| mac::finish(id, None)).await??,
                _ => return Err("鼠标操作无效".into()),
            }
            return Ok(sample);
        }
    }
    if mode == "edge" {
        let scale = window
            .primary_monitor()
            .map_err(fail)?
            .ok_or("没有主屏幕")?
            .scale_factor();
        [sample.x, sample.y] = cursor(&window)?;
        if check_modifiers == Some(true) {
            sample.edge_modifiers = Some(modifiers::current(&window).await?);
        }
        for monitor in window.available_monitors().map_err(fail)? {
            let k = ratio(scale, monitor.scale_factor());
            sample.displays.push([
                monitor.position().x as f64 * k,
                monitor.position().y as f64 * k,
                monitor.size().width as f64 * k,
                monitor.size().height as f64 * k,
                monitor.scale_factor() * k,
            ]);
        }
        return Ok(sample);
    }
    let mut slot = anchor.0.lock().await;
    if mode == "enter" {
        *slot = None;
        // Use the same AppKit surface in the foreground and background. WebKit
        // otherwise consumes pinch/navigation and loses focus on a Dock swipe.
        // The caller creates the panel only after the first authenticated ACK.
        #[cfg(target_os = "macos")]
        {
            sample.background = true;
            return Ok(sample);
        }
        #[cfg(not(target_os = "macos"))]
        {
            window.unminimize().map_err(fail)?;
            window.show().map_err(fail)?;
            window.set_focus().map_err(fail)?;
            window.as_ref().set_focus().map_err(fail)?;
            for _ in 0..12 {
                if focused(&window)? {
                    break;
                }
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        }
    }
    if !focused(&window)? {
        *slot = None;
        return Err("窗口已失去焦点".into());
    }
    if mode == "move" {
        #[cfg(windows)]
        if let Some(id) = session {
            sample.swipe = windows::take(id);
        }
        let cursor_pos = cursor(&window)?;
        let (delta, recenter) = slot
            .as_mut()
            .and_then(|capture| capture.sample(cursor_pos))
            .ok_or("请重新进入跨屏控制")?;
        [sample.x, sample.y] = delta;
        if !recenter {
            return Ok(sample);
        }
    } else if mode != "enter" && mode != "return" {
        return Err("鼠标操作无效".into());
    }
    *slot = None;
    let scale = window
        .primary_monitor()
        .map_err(fail)?
        .ok_or("没有主屏幕")?
        .scale_factor();
    let k = ratio(scale, window.scale_factor().map_err(fail)?);
    let origin = window.inner_position().map_err(fail)?;
    if mode == "return" {
        let [x, y] = target.ok_or("缺少返回位置")?;
        window
            .set_cursor_position(PhysicalPosition::new(
                window_offset(x, origin.x, k),
                window_offset(y, origin.y, k),
            ))
            .map_err(fail)?;
        return Ok(sample);
    }
    let size = window.inner_size().map_err(fail)?;
    let half = [(size.width / 2) as i32, (size.height / 2) as i32];
    let mut capture = Capture::new([origin.x, origin.y], half, k);
    window
        .set_cursor_position(PhysicalPosition::new(half[0], half[1]))
        .map_err(fail)?;
    for attempt in 0..=8 {
        if attempt != 0 {
            tokio::time::sleep(Duration::from_millis(8)).await;
            if !focused(&window)? {
                return Err("窗口已失去焦点".into());
            }
        }
        if capture.land(cursor(&window)?) {
            *slot = Some(capture);
            return Ok(sample);
        }
    }
    Err("鼠标未能移入控制窗口，请将窗口移至屏幕内并检查系统权限。".into())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn fallback_is_limited_to_an_unavailable_keyboard_probe() {
        let nonce = uuid::Uuid::new_v4().to_string();
        let response = |code: u16| {
            Ok(reqwest::Response::from(
                tauri::http::Response::builder().status(code).body(nonce.clone()).unwrap(),
            ))
        };
        for code in [403, 404, 405] {
            assert_eq!(mouse_reply(response(code), "keyboard", true).await.unwrap(), None);
            assert!(mouse_reply(response(code), "keyboard", false).await.is_err());
            assert!(mouse_reply(response(code), "typing", true).await.is_err());
            assert!(mouse_reply(response(code), "pointer", true).await.is_err());
        }
        for code in [410, 500, 503] {
            assert!(mouse_reply(response(code), "keyboard", true).await.is_err());
        }
        assert_eq!(mouse_reply(response(200), "keyboard", true).await.unwrap(), Some(nonce));
    }

    #[derive(Default)]
    struct MockMouse {
        pos: (i32, i32),
        presses: Vec<Direction>,
        moves: usize,
        deny_motion: bool,
        deny_key: bool,
        deny_release: bool,
        secure_desktop: bool,
        keys: Vec<(enigo::Key, Direction)>,
        scroll: i32,
        horizontal: i32,
    }
    impl receiver::Device for MockMouse {
        fn accessible(&self) -> bool {
            !self.secure_desktop
        }
    }

    impl Mouse for MockMouse {
        fn main_display(&self) -> enigo::InputResult<(i32, i32)> {
            Ok((1920, 1080))
        }
        fn location(&self) -> enigo::InputResult<(i32, i32)> {
            Ok(self.pos)
        }
        fn move_mouse(&mut self, x: i32, y: i32, _: Coordinate) -> enigo::InputResult<()> {
            if self.deny_motion {
                return Err(enigo::InputError::Simulate("UIPI"));
            }
            self.moves += 1;
            self.pos = (x, y);
            Ok(())
        }
        fn button(&mut self, _: Button, d: Direction) -> enigo::InputResult<()> {
            if d == Direction::Release && self.deny_release {
                return Err(enigo::InputError::Simulate("UIPI"));
            }
            self.presses.push(d);
            Ok(())
        }
        fn scroll(&mut self, n: i32, axis: Axis) -> enigo::InputResult<()> {
            match axis {
                Axis::Horizontal => self.horizontal += n,
                Axis::Vertical => self.scroll += n,
            }
            Ok(())
        }
    }

    impl enigo::Keyboard for MockMouse {
        fn fast_text(&mut self, _: &str) -> enigo::InputResult<Option<()>> {
            unreachable!()
        }
        fn raw(&mut self, _: u16, _: Direction) -> enigo::InputResult<()> {
            unreachable!()
        }
        fn key(&mut self, key: enigo::Key, direction: Direction) -> enigo::InputResult<()> {
            if self.deny_key {
                return Err(enigo::InputError::Simulate("UIPI"));
            }
            self.keys.push((key, direction));
            Ok(())
        }
    }

    #[test]
    fn windows_releases_an_interrupted_drag_without_replaying_a_press() {
        let mut mouse = MockMouse::default();
        let mut state = receiver::Playback::new(true);
        let mut p: Packet =
            serde_json::from_str(r#"{"x":100,"y":50,"wheel":0,"buttons":1}"#).unwrap();
        let mut deliver = |mouse: &mut MockMouse, p: &Packet| state.deliver(mouse, p, false, true);
        deliver(&mut mouse, &p).unwrap();
        mouse.deny_motion = true;
        mouse.deny_release = true;
        p.wheel = 3;
        deliver(&mut mouse, &p).unwrap();
        mouse.deny_motion = false;
        p.wheel = 0;
        deliver(&mut mouse, &p).unwrap();
        mouse.deny_release = false;
        deliver(&mut mouse, &p).unwrap();
        assert_eq!(mouse.presses, [Direction::Press, Direction::Release]);
        assert_eq!(mouse.scroll, 0);
        p.buttons = 0;
        deliver(&mut mouse, &p).unwrap();
        p.buttons = 1;
        deliver(&mut mouse, &p).unwrap();
        assert_eq!(mouse.presses, [Direction::Press, Direction::Release, Direction::Press]);
    }

    #[test]
    fn secure_desktop_and_drag_timeout_release_without_a_new_packet() {
        let mut mouse = MockMouse::default();
        let mut state = receiver::Playback::new(true);
        let mut p: Packet =
            serde_json::from_str(r#"{"x":100,"y":50,"wheel":0,"buttons":1}"#).unwrap();
        state.deliver(&mut mouse, &p, false, true).unwrap();
        mouse.secure_desktop = true;
        state.expire(&mut mouse, state.deadline().unwrap());
        assert_eq!(mouse.presses, [Direction::Press]);
        p.buttons = 0;
        state.deliver(&mut mouse, &p, false, true).unwrap();
        assert_eq!(mouse.moves, 1);
        mouse.secure_desktop = false;
        state.expire(&mut mouse, state.deadline().unwrap());
        assert_eq!(mouse.presses, [Direction::Press, Direction::Release]);
        state.deliver(&mut mouse, &p, false, true).unwrap();
        assert_eq!(mouse.moves, 2);
        assert!(state.deadline().is_none());
    }

    #[test]
    fn windows_drops_blocked_strokes_but_never_ignores_invalid_input_or_revocation() {
        let mut mouse = MockMouse { deny_key: true, ..Default::default() };
        let mut state = receiver::Playback::new(true);
        let mut p: Packet = serde_json::from_str(r#"{"x":0,"y":0,"buttons":0,"wheel":0,
            "stroke":{"key":"F5","shift":false,"alt":false,"primary":false,"ctrl":false}}"#).unwrap();
        assert!(receiver::Playback::new(false).deliver(&mut mouse, &p, true, true).is_err());
        state.deliver(&mut mouse, &p, true, true).unwrap();
        assert!(state.deliver(&mut mouse, &p, true, false).is_err());
        mouse.deny_key = false;
        p.stroke.as_mut().unwrap().key = "F6".into();
        state.deliver(&mut mouse, &p, true, true).unwrap();
        assert_eq!(mouse.keys, [(enigo::Key::F6, Direction::Click)]);
        p.stroke.as_mut().unwrap().key = "bogus".into();
        assert!(state.deliver(&mut mouse, &p, true, true).is_err());
    }

    #[test]
    fn old_packets_and_unknown_gestures_are_safe_and_stationary_frames_do_not_move_the_mouse() {
        use gesture::{Gesture, Phase};
        let mut mouse = MockMouse::default();
        let mut last = None;
        let mut p: Packet =
            serde_json::from_str(r#"{"x":100,"y":50,"wheel":0,"buttons":0}"#).unwrap();
        assert!(p.gesture.is_none() && p.pixels.is_none() && !p.gesture_keys);
        assert!(serde_json::to_value(&p).unwrap().get("gesture").is_none());
        apply(&mut mouse, &mut 0, &mut last, &p, false).unwrap();
        p.gesture = Some(Gesture::Zoom {
            phase: Phase::Change,
            delta: 0.02,
        });
        for _ in 0..50 {
            apply(&mut mouse, &mut 0, &mut last, &p, false).unwrap();
        }
        assert_eq!(mouse.moves, 1);
        p.x += 500;
        apply(&mut mouse, &mut 0, &mut last, &p, false).unwrap();
        assert_eq!(mouse.moves, 2);
        let unknown: Gesture = serde_json::from_str(r#"{"kind":"newGesture","value":5}"#).unwrap();
        assert!(unknown.bounded().is_none());
        assert!(
            Gesture::Dock {
                phase: Phase::End,
                motion: 7,
                progress: 1.,
                velocity: 1.
            }
            .bounded()
            .is_none()
        );
        assert!(
            Gesture::Zoom {
                phase: Phase::Change,
                delta: f64::NAN
            }
            .bounded()
            .is_none()
        );
    }

    #[test]
    fn mac_swipe_direction_and_shortcuts_match_across_system_versions() {
        use enigo::Key;
        use gesture::{Gesture, Phase, Swipe, dock_frame};
        for (modern, motion, offset, action, key) in [
            (false, 2, -0.5, Swipe::Overview, Key::UpArrow),
            (true, 2, 0.5, Swipe::Overview, Key::UpArrow),
            (true, 2, -0.5, Swipe::AppWindows, Key::DownArrow),
            (true, 1, -0.5, Swipe::SpaceLeft, Key::LeftArrow),
            (true, 1, 0.5, Swipe::SpaceRight, Key::RightArrow),
        ] {
            let Gesture::Dock {
                progress, velocity, ..
            } = dock_frame(Phase::End, motion, offset, offset * 2., modern)
            else {
                unreachable!()
            };
            assert_eq!(Swipe::dock(motion, progress), Some(action));
            assert_eq!(velocity, progress * 2.);
            let mut device = MockMouse::default();
            action.perform(&mut device, true);
            assert_eq!(
                device.keys,
                [
                    (Key::Control, Direction::Press),
                    (key, Direction::Click),
                    (Key::Control, Direction::Release),
                ]
            );
        }
    }

    #[test]
    fn edge_commits_only_the_current_completed_mac_swipe() {
        use gesture::{Gesture, Phase::*, Swipe};
        let mut swipe = mac_swipe::Swipes::default();
        let mut send = |phase, motion, p| {
            swipe
                .dock(phase, motion, p, 0., false)
                .and_then(Gesture::dock_action)
        };
        assert_eq!(send(End, 1, 0.6), Some(Swipe::SpaceRight));
        assert_eq!(send(Begin, 1, 0.), None);
        assert_eq!(send(Change, 1, 0.6), None);
        assert_eq!(send(End, 1, 0.), Some(Swipe::SpaceRight));
        assert_eq!(send(End, 1, 0.6), None);
        assert_eq!(send(Change, 2, -0.8), None);
        assert_eq!(send(Cancel, 2, -0.8), None);
        assert_eq!(send(End, 2, -0.8), None);
        assert_eq!(send(Begin, 2, -0.8), None);
        assert_eq!(send(End, 1, 0.), None);
        assert_eq!(send(Change, 2, -0.7), None);
        assert_eq!(send(End, 2, 0.), Some(Swipe::Overview));
    }

    #[test]
    fn precision_swipes_only_send_bounded_actions_with_keyboard_consent() {
        use enigo::Key;
        let mut device = MockMouse::default();
        let mut player = gesture::Playback::default();
        for (action, expected) in [
            ("spaceRight", Key::RightArrow),
            ("spaceLeft", Key::LeftArrow),
            ("nextApp", Key::Tab),
            ("previousApp", Key::Tab),
        ] {
            let swipe: gesture::Gesture = serde_json::from_value(serde_json::json!({
                "kind":"swipe", "action":action
            }))
            .unwrap();
            player.apply(&mut device, swipe, false);
            assert!(device.keys.is_empty());
            player.apply(&mut device, swipe, true);
            assert!(
                device.keys.contains(&(expected, Direction::Click)),
                "{action}"
            );
            device.keys.clear();
        }
        let invalid = serde_json::from_str(r#"{"kind":"swipe","action":"arbitrary"}"#).unwrap();
        player.apply(&mut device, invalid, true);
        assert!(device.keys.is_empty());
    }

    #[cfg(not(target_os = "macos"))]
    #[test]
    fn dock_end_without_progress_uses_last_change_once_and_honors_cancel() {
        use gesture::{Gesture, Phase::*};
        let mut mouse = MockMouse::default();
        let mut player = gesture::Playback::default();
        let dock = |phase, progress| Gesture::Dock {
            phase,
            motion: 2,
            progress,
            velocity: 0.,
        };
        for g in [
            dock(Begin, 0.),
            dock(Change, -0.6),
            dock(End, 0.),
            dock(End, 0.),
        ] {
            player.apply(&mut mouse, g, true);
        }
        assert_eq!(
            mouse.keys,
            [
                (enigo::Key::Meta, Direction::Press),
                (enigo::Key::Tab, Direction::Click),
                (enigo::Key::Meta, Direction::Release),
            ]
        );
        mouse.keys.clear();
        for g in [
            dock(Begin, 0.),
            dock(Change, -0.6),
            dock(Change, 0.),
            dock(End, 0.),
            dock(Begin, 0.),
            dock(Change, 0.5),
            dock(Cancel, 0.),
            dock(End, 0.),
        ] {
            player.apply(&mut mouse, g, true);
        }
        assert!(mouse.keys.is_empty());
    }

    #[cfg(not(target_os = "macos"))]
    #[test]
    fn shortcut_fallback_respects_consent_and_commits_only_completed_swipes() {
        use enigo::Key;
        use gesture::{Gesture, Phase::*};
        let mut m = MockMouse::default();
        let mut player = gesture::Playback::default();
        let zoom = |phase, delta| Gesture::Zoom { phase, delta };
        let dock = |phase, progress| Gesture::Dock {
            phase,
            motion: 1,
            progress,
            velocity: 0.,
        };
        for g in [
            zoom(Begin, 0.),
            zoom(Change, 0.3),
            zoom(End, 0.),
            Gesture::SmartZoom,
            dock(Begin, 0.),
            dock(End, -0.7),
        ] {
            player.apply(&mut m, g, false);
        }
        assert!(m.keys.is_empty());
        assert_eq!(m.scroll, 0);
        for g in [
            zoom(Begin, 0.),
            zoom(Change, 0.08),
            zoom(Change, 0.08),
            zoom(End, 0.),
        ] {
            player.apply(&mut m, g, true);
        }
        assert_eq!(m.scroll, -1);
        assert_eq!(
            m.keys,
            [
                (Key::Control, Direction::Press),
                (Key::Control, Direction::Release)
            ]
        );
        m.keys.clear();
        for g in [
            dock(Begin, 0.),
            dock(Cancel, -0.7),
            dock(Begin, 0.),
            dock(End, 0.02),
            dock(Begin, 0.),
            Gesture::Cancel,
            dock(End, 0.9),
        ] {
            player.apply(&mut m, g, true);
        }
        assert!(player.deadline().is_none());
        assert!(m.keys.is_empty());
        player.apply(&mut m, dock(Begin, 0.), true);
        assert!(player.deadline().is_some());
        player.apply(&mut m, dock(Change, -0.6), true);
        player.apply(&mut m, dock(End, -0.7), true);
        assert_eq!(
            m.keys,
            [
                (Key::Control, Direction::Press),
                (Key::Meta, Direction::Press),
                (Key::LeftArrow, Direction::Click),
                (Key::Meta, Direction::Release),
                (Key::Control, Direction::Release)
            ]
        );
        assert!(player.deadline().is_none());
    }

    #[tokio::test]
    async fn receiver_wakes_for_input_and_revocation_wins_over_queued_input() {
        let (tx, mut lease) = watch::channel(Instant::now());
        let (send, mut inbox) = tokio::sync::mpsc::channel(2);
        let (packet, ()) = tokio::join!(next_input(&mut lease, &mut inbox, None), async {
            tokio::task::yield_now().await;
            tx.send(Instant::now()).unwrap();
            send.send(1).await.unwrap();
        });
        assert_eq!(packet, Some(1));
        send.send(2).await.unwrap();
        drop(tx);
        assert_eq!(next_input(&mut lease, &mut inbox, None).await, None);
        assert_eq!(inbox.try_recv(), Ok(2));
    }

    #[tokio::test]
    async fn native_worker_wakes_on_input_and_exits_on_stop_without_another_packet() {
        let (tx, mut lease) = watch::channel(Instant::now());
        let (send, mut inbox) = tokio::sync::mpsc::channel(1);
        let (received, ack) = tokio::sync::oneshot::channel();
        let runtime = tokio::runtime::Handle::current();
        let worker = std::thread::spawn(move || {
            let value = runtime.block_on(next_input(&mut lease, &mut inbox, None));
            received.send(value).unwrap();
            runtime.block_on(next_input(&mut lease, &mut inbox, None))
        });
        send.send(42).await.unwrap();
        assert_eq!(ack.await.unwrap(), Some(42));
        drop(tx);
        assert_eq!(worker.join().unwrap(), None);
    }

    #[tokio::test]
    async fn expired_lease_and_stale_drag_never_apply_buffered_motion() {
        let (_tx, mut lease) = watch::channel(Instant::now() - LEASE);
        let (send, mut inbox) = tokio::sync::mpsc::channel(1);
        send.send(1).await.unwrap();
        assert_eq!(next_input(&mut lease, &mut inbox, None).await, None);
        let (_tx, mut lease) = watch::channel(Instant::now());
        let drag = Instant::now() - DRAG_TIMEOUT;
        assert_eq!(next_input(&mut lease, &mut inbox, Some(drag)).await, None);
        assert_eq!(inbox.try_recv(), Ok(1));
    }

    #[test]
    fn maps_edges_and_only_changes_buttons_once() {
        let mut m = MockMouse::default();
        let mut held = 0;
        for buttons in [1, 1, 0] {
            apply(
                &mut m,
                &mut held,
                &mut None,
                &Packet {
                    x: 65535,
                    y: 0,
                    buttons,
                    wheel: 1,
                    horizontal: -2,
                    stroke: None,
                    gesture: None,
                    pixels: None,
                    gesture_keys: false,
                    dock_action: None,
                },
                false,
            )
            .unwrap();
        }
        assert_eq!(m.pos, (1919, 0));
        assert_eq!(m.presses, [Direction::Press, Direction::Release]);
        assert_eq!(m.scroll, 3);
        assert_eq!(m.horizontal, -6);
        assert_eq!(held, 0);
    }

    #[test]
    fn keyboard_only_grant_ignores_all_remote_pointer_fields() {
        let mut m = MockMouse::default();
        let mut held = 0;
        let packet = Packet {
            x: 65535,
            y: 65535,
            buttons: 7,
            wheel: 8,
            horizontal: -8,
            stroke: None,
            gesture: None,
            pixels: None,
            gesture_keys: false,
            dock_action: None,
        };
        apply(&mut m, &mut held, &mut None, &packet, true).unwrap();
        assert_eq!(m.pos, (0, 0));
        assert!(m.presses.is_empty());
        assert_eq!((held, m.scroll, m.horizontal), (0, 0, 0));
    }

    #[cfg(not(target_os = "macos"))]
    #[test]
    fn active_windows_mouse_grant_reports_and_changes_swipe_access_without_keyboard() {
        use gesture::{Gesture, Phase, Swipe};
        use receiver::SwipeStatus::*;
        let mut device = MockMouse::default();
        let mut state = receiver::Playback::new(true);
        let mut p: Packet = serde_json::from_str(r#"{"x":4,"y":3,"buttons":0,"wheel":0}"#).unwrap();
        let mut input = |state: &mut receiver::Playback, device: &mut MockMouse, g| {
            p.gesture = Some(g);
            p.prepare_gesture(false);
            state.deliver(device, &p, false, false).unwrap();
            state.notice.take()
        };
        let up = Gesture::Swipe {
            action: Swipe::Overview,
        };
        assert_eq!(input(&mut state, &mut device, up), Some(Denied));
        assert!(device.keys.is_empty());
        state.allow_swipes = true;
        for phase in [Phase::Begin, Phase::Change, Phase::End] {
            let g = gesture::dock_frame(phase, 2, -0.7, 0., false);
            assert_eq!(
                input(&mut state, &mut device, g),
                (phase == Phase::End).then_some(Sent)
            );
        }
        assert_eq!(
            device.keys,
            [
                (enigo::Key::Meta, Direction::Press),
                (enigo::Key::Tab, Direction::Click),
                (enigo::Key::Meta, Direction::Release),
            ]
        );
        device.keys.clear();
        device.secure_desktop = true;
        assert_eq!(input(&mut state, &mut device, up), Some(Blocked));
        device.secure_desktop = false;
        state.allow_swipes = false;
        assert_eq!(input(&mut state, &mut device, up), Some(Denied));
        assert!(device.keys.is_empty());
        assert_eq!(input(&mut state, &mut device, Gesture::Cancel), None);
        assert_eq!(input(&mut state, &mut device, Gesture::SmartZoom), None);
    }

    // TwinDesk's Mac helper commits a meaning on the terminal packet. The
    // Windows receiver should not need earlier animation samples to interpret it.
    #[cfg(not(target_os = "macos"))]
    #[tokio::test]
    async fn mac_contacts_reach_windows_through_the_mouse_only_http_sender() {
        use std::io::{BufRead, BufReader, Read, Write};

        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let sender = PointerSender {
            sharing: Default::default(),
            client: reqwest::Client::builder().no_proxy().build().unwrap(),
            endpoint: "pointer",
            url: format!("http://{}/pointer", listener.local_addr().unwrap()),
            key: pointer_cipher(&[4; 32]),
        };
        let receiver_key = pointer_cipher(&[4; 32]);
        let mut challenge = uuid::Uuid::new_v4().to_string();
        let mut playback = receiver::Playback::new(true);
        let mut hand = mac_swipe::Swipes::default();
        let route = serde_json::from_str(r#"{"display":[0,0,1920,1080,1],"vertical":false,"forward":true,"x":200,"y":500,"keyboard":false}"#).unwrap();
        let mut stream = stream::Stream::new(route).unwrap();
        let feed = stream::Feed::default();
        for (fingers, grant) in [(3, false), (3, true), (4, true)] {
            let mut events = stream::Events::default();
            for y in [0.2, 0.6] {
                let points: Vec<_> = (0..fingers).map(|i| (i, 0.2 * i as f64, y)).collect();
                assert!(hand.touches(&points, false).is_none());
            }
            events.gesture(hand.touches(&[], false).unwrap());
            stream
                .publish(&feed, 0., 0., events, &mut Instant::now())
                .unwrap();
            let (packet, _) = feed.next().await.unwrap().unwrap();
            let server = listener.try_clone().unwrap();
            let next = uuid::Uuid::new_v4().to_string();
            let reply = next.clone();
            let read = std::thread::spawn(move || {
                let mut input = BufReader::new(server.accept().unwrap().0);
                input
                    .get_ref()
                    .set_read_timeout(Some(Duration::from_secs(2)))
                    .unwrap();
                let mut headers = input.by_ref().lines().map(Result::unwrap);
                assert_eq!(headers.next().unwrap(), "POST /pointer HTTP/1.1");
                let size: usize = headers
                    .take_while(|s| !s.is_empty())
                    .filter_map(|s| {
                        s.to_lowercase()
                            .strip_prefix("content-length: ")?
                            .parse()
                            .ok()
                    })
                    .last()
                    .unwrap();
                assert!(size <= 512);
                let mut data = vec![0; size];
                input.read_exact(&mut data).unwrap();
                write!(
                    input.get_mut(),
                    "HTTP/1.1 200 OK\r\nConnection: close\r\nContent-Length: 36\r\n\r\n{reply}"
                )
                .unwrap();
                data
            });
            let (ack, action) = sender.send(challenge.clone(), Some(packet)).await.unwrap();
            assert_eq!(ack, Some(next.clone()));
            assert_eq!(action, Some(gesture::Swipe::Overview));
            let data = open(&receiver_key, &mut read.join().unwrap()).unwrap();
            let (received, packet): (String, Packet) = serde_json::from_str(&data).unwrap();
            assert_eq!(received, challenge);
            challenge = next;
            assert!(!packet.gesture_keys && packet.stroke.is_none());
            playback.allow_swipes = grant;
            let mut mouse = MockMouse::default();
            playback.deliver(&mut mouse, &packet, false, false).unwrap();
            use receiver::SwipeStatus::{Denied, Sent};
            assert_eq!(playback.notice, Some(if grant { Sent } else { Denied }));
            assert_eq!(
                mouse
                    .keys
                    .iter()
                    .filter(|k| **k == (enigo::Key::Tab, Direction::Click))
                    .count(),
                usize::from(grant)
            );
        }
    }

    #[cfg(not(target_os = "macos"))]
    #[test]
    fn mac_completion_survives_wire_roundtrip_without_a_windows_animation() {
        use enigo::Key;
        use gesture::{Phase::End, dock_frame};
        let key = pointer_cipher(&[4; 32]);
        let nonce = uuid::Uuid::new_v4().to_string();
        for (axis, progress, modern, meaning, primary) in [
            (1, -0.4, false, "spaceLeft", Key::LeftArrow),
            (1, 0.4, true, "spaceRight", Key::RightArrow),
            (2, -0.6, false, "overview", Key::Tab),
            (2, 0.6, true, "overview", Key::Tab),
            (2, -0.6, true, "appWindows", desktop_key()),
        ] {
            let route = serde_json::from_str(r#"{"display":[0,0,1920,1080,1],"vertical":false,"forward":true,"x":200,"y":500,"keyboard":true}"#).unwrap();
            let mut stream = stream::Stream::new(route).unwrap();
            let mut events = stream::Events::default();
            events.gesture(dock_frame(End, axis, progress, 0., modern));
            let mut packet = stream
                .update(0., 0., events, Duration::ZERO)
                .unwrap()
                .unwrap();
            packet.prepare_gesture(true);
            let json = serde_json::to_string(&(&nonce, &packet)).unwrap();
            let mut sealed = seal(&key, json).unwrap();
            assert!(sealed.len() <= 512);
            let (received, mut packet): (String, Packet) =
                serde_json::from_str(&open(&key, &mut sealed).unwrap()).unwrap();
            assert_eq!(received, nonce);
            let mut mouse = MockMouse::default();
            let mut playback = receiver::Playback::new(true);
            playback.deliver(&mut mouse, &packet, false, false).unwrap();
            assert!(mouse.keys.is_empty());
            assert_eq!(
                serde_json::to_value(&packet).unwrap()["dockAction"],
                meaning
            );
            playback.deliver(&mut mouse, &packet, false, true).unwrap();
            assert_eq!(
                mouse
                    .keys
                    .iter()
                    .filter(|(_, d)| *d == Direction::Click)
                    .count(),
                1
            );
            assert!(mouse.keys.contains(&(primary, Direction::Click)));
            assert!(mouse.keys.contains(&(Key::Meta, Direction::Press)));
            assert!(mouse.keys.contains(&(Key::Meta, Direction::Release)));
            mouse.keys.clear();
            packet.gesture_keys = false;
            playback.deliver(&mut mouse, &packet, false, true).unwrap();
            assert!(mouse.keys.is_empty());
        }
    }

    #[cfg(not(target_os = "macos"))]
    #[test]
    fn swipe_grant_is_local_and_cannot_authorize_other_shortcuts_or_text() {
        use gesture::{Gesture, Phase::*, Swipe::*, dock_frame};
        let mut mouse = MockMouse::default();
        let mut playback = receiver::Playback::new(true);
        let mut p: Packet =
            serde_json::from_str(r#"{"x":20,"y":40,"wheel":0,"buttons":0}"#).unwrap();
        p.gesture = Some(dock_frame(End, 1, 0.5, 0., false));
        p.prepare_gesture(false);
        playback.deliver(&mut mouse, &p, false, false).unwrap();
        assert!(mouse.keys.is_empty());
        playback.allow_swipes = true;
        p.dock_action = Some(Launcher);
        playback.deliver(&mut mouse, &p, false, false).unwrap();
        assert!(mouse.keys.is_empty());
        for frame in [
            Gesture::Swipe { action: Launcher },
            Gesture::Swipe { action: NextApp },
            Gesture::SmartZoom,
            Gesture::Zoom {
                phase: Begin,
                delta: 0.8,
            },
            dock_frame(End, 3, -0.6, 0., false),
            dock_frame(Cancel, 1, 0.4, 0., false),
            dock_frame(End, 2, 0.09, 0., false),
        ] {
            p.gesture = Some(frame);
            p.prepare_gesture(true);
            playback.deliver(&mut mouse, &p, false, false).unwrap();
        }
        assert!(mouse.keys.is_empty());
        assert_eq!(mouse.scroll, 0);
        for frame in [
            dock_frame(Begin, 1, 0., 0., false),
            dock_frame(Change, 1, 0.4, 0., false),
            dock_frame(End, 1, 0.6, 0., false),
            Gesture::Swipe { action: Overview },
        ] {
            p.gesture = Some(frame);
            p.prepare_gesture(false);
            playback.deliver(&mut mouse, &p, true, true).unwrap();
            playback.deliver(&mut mouse, &p, false, false).unwrap();
        }
        let clicks: Vec<_> = mouse
            .keys
            .iter()
            .filter_map(|&(k, d)| (d == Direction::Click).then_some(k))
            .collect();
        assert_eq!(clicks, [enigo::Key::RightArrow, enigo::Key::Tab]);
        p.stroke = Some(
            serde_json::from_str(
                r#"{"key":"x","primary":false,"ctrl":false,"alt":false,"shift":false}"#,
            )
            .unwrap(),
        );
        assert!(playback.deliver(&mut mouse, &p, false, false).is_err());
    }

    #[cfg(not(target_os = "macos"))]
    fn desktop_key() -> enigo::Key {
        #[cfg(windows)]
        return enigo::Key::D;
        #[cfg(not(windows))]
        enigo::Key::Unicode('d')
    }

    #[test]
    fn encrypted_gesture_packet_fits_the_existing_lan_limit() {
        let key = pointer_cipher(&[7; 32]);
        let challenge = uuid::Uuid::new_v4().to_string();
        let packet = Packet {
            x: 65535,
            y: 65535,
            buttons: 7,
            wheel: -8,
            horizontal: -8,
            pixels: Some([-320, 320]),
            gesture: Some(gesture::Gesture::Dock {
                phase: gesture::Phase::Change,
                motion: 2,
                progress: -0.12345678912345678,
                velocity: -98.12345678912345,
            }),
            gesture_keys: true,
            dock_action: None,
            stroke: None,
        };
        let json = serde_json::to_string(&(&challenge, &packet)).unwrap();
        let mut sealed = seal(&key, json).unwrap();
        assert!(sealed.len() <= 512);
        let (nonce, decoded): (String, Packet) =
            serde_json::from_str(&open(&key, &mut sealed).unwrap()).unwrap();
        assert_eq!(nonce, challenge);
        assert!(matches!(
            decoded.gesture,
            Some(gesture::Gesture::Dock { motion: 2, .. })
        ));
        assert!(decoded.gesture_keys);
        assert_eq!(decoded.pixels, packet.pixels);
    }

    #[test]
    fn rejects_screen_frames_and_modified_packets() {
        let key = pointer_cipher(&[4; 32]);
        let mut data = seal(&key, "mouse".into()).unwrap();
        assert!(open(&cipher(&[4; 32]), &mut data.clone()).is_err());
        assert_eq!(open(&key, &mut data.clone()).unwrap(), "mouse");
        data[0] ^= 1;
        assert!(open(&key, &mut data).is_err());
    }
}
