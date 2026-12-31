//! A private run loop keeps motion and button transitions in HID order even
//! while AppKit is coalescing events for a background window.
use super::{capture::Output, quartz};
use objc2_core_foundation::{CFRunLoop, CFRunLoopRunResult, kCFRunLoopDefaultMode};
use objc2_core_graphics::{
    CGEvent, CGEventField as Field, CGEventTapLocation, CGEventTapProxy, CGEventType as Kind,
};
use objc2_foundation::{NSQualityOfService, NSThread};
use std::{cell::OnceCell, ffi::c_void, ptr::NonNull, sync::Arc, thread};

// Each worker serves one crossing. Its tap never outlives this thread, and
// neither an AppKit object nor an unretained context crosses threads.
thread_local! {
    static OUTPUT: OnceCell<Arc<Output>> = const { OnceCell::new() };
}

pub(super) fn start(output: Arc<Output>) {
    // AppKit remains the fallback until the worker has a working tap.
    let _ = thread::Builder::new()
        .name("mouse-hid".into())
        .spawn(move || {
            objc2::rc::autoreleasepool(|_| {
                NSThread::currentThread().setQualityOfService(NSQualityOfService::UserInteractive);
            });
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
    let Some(tap) = tap else { return };
    if !output.enable_native() {
        return;
    }
    // Dispatch continuously inside each slice. Check revocation even when
    // idle, without querying WindowServer for every high-rate mouse sample.
    while output.tick() && tap.enabled() {
        if matches!(
            CFRunLoop::run_in_mode(mode, 0.050, false),
            CFRunLoopRunResult::Finished | CFRunLoopRunResult::Stopped
        ) {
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
        // Return to panel sampling instead of repeatedly enabling a refused tap.
        if let Some(run_loop) = CFRunLoop::current() {
            run_loop.stop();
        }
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
            Some(Input::Movement) => output.movement([
                CGEvent::double_value_field(Some(borrowed), Field::MouseEventDeltaX),
                CGEvent::double_value_field(Some(borrowed), Field::MouseEventDeltaY),
            ]),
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
