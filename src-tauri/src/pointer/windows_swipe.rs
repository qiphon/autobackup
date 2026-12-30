// Fixed Windows shell shortcuts. Neither scan codes nor flags come from the peer.
use super::gesture::Swipe;
use enigo::{InputError, InputResult};

#[derive(Clone, Copy, Debug, Default, PartialEq)]
struct Scan {
    code: u16,
    extended: bool,
    up: bool,
}

fn release_with(pending: &mut Vec<Scan>, mut submit: impl FnMut(&[Scan]) -> usize) -> bool {
    if !pending.is_empty() {
        let sent = submit(pending);
        pending.drain(..sent);
    }
    pending.is_empty()
}

fn send_with(
    action: Swipe,
    pending: &mut Vec<Scan>,
    mut submit: impl FnMut(&[Scan]) -> usize,
) -> InputResult<()> {
    // Set 1 scan codes. E0 is encoded as KEYEVENTF_EXTENDEDKEY, not in wScan.
    let keys: &[u16] = match action {
        Swipe::SpaceLeft => &[0x1d, 0xe05b, 0xe04b],
        Swipe::SpaceRight => &[0x1d, 0xe05b, 0xe04d],
        Swipe::Overview => &[0xe05b, 0x0f],
        Swipe::AppWindows | Swipe::Desktop => &[0xe05b, 0x20],
        _ => return Err(InputError::InvalidInput("unsupported desktop swipe")),
    };
    if !release_with(pending, &mut submit) {
        return Err(InputError::Simulate("desktop swipe release blocked"));
    }
    let mut events = [Scan::default(); 6];
    let count = keys.len() * 2;
    let batch = &mut events[..count];
    for (i, &key) in keys.iter().enumerate() {
        let down = Scan {
            code: key & 0xff,
            extended: key >> 8 == 0xe0,
            up: false,
        };
        batch[i] = down;
        batch[count - 1 - i] = Scan { up: true, ..down };
    }
    let sent = submit(batch);
    if sent == batch.len() {
        return Ok(());
    }
    // SendInput inserts a prefix. The reverse-order tail releases exactly
    // the presses still outstanding, including a partially sent key-up run.
    let held = sent.min(batch.len() - sent);
    pending.extend_from_slice(&batch[batch.len() - held..]);
    release_with(pending, submit);
    Err(InputError::Simulate("incomplete desktop swipe"))
}

// Each grant owns a dedicated input thread. If a desktop switch blocks
// cleanup, its existing release timer can finish just this grant's key-ups.
#[cfg(windows)]
thread_local! {
    static PENDING: std::cell::RefCell<Vec<Scan>> = const { std::cell::RefCell::new(Vec::new()) };
}

#[cfg(windows)]
pub(super) fn send(action: Swipe) -> InputResult<()> {
    PENDING.with_borrow_mut(|pending| send_with(action, pending, submit))
}

#[cfg(windows)]
pub(crate) fn release_pending() -> bool {
    PENDING.with_borrow_mut(|pending| release_with(pending, submit))
}

#[cfg(windows)]
fn native(scan: Scan) -> windows_sys::Win32::UI::Input::KeyboardAndMouse::INPUT {
    use windows_sys::Win32::UI::Input::KeyboardAndMouse::*;
    let mut flags = KEYEVENTF_SCANCODE;
    if scan.extended {
        flags |= KEYEVENTF_EXTENDEDKEY;
    }
    if scan.up {
        flags |= KEYEVENTF_KEYUP;
    }
    INPUT {
        r#type: INPUT_KEYBOARD,
        Anonymous: INPUT_0 {
            ki: KEYBDINPUT {
                wScan: scan.code,
                dwFlags: flags,
                ..Default::default()
            },
        },
    }
}

#[cfg(all(windows, not(test)))]
fn submit(batch: &[Scan]) -> usize {
    use windows_sys::Win32::UI::Input::KeyboardAndMouse::{INPUT, SendInput};
    let inputs: Vec<_> = batch.iter().copied().map(native).collect();
    // SAFETY: At most six initialized INPUT records live through this call.
    unsafe {
        SendInput(
            inputs.len() as u32,
            inputs.as_ptr(),
            size_of::<INPUT>() as i32,
        ) as usize
    }
}

