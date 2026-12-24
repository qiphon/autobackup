mod input;
use crate::{
    cast::{cipher, open, seal},
    lan_sharing::shared,
};
use enigo::{Axis, Button, Coordinate, Direction, Enigo, Mouse, Settings};
use serde::{Deserialize, Serialize};
use std::{
    sync::{Mutex, mpsc},
    time::{Duration, Instant},
};
use tauri::{Manager, PhysicalPosition, State, WebviewWindow};

#[derive(Default)]
pub struct Receiver(Mutex<Option<mpsc::Sender<()>>>);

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
    packet: &Packet,
    typing: bool,
) -> enigo::InputResult<()> {
    // Only the receiver's local consent determines whether pointer data applies.
    if typing {
        return Ok(());
    }
    let (w, h) = mouse.main_display()?;
    let pixel = |v: u16, size: i32| (i64::from(v) * i64::from(size - 1) / 65535) as i32;
    mouse.move_mouse(pixel(packet.x, w), pixel(packet.y, h), Coordinate::Abs)?;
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
) -> Result<(), String> {
    main_only(&window)?;
    let sharing = shared(window.app_handle()).await?;
    let key = pointer_cipher(&sharing.screen_key(&link).await?);
    let typing = typing.unwrap_or(false);
    let keyboard = keyboard.unwrap_or(false);
    let mut inbox = if typing {
        if !keyboard {
            return Err("请先允许键盘共享。".into());
        }
        sharing.allow_typing(link).await
    } else {
        sharing.allow_input(link, keyboard).await
    };
    let (tx, lease) = mpsc::channel();
    *state.0.lock().map_err(|_| "鼠标服务不可用")? = Some(tx);
    // Keep the native input handle on one thread. The UI must renew its lease.
    std::thread::spawn(move || {
        let Ok(mut mouse) = Enigo::new(&Settings::default()) else {
            return;
        };
        let mut renewed = Instant::now();
        let mut last = Instant::now();
        let mut held = 0;
        loop {
            match lease.try_recv() {
                Ok(()) => renewed = Instant::now(),
                Err(mpsc::TryRecvError::Disconnected) => break,
                _ => {}
            }
            if renewed.elapsed() > Duration::from_secs(2)
                || (held != 0 && last.elapsed() > Duration::from_millis(600))
            {
                break;
            }
            match inbox.try_recv() {
                Ok((expected, bytes)) => {
                    let Ok(data) = open(&key, &mut bytes.to_vec()) else {
                        break;
                    };
                    let Ok((nonce, packet)) = serde_json::from_str::<(String, Packet)>(&data)
                    else {
                        break;
                    };
                    if nonce != expected {
                        break;
                    }
                    if apply(&mut mouse, &mut held, &packet, typing).is_err() {
                        break;
                    }
                    if let Some(stroke) = &packet.stroke {
                        if !keyboard || input::type_key(&mut mouse, stroke).is_err() {
                            break;
                        }
                    }
                    last = Instant::now();
                }
                Err(tokio::sync::mpsc::error::TryRecvError::Disconnected) => break,
                Err(_) => std::thread::sleep(Duration::from_millis(4)),
            }
        }
        for (bit, button) in BUTTONS {
            if held & bit != 0 {
                let _ = mouse.button(button, Direction::Release);
            }
        }
    });
    Ok(())
}

#[tauri::command]
pub fn mouse_lease(window: WebviewWindow, state: State<'_, Receiver>, stop: bool) -> bool {
    if window.label() != "main" {
        return false;
    }
    let Ok(mut slot) = state.0.lock() else {
        return false;
    };
    if stop {
        slot.take();
        return false;
    }
    slot.as_ref().is_some_and(|tx| tx.send(()).is_ok())
}

