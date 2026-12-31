//! Optional, local-only activation check. No keyboard event subscription,
//! character lookup or dependence on which application has focus.
use tauri::WebviewWindow;

fn mask(shift: bool, ctrl: bool, alt: bool, meta: bool) -> u8 {
    u8::from(shift) | (u8::from(ctrl) << 1) | (u8::from(alt) << 2) | (u8::from(meta) << 3)
}

#[cfg(windows)]
pub(super) async fn current(_: &WebviewWindow) -> Result<u8, String> {
    use windows_sys::Win32::UI::Input::KeyboardAndMouse::{
        GetAsyncKeyState, VK_CONTROL, VK_LWIN, VK_MENU, VK_RWIN, VK_SHIFT,
    };
    // SAFETY: These virtual key constants require no pointers. Only the
    // high bit describes the current state; ignore historical presses.
    let down = |key: u16| unsafe { GetAsyncKeyState(i32::from(key)) < 0 };
    Ok(mask(
        down(VK_SHIFT),
        down(VK_CONTROL),
        down(VK_MENU),
        down(VK_LWIN) || down(VK_RWIN),
    ))
}

#[cfg(target_os = "macos")]
pub(super) async fn current(_: &WebviewWindow) -> Result<u8, String> {
    use objc2_app_kit::{NSEvent, NSEventModifierFlags as Flags};
    let state = NSEvent::modifierFlags_class();
    Ok(mask(
        state.contains(Flags::Shift),
        state.contains(Flags::Control),
        state.contains(Flags::Option),
        state.contains(Flags::Command),
    ))
}

#[cfg(target_os = "linux")]
fn x11_mask(state: gtk::gdk::ModifierType) -> u8 {
    use gtk::gdk::ModifierType as Flags;
    mask(
        state.contains(Flags::SHIFT_MASK),
        state.contains(Flags::CONTROL_MASK),
        state.contains(Flags::MOD1_MASK),
        state.intersects(Flags::SUPER_MASK | Flags::MOD4_MASK),
    )
}

#[cfg(target_os = "linux")]
pub(super) async fn current(window: &WebviewWindow) -> Result<u8, String> {
    use gtk::gdk::{Display, prelude::SeatExt};
    fn read() -> Option<u8> {
        // Query the X11 root, not a window that may be hidden or unfocused.
        let display = Display::default()?;
        let root = display.default_screen().root_window()?;
        let pointer = display.default_seat()?.pointer()?;
        Some(x11_mask(root.device_position(&pointer).3))
    }
    let (tx, rx) = tokio::sync::oneshot::channel();
    window
        .run_on_main_thread(move || {
            let _ = tx.send(read());
        })
        .map_err(|_| super::POSITION_ERROR)?;
    rx.await
        .ok()
        .flatten()
        .ok_or_else(|| "无法获取跨屏修饰键状态。".into())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::pointer::Sample;

    #[test]
    fn reports_only_the_four_activation_bits_when_requested() {
        let mut sample = Sample::default();
        assert!(
            serde_json::to_value(&sample)
                .unwrap()
                .get("edgeModifiers")
                .is_none()
        );
        for bits in 0..16u8 {
            sample.edge_modifiers = Some(mask(
                bits & 1 != 0,
                bits & 2 != 0,
                bits & 4 != 0,
                bits & 8 != 0,
            ));
            assert_eq!(
                serde_json::to_value(&sample).unwrap()["edgeModifiers"],
                bits
            );
        }
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn x11_ignores_locks_and_pointer_buttons() {
        use gtk::gdk::ModifierType as Flags;
        let ignored = Flags::LOCK_MASK | Flags::MOD2_MASK | Flags::BUTTON1_MASK;
        assert_eq!(x11_mask(ignored), 0);
        assert_eq!(
            x11_mask(ignored | Flags::SHIFT_MASK | Flags::CONTROL_MASK),
            3
        );
        assert_eq!(x11_mask(Flags::MOD1_MASK | Flags::MOD4_MASK), 12);
        assert_eq!(x11_mask(Flags::SUPER_MASK), 8);
    }
}
