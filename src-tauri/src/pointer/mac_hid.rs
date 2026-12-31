//! A private run loop keeps motion and button transitions in HID order even
//! while AppKit is coalescing events for a background window.
use super::{
    capture::{Mode, Output},
    quartz,
    timing::Timing,
};
use objc2_core_foundation::{CFRunLoop, CFRunLoopRunResult, kCFRunLoopDefaultMode};
use objc2_core_graphics::{
    CGEvent, CGEventField as Field, CGEventTapLocation, CGEventTapProxy, CGEventType as Kind,
};
use std::{
    cell::{Cell, OnceCell},
    ffi::c_void,
    ptr::NonNull,
    sync::Arc,
    thread,
    time::{Duration, Instant},
};

// Each worker serves one crossing. Its tap never outlives this thread, and
// neither an AppKit object nor an unretained context crosses threads.
thread_local! {
    static OUTPUT: OnceCell<Arc<Output>> = const { OnceCell::new() };
    static DISABLED: Cell<Option<Kind>> = const { Cell::new(None) };
}

// Permit isolated WindowServer timeouts throughout a long crossing, but
// fall back to AppKit if the same tap keeps timing out in quick succession.
#[derive(Default)]
struct Recovery {
    last: Option<Instant>,
    attempts: u8,
}

impl Recovery {
    fn retry(&mut self, reason: Kind, mode: Option<Mode>, now: Instant) -> bool {
        if reason != Kind::TapDisabledByTimeout || !matches!(mode, Some(Mode::Native { .. })) {
            return false;
        }
        if self
            .last
            .is_some_and(|at| now.saturating_duration_since(at) >= Duration::from_secs(2))
        {
            self.attempts = 0;
        }
        if self.attempts >= 2 {
            return false;
        }
        self.last = Some(now);
        self.attempts += 1;
        true
    }
}

// NSThread.qualityOfService is read-only once a thread has started.
// Only change the two dedicated threads, never the application's shared pool.
pub(super) fn interactive(timing: &Timing) {
    // SAFETY: Sets the current thread's QoS with a valid class and zero offset.
    let result = unsafe {
        libc::pthread_set_qos_class_self_np(libc::qos_class_t::QOS_CLASS_USER_INTERACTIVE, 0)
    };
    if result != 0 {
        timing.qos_failed();
    }
}

pub(super) fn start(output: Arc<Output>) {
    // AppKit remains the fallback until the worker has a working tap.
    let _ = thread::Builder::new()
        .name("mouse-hid".into())
        .spawn(move || {
            interactive(&output.timing);
            OUTPUT.with(|slot| run(slot.get_or_init(|| output)));
        });
}

fn run(output: &Output) {
    let Some(run_loop) = CFRunLoop::current() else {
        return;
    };
    let mask = BUTTONS
        .iter()
        .flatten()
        .fold(1u64 << Kind::MouseMoved.0, |m, k| m | (1u64 << k.0));
    // SAFETY: CoreFoundation exports this immutable mode. The callback has
    // no context pointer and only consults the worker's thread-local output.
    let mode = unsafe { kCFRunLoopDefaultMode };
    // Use one tap only. Some installations allow a session tap but
    // can't intercept at the earlier HID stage.
    let tap = [
        CGEventTapLocation::HIDEventTap,
        CGEventTapLocation::SessionEventTap,
    ]
    .into_iter()
    .find_map(|location| unsafe { quartz::Tap::on(&run_loop, mode, location, mask, Some(filter)) });
    output.timing.mouse_tap(tap.is_some());
    let Some(tap) = tap else { return };
    if !output.enable_native() {
        return;
    }
    let mut recovery = Recovery::default();
    // Dispatch continuously inside each slice. Check revocation even when
    // idle, without querying WindowServer for every high-rate mouse sample.
    while output.tick() {
        let result = CFRunLoop::run_in_mode(mode, 0.050, false);
        if result == CFRunLoopRunResult::Finished {
            break;
        }
        if let Some(reason) = DISABLED.take() {
            // Recheck the lease after the callback. Keep a single producer
            // and the same port so the panel never counts a second delta.
            if !recovery.retry(reason, output.mode(), Instant::now()) {
                break;
            }
            tap.enable();
        } else if result == CFRunLoopRunResult::Stopped {
            break;
        }
        if !tap.enabled() {
            break;
        }
    }
    drop(tap);
    output.disable_native();
}

// Indexed by kCGMouseEventButtonNumber. Extra buttons share the Other
// event types with the middle button but must pass through untouched.
const BUTTONS: [[Kind; 3]; 3] = [
    [
        Kind::LeftMouseDown,
        Kind::LeftMouseUp,
        Kind::LeftMouseDragged,
    ],
    [
        Kind::RightMouseDown,
        Kind::RightMouseUp,
        Kind::RightMouseDragged,
    ],
    [
        Kind::OtherMouseDown,
        Kind::OtherMouseUp,
        Kind::OtherMouseDragged,
    ],
];

#[derive(Debug, PartialEq)]
enum Input {
    Movement,
    Button(u8, bool),
}

fn classify(kind: Kind, button: i64) -> Option<Input> {
    if kind == Kind::MouseMoved {
        return Some(Input::Movement);
    }
    let &[down, up, drag] = BUTTONS.get(usize::try_from(button).ok()?)?;
    if kind == drag {
        Some(Input::Movement)
    } else if kind == down || kind == up {
        Some(Input::Button(1 << button, kind == down))
    } else {
        None
    }
}