#[tauri::command]
pub async fn mouse_send(
    window: WebviewWindow,
    link: String,
    challenge: String,
    packet: Option<Packet>,
    keyboard: Option<bool>,
    typing: Option<bool>,
) -> Result<String, String> {
    main_only(&window)?;
    let sharing = shared(window.app_handle()).await?;
    let key = pointer_cipher(&sharing.screen_key(&link).await?);
    let typing = typing.unwrap_or(false);
    let endpoint = if typing {
        if !keyboard.unwrap_or(false) {
            return Err("请先开启键盘共享。".into());
        }
        "typing"
    } else if keyboard.unwrap_or(false) {
        "keyboard"
    } else {
        "pointer"
    };
    let mut request = sharing
        .client()?
        .post(format!("{link}/{endpoint}"))
        .timeout(Duration::from_millis(450));
    if let Some(packet) = packet {
        let json = serde_json::to_string(&(challenge, packet)).map_err(|_| "鼠标数据无效")?;
        request = request.body(seal(&key, json)?);
    }
    let mut response = request
        .send()
        .await
        .and_then(|r| r.error_for_status())
        .map_err(|_| {
            if typing {
                "请确认双方已升级，并在对方设备上选择「仅允许键盘输入」。"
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
    Ok(nonce)
}

#[derive(Serialize)]
pub struct Sample {
    x: f64,
    y: f64,
    displays: Vec<[f64; 5]>,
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

fn window_offset(global: f64, origin: i32, scale: f64) -> i32 {
    (global / scale - origin as f64).round() as i32
}

// A warp can land on a different physical pixel than requested (notably
// macOS fractional scaling and the conversion between Cocoa and Quartz).
// Use two actual global samples. Never integrate the warp error as input.
#[derive(Default)]
pub struct CursorAnchor(Mutex<Option<[f64; 2]>>);

fn movement(current: [f64; 2], anchor: [f64; 2]) -> [f64; 2] {
    [current[0] - anchor[0], current[1] - anchor[1]]
}

#[cfg(test)]
mod coordinates {
    use super::*;

    #[test]
    fn mixed_scale_warp_has_no_phantom_motion() {
        for k in [0.5, 1.0, 1.5, 2.0] {
            let center = -1200.0 * k;
            let actual = [center, center - 0.5];
            assert_eq!(movement(actual, actual), [0.0, 0.0]);
            assert_eq!(movement([center + 10.0, center - 0.5], actual), [10.0, 0.0]);
            assert_eq!(window_offset(center, -1600, k), 400);
        }
    }

    #[test]
    fn many_idle_samples_never_accumulate_warp_bias_or_swallow_one_pixel() {
        for bias in [-22.0, -1.0, -0.5, 0.25, 1.0] {
            let landing = [-640.0, 480.0 + bias];
            let total: f64 = (0..1000).map(|_| movement(landing, landing)[1]).sum();
            assert_eq!(total, 0.0);
            for dy in [-1.0, 1.0] {
                assert_eq!(movement([landing[0], landing[1] + dy], landing), [0.0, dy]);
            }
        }
    }

    #[test]
    fn return_can_land_outside_the_capture_window() {
        assert_eq!(window_offset(-128.0, 100, 2.0), -164);
        assert_eq!(window_offset(1903.0, -500, 1.0), 2403);
    }
}

#[tauri::command]
pub async fn mouse_position(
    window: WebviewWindow,
    anchor: State<'_, CursorAnchor>,
    mode: String,
    target: Option<[f64; 2]>,
) -> Result<Sample, String> {
    main_only(&window)?;
    let fail = |_| "无法读取或移动鼠标，请检查系统权限。".to_string();
    let scale = window
        .primary_monitor()
        .map_err(fail)?
        .ok_or("没有主屏幕")?
        .scale_factor();
    let p = window.cursor_position().map_err(fail)?;
    let mut sample = Sample {
        x: p.x,
        y: p.y,
        displays: Vec::new(),
    };
    if mode == "edge" {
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
    if mode == "enter" {
        window.unminimize().map_err(fail)?;
        window.show().map_err(fail)?;
        window.set_focus().map_err(fail)?;
        // The native window and its webview have separate keyboard focus.
        window.as_ref().set_focus().map_err(fail)?;
    } else if !window.is_focused().map_err(fail)? {
        return Err("窗口已失去焦点".into());
    }
    let mut last = anchor.0.lock().map_err(|_| "鼠标定位不可用")?;
    let delta = if mode == "move" {
        let previous = (*last).ok_or("请重新进入跨屏控制")?;
        movement([p.x, p.y], previous)
    } else {
        [0.0, 0.0]
    };
    sample.x = delta[0];
    sample.y = delta[1];
    if mode == "move" && delta == [0.0, 0.0] {
        return Ok(sample);
    }
    let k = ratio(scale, window.scale_factor().map_err(fail)?);
    let origin = window.inner_position().map_err(fail)?;
    let size = window.inner_size().map_err(fail)?;
    let center = PhysicalPosition::new((size.width / 2) as i32, (size.height / 2) as i32);
    let destination = match mode.as_str() {
        "enter" | "move" => center,
        "return" => {
            let [x, y] = target.ok_or("缺少返回位置")?;
            PhysicalPosition::new(window_offset(x, origin.x, k), window_offset(y, origin.y, k))
        }
        _ => return Err("鼠标操作无效".into()),
    };
    *last = None;
    window.set_cursor_position(destination).map_err(fail)?;
    if mode != "return" {
        let actual = window.cursor_position().map_err(fail)?;
        *last = Some([actual.x, actual.y]);
    }
    Ok(sample)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[derive(Default)]
    struct MockMouse {
        pos: (i32, i32),
        presses: Vec<Direction>,
        scroll: i32,
        horizontal: i32,
    }
    impl Mouse for MockMouse {
        fn main_display(&self) -> enigo::InputResult<(i32, i32)> {
            Ok((1920, 1080))
        }
        fn location(&self) -> enigo::InputResult<(i32, i32)> {
            Ok(self.pos)
        }
        fn move_mouse(&mut self, x: i32, y: i32, _: Coordinate) -> enigo::InputResult<()> {
            self.pos = (x, y);
            Ok(())
        }
        fn button(&mut self, _: Button, d: Direction) -> enigo::InputResult<()> {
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

    #[test]
    fn maps_edges_and_only_changes_buttons_once() {
        let mut m = MockMouse::default();
        let mut held = 0;
        for buttons in [1, 1, 0] {
            apply(
                &mut m,
                &mut held,
                &Packet {
                    x: 65535,
                    y: 0,
                    buttons,
                    wheel: 1,
                    horizontal: -2,
                    stroke: None,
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
        };
        apply(&mut m, &mut held, &packet, true).unwrap();
        assert_eq!(m.pos, (0, 0));
        assert!(m.presses.is_empty());
        assert_eq!((held, m.scroll, m.horizontal), (0, 0, 0));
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