#[cfg(all(windows, test))]
fn submit(_: &[Scan]) -> usize {
    panic!("unit tests must use a recording input device")
}

#[cfg(test)]
mod tests {
    use super::*;
    use Swipe::*;

    #[test]
    fn twindesk_shell_shortcuts_use_physical_keys_and_reverse_releases() {
        let win = (0x5b, true);
        let ctrl = (0x1d, false);
        for (action, keys) in [
            (SpaceLeft, vec![ctrl, win, (0x4b, true)]),
            (SpaceRight, vec![ctrl, win, (0x4d, true)]),
            (Overview, vec![win, (0x0f, false)]),
            (AppWindows, vec![win, (0x20, false)]),
            (Desktop, vec![win, (0x20, false)]),
        ] {
            let mut calls = 0;
            send_with(action, &mut vec![], |batch| {
                calls += 1;
                assert_eq!(batch.len(), 2 * keys.len());
                for (i, &(code, extended)) in keys.iter().enumerate() {
                    let key = Scan {
                        code,
                        extended,
                        up: false,
                    };
                    assert_eq!(batch[i], key);
                    assert_eq!(batch[batch.len() - 1 - i], Scan { up: true, ..key });
                }
                batch.len()
            })
            .unwrap();
            assert_eq!(calls, 1);
        }
        for other in [Launcher, PreviousApp, NextApp, Unknown] {
            assert!(send_with(other, &mut vec![], |_| panic!("unexpected input")).is_err());
        }
    }

    #[test]
    fn a_partial_batch_releases_only_the_keys_still_held_and_never_repeats_the_action() {
        for accepted in 0..6 {
            let mut pending = vec![];
            let mut calls = 0;
            let mut delivered = vec![];
            let result = send_with(SpaceLeft, &mut pending, |batch| {
                calls += 1;
                let count = if calls == 1 {
                    accepted
                } else {
                    assert!(batch.iter().all(|key| key.up));
                    batch.len()
                };
                delivered.extend_from_slice(&batch[..count]);
                count
            });
            assert!(matches!(result, Err(InputError::Simulate(_))));
            assert_eq!(calls, if accepted == 0 { 1 } else { 2 });
            let pressed = accepted.min(3);
            assert_eq!(delivered.len(), pressed * 2);
            for i in 0..pressed {
                assert_eq!(
                    delivered[delivered.len() - 1 - i],
                    Scan {
                        up: true,
                        ..delivered[i]
                    }
                );
            }
            assert!(pending.is_empty());
        }
    }

    #[test]
    fn a_blocked_cleanup_retries_only_outstanding_releases_before_any_new_chord() {
        let mut pending = vec![];
        let mut counts = [3, 1].into_iter();
        assert!(send_with(SpaceRight, &mut pending, |_| counts.next().unwrap()).is_err());
        assert_eq!(pending.len(), 2);
        assert!(
            send_with(Overview, &mut pending, |batch| {
                assert!(batch.iter().all(|key| key.up));
                0
            })
            .is_err()
        );
        assert!(release_with(&mut pending, |batch| {
            assert_eq!(
                batch.iter().map(|s| s.code).collect::<Vec<_>>(),
                [0x5b, 0x1d]
            );
            batch.len()
        }));
        assert!(pending.is_empty());
    }

    #[cfg(windows)]
    #[test]
    fn native_scan_input_has_zero_vk_and_no_unicode_or_layout_translation() {
        use windows_sys::Win32::UI::Input::KeyboardAndMouse::*;
        send_with(SpaceRight, &mut vec![], |batch| {
            for (i, step) in batch.iter().enumerate() {
                let input = native(*step);
                assert_eq!(input.r#type, INPUT_KEYBOARD);
                // SAFETY: native constructed a keyboard event.
                let key = unsafe { input.Anonymous.ki };
                assert_eq!(key.wVk, 0);
                assert_eq!(key.wScan, [0x1d, 0x5b, 0x4d, 0x4d, 0x5b, 0x1d][i]);
                assert_eq!(key.dwFlags, [8, 9, 9, 11, 11, 10][i]);
            }
            batch.len()
        })
        .unwrap();
    }
}