fn interrupted(kind: Kind, timing: &Timing) {
    // A user disable wins even when multiple notifications arrive before
    // the run loop returns. Count each notification exactly once.
    if kind == Kind::TapDisabledByTimeout {
        timing.tap_timeout();
        if DISABLED.get().is_some() {
            return;
        }
    } else {
        timing.tap_disabled();
    }
    DISABLED.set(Some(kind));
}

unsafe extern "C-unwind" fn filter(
    _: CGEventTapProxy,
    kind: Kind,
    event: NonNull<CGEvent>,
    _: *mut c_void,
) -> *mut CGEvent {
    if matches!(
        kind,
        Kind::TapDisabledByTimeout | Kind::TapDisabledByUserInput
    ) {
        OUTPUT.with(|slot| {
            if let Some(output) = slot.get() {
                interrupted(kind, &output.timing);
            }
        });
        if let Some(run_loop) = CFRunLoop::current() {
            run_loop.stop();
        }
        return event.as_ptr();
    }
    // Don't consume any queued local clicks while the tap is suspended.
    if DISABLED.get().is_some() {
        return event.as_ptr();
    }
    // SAFETY: Quartz lends the event only for the duration of this callback.
    let borrowed = unsafe { event.as_ref() };
    let int = |field| CGEvent::integer_value_field(Some(borrowed), field);
    if int(Field::EventSourceUserData) == quartz::MARK {
        return event.as_ptr();
    }
    let consumed = OUTPUT.with(|slot| {
        let Some(output) = slot.get() else {
            return false;
        };
        match classify(kind, int(Field::MouseEventButtonNumber)) {
            Some(Input::Movement) => {
                // Quartz timestamps and CLOCK_UPTIME_RAW use time since boot
                // excluding sleep. Measure delivery, not time between gestures.
                let mut now = libc::timespec {
                    tv_sec: 0,
                    tv_nsec: 0,
                };
                // SAFETY: now is a writable timespec on the callback stack.
                if unsafe { libc::clock_gettime(libc::CLOCK_UPTIME_RAW, &mut now) } == 0 {
                    let ns = now.tv_sec as u64 * 1_000_000_000 + now.tv_nsec as u64;
                    output
                        .timing
                        .delivery(CGEvent::timestamp(Some(borrowed)), ns);
                }
                output.movement([
                    CGEvent::double_value_field(Some(borrowed), Field::MouseEventDeltaX),
                    CGEvent::double_value_field(Some(borrowed), Field::MouseEventDeltaY),
                ])
            }
            Some(Input::Button(bit, down)) => output.button(bit, down),
            None => false,
        }
    });
    if consumed {
        std::ptr::null_mut()
    } else {
        event.as_ptr()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn timeouts_cannot_override_user_disable_while_stopping() {
        let timing = Timing::default();
        interrupted(Kind::TapDisabledByTimeout, &timing);
        assert_eq!(DISABLED.take(), Some(Kind::TapDisabledByTimeout));
        interrupted(Kind::TapDisabledByTimeout, &timing);
        interrupted(Kind::TapDisabledByUserInput, &timing);
        interrupted(Kind::TapDisabledByTimeout, &timing);
        assert_eq!(DISABLED.take(), Some(Kind::TapDisabledByUserInput));
        let totals = timing.finish().unwrap();
        assert_eq!((totals.tap_timeouts, totals.tap_disabled), (3, 1));
    }

    #[test]
    fn retries_isolated_timeouts_but_bounds_a_burst() {
        let mut recovery = Recovery::default();
        let start = Instant::now();
        let mut timeout = |ms| {
            recovery.retry(
                Kind::TapDisabledByTimeout,
                Some(Mode::Native { idle: false }),
                start + Duration::from_millis(ms),
            )
        };
        assert!(timeout(0));
        assert!(timeout(80));
        assert!(timeout(2080));
        assert!(timeout(2160));
        assert!(!timeout(2240));
    }

    #[test]
    fn never_reenables_after_user_disable_revocation_or_panel_fallback() {
        let mut recovery = Recovery::default();
        let now = Instant::now();
        assert!(!recovery.retry(
            Kind::TapDisabledByUserInput,
            Some(Mode::Native { idle: true }),
            now
        ));
        assert!(!recovery.retry(Kind::TapDisabledByTimeout, None, now));
        assert!(!recovery.retry(Kind::TapDisabledByTimeout, Some(Mode::Panel), now));
    }

    #[test]
    fn forwards_motion_and_three_buttons_only() {
        assert_eq!(classify(Kind::MouseMoved, 0), Some(Input::Movement));
        for (number, [down, up, drag]) in BUTTONS.into_iter().enumerate() {
            let bit = 1 << number;
            let number = number as i64;
            assert_eq!(classify(down, number), Some(Input::Button(bit, true)));
            assert_eq!(classify(up, number), Some(Input::Button(bit, false)));
            assert_eq!(classify(drag, number), Some(Input::Movement));
        }
        for other in BUTTONS[2] {
            assert_eq!(classify(other, 3), None);
            assert_eq!(classify(other, -1), None);
        }
        assert_eq!(classify(Kind::KeyDown, 0), None);
        assert_eq!(classify(Kind::ScrollWheel, 0), None);
    }
}
