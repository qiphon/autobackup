// Only the active input panel uses HID motion. Both surfaces pass through
// ordinary scrolling and never subscribe to keyboard events.
use super::gesture::{Gesture, Phase, Swipe};
use super::mac_swipe::{Swipes, phase};
use objc2_app_kit::{NSEvent, NSEventPhase, NSEventType, NSTouchPhase};
use objc2_core_foundation::{
    CFMachPort, CFRetained, CFRunLoop, CFRunLoopSource, kCFRunLoopCommonModes,
};
use objc2_core_graphics::{
    CGEvent, CGEventField as Field, CGEventTapLocation as Location, CGEventTapOptions,
    CGEventTapPlacement, CGEventTapProxy, CGEventType,
};
use std::{cell::RefCell, ffi::c_void, ptr::NonNull};

// WindowServer gesture fields are undocumented. Restrict decoding and
// synthesis to known values, and never forward raw event data across the LAN.
const MARK: i64 = 0x4142_4753;
const HID_KIND: Field = Field(110);
const MAGNIFICATION: Field = Field(113);
const MOTION: Field = Field(123);
const PROGRESS: Field = Field(124);
const VELOCITY: Field = Field(129);
const PHASE: Field = Field(132);

#[link(name = "ApplicationServices", kind = "framework")]
unsafe extern "C" {
    fn AXIsProcessTrusted() -> bool;
}

// Checking access must not prompt on app launch or a remembered connection.
pub(super) fn access(request: bool) -> Result<&'static str, String> {
    use objc2_core_graphics::{
        CGPreflightListenEventAccess, CGRequestListenEventAccess, CGRequestPostEventAccess,
    };
    // SAFETY: AXIsProcessTrusted has no parameters and only queries TCC.
    let (status, pane) = if !unsafe { AXIsProcessTrusted() } {
        if request {
            CGRequestPostEventAccess();
        }
        ("accessibility", "Privacy_Accessibility")
    } else if !CGPreflightListenEventAccess() {
        if request {
            CGRequestListenEventAccess();
        }
        ("monitoring", "Privacy_ListenEvent")
    } else if Tap::at(Location::HIDEventTap, true).is_none() {
        // TCC may still list an older installation as permitted. Exercise
        // the same active tap used during a crossing and immediately drop it.
        ("tap", "Privacy_Accessibility")
    } else {
        return Ok("ready");
    };
    if request {
        let url = format!("x-apple.systempreferences:com.apple.preference.security?{pane}");
        std::process::Command::new("/usr/bin/open")
            .arg(url)
            .status()
            .ok()
            .filter(|s| s.success())
            .ok_or("无法打开系统设置")?;
    }
    Ok(status)
}

pub(super) struct Tap {
    hid: bool,
    port: CFRetained<CFMachPort>,
    source: CFRetained<CFRunLoopSource>,
}

impl Tap {
    pub fn install(panel: bool) -> Vec<Self> {
        // Some drivers deliver gestures directly to the session. Events
        // consumed by the HID tap never reach the second tap.
        [Location::HIDEventTap, Location::SessionEventTap]
            .into_iter()
            .filter_map(|location| Self::at(location, panel))
            .collect()
    }

    fn at(location: Location, panel: bool) -> Option<Self> {
        let run_loop = CFRunLoop::main()?;
        // Include a public pointer event in the mask alongside the private
        // gesture types, as in TwinDesk. AppKit still owns ordinary scrolls.
        let mut mask = [18, 19, 20, 29, 30, 31, 32]
            .into_iter()
            .fold(1u64 << CGEventType::ScrollWheel.0, |m, event| {
                m | (1u64 << event)
            });
        if panel && location == Location::HIDEventTap {
            for kind in MOTION_EVENTS {
                mask |= 1u64 << kind.0;
            }
        }
        let port = {
            // SAFETY: The static callback uses no context pointer. Its only
            // run loop source is installed on the main thread below.
            unsafe {
                CGEvent::tap_create(
                    location,
                    CGEventTapPlacement::HeadInsertEventTap,
                    CGEventTapOptions::Default,
                    mask,
                    Some(filter),
                    std::ptr::null_mut(),
                )
            }
        }?;
        let source = CFMachPort::new_run_loop_source(None, Some(&port), 0)?;
        // SAFETY: CoreFoundation exports the immutable common-modes constant.
        run_loop.add_source(Some(&source), unsafe { kCFRunLoopCommonModes });
        let tap = Self {
            hid: location == Location::HIDEventTap,
            port,
            source,
        };
        tap.enable();
        CGEvent::tap_is_enabled(&tap.port).then_some(tap)
    }

    // Recover a disabled tap even if its timeout notification was missed.
    // Replace an invalid port once. Never keep requesting a refused tap.
    pub fn refresh(taps: &mut Vec<Self>) -> bool {
        taps.retain_mut(|tap| {
            if !tap.port.is_valid() {
                let location = if tap.hid {
                    Location::HIDEventTap
                } else {
                    Location::SessionEventTap
                };
                let Some(replacement) = Self::at(location, true) else {
                    return false;
                };
                *tap = replacement;
            } else if !CGEvent::tap_is_enabled(&tap.port) {
                tap.enable();
            }
            true
        });
        taps.iter().any(Self::intercepts_system)
    }

    pub fn intercepts_system(&self) -> bool {
        self.hid && self.port.is_valid() && CGEvent::tap_is_enabled(&self.port)
    }

    pub fn enable(&self) {
        CGEvent::tap_enable(&self.port, true);
    }
}

impl Drop for Tap {
    fn drop(&mut self) {
        CGEvent::tap_enable(&self.port, false);
        self.source.invalidate();
        self.port.invalidate();
    }
}

// The edge window is a separate WebKit surface. Forward completed swipes
// here, leaving scrolling and other webview events to the window.
struct Edge {
    owner: usize,
    taps: Vec<Tap>,
    swipes: Swipes,
    send: Box<dyn Fn(Swipe)>,
}

thread_local! {
    static EDGE: RefCell<Option<Edge>> = const { RefCell::new(None) };
}

pub(super) fn start_edge(owner: usize, send: impl Fn(Swipe) + 'static) {
    let taps = Tap::install(false);
    EDGE.set(Some(Edge {
        owner,
        taps,
        swipes: Swipes::default(),
        send: Box::new(send),
    }));
}

pub(crate) fn stop_edge(owner: usize) {
    EDGE.with_borrow_mut(|slot| {
        slot.take_if(|edge| edge.owner == owner);
    });
}

fn capture_edge(event: &CGEvent) -> bool {
    let int = |field| CGEvent::integer_value_field(Some(event), field);
    let control = dock_control(event);
    let companion = (matches!(int(HID_KIND), 61 | 62) && int(Field(117)) == 23)
        || (CGEvent::r#type(Some(event)).0 == 29 && int(Field(41)) == 33231);
    let touch = plain_touch(event);
    if !control && !companion && !touch {
        return false;
    }
    EDGE.with(|slot| {
        let Ok(mut slot) = slot.try_borrow_mut() else {
            return false;
        };
        let Some(edge) = slot.as_mut() else {
            return false;
        };
        let Some(mtm) = objc2::MainThreadMarker::new() else {
            return false;
        };
        // Compare identities only. Never dereference a saved window pointer.
        let app = objc2_app_kit::NSApplication::sharedApplication(mtm);
        if !app
            .keyWindow()
            .is_some_and(|key| objc2::rc::Retained::as_ptr(&key) as usize == edge.owner)
        {
            return false;
        }
        let action = if control {
            decode(event, &mut edge.swipes).and_then(Gesture::dock_action)
        } else if touch {
            let Some(ns) = NSEvent::eventWithCGEvent(event) else {
                return false;
            };
            if ns.r#type() != NSEventType::Gesture || ns.allTouches().is_empty() {
                return false;
            }
            match local(&ns, &mut edge.swipes) {
                Some(Gesture::Swipe { action }) => Some(action),
                _ => None,
            }
        } else {
            None
        };
        if let Some(action) = action {
            (edge.send)(action);
        }
        true
    })
}

const MOTION_EVENTS: [CGEventType; 4] = [
    CGEventType::MouseMoved,
    CGEventType::LeftMouseDragged,
    CGEventType::RightMouseDragged,
    CGEventType::OtherMouseDragged,
];

unsafe extern "C-unwind" fn filter(
    _: CGEventTapProxy,
    kind: CGEventType,
    event: NonNull<CGEvent>,
    _: *mut c_void,
) -> *mut CGEvent {
    if matches!(
        kind,
        CGEventType::TapDisabledByTimeout | CGEventType::TapDisabledByUserInput
    ) {
        super::mac::restore_tap();
        EDGE.with(|slot| {
            if let Ok(mut slot) = slot.try_borrow_mut()
                && let Some(edge) = slot.as_mut()
            {
                edge.swipes.reset();
                for tap in &edge.taps {
                    tap.enable();
                }
            }
        });
        return event.as_ptr();
    }
    if kind == CGEventType::ScrollWheel {
        return event.as_ptr();
    }
    // SAFETY: Quartz lends the event only for this callback. Pass it back
    // unchanged, or consume it without retaining or releasing it.
    let borrowed = unsafe { event.as_ref() };
    if CGEvent::integer_value_field(Some(borrowed), Field::EventSourceUserData) == MARK {
        return event.as_ptr();
    }
    let consumed = if MOTION_EVENTS.contains(&kind) {
        super::mac::capture_motion(
            [
                CGEvent::double_value_field(Some(borrowed), Field::MouseEventDeltaX),
                CGEvent::double_value_field(Some(borrowed), Field::MouseEventDeltaY),
            ],
            CGEvent::location(Some(borrowed)),
        )
    } else {
        super::mac::capture_gesture(borrowed) || capture_edge(borrowed)
    };
    if consumed {
        std::ptr::null_mut()
    } else {
        event.as_ptr()
    }
}

pub(super) fn local(event: &NSEvent, swipes: &mut Swipes) -> Option<Gesture> {
    if event.r#type() == NSEventType::Gesture {
        let touches = event.touchesMatchingPhase_inView(NSTouchPhase::Any, None);
        if touches.is_empty() {
            // A Dock marker with no contacts is not a finger lift.
            return None;
        }
        let mut active = Vec::with_capacity(4);
        let mut cancelled = false;
        for t in touches.iter() {
            cancelled |= t.phase().contains(NSTouchPhase::Cancelled);
            if t.phase().intersects(NSTouchPhase::Touching) && !t.isResting() {
                let pos = t.normalizedPosition();
                // SAFETY: NSTouch.identity conforms to NSObjectProtocol. Copies
                // may have different addresses but have the same hash. Reject
                // collisions within a frame, never send identities or positions.
                let id: usize = unsafe { objc2::msg_send![&*t.identity(), hash] };
                active.push((id, pos.x, pos.y));
            }
        }
        return swipes.touches(&active, cancelled);
    }
    if matches!(
        event.r#type(),
        NSEventType::Magnify | NSEventType::SmartMagnify | NSEventType::Rotate
    ) {
        swipes.cancel_contacts();
    }
    match event.r#type() {
        NSEventType::Magnify => {
            let p = event.phase();
            let phase = if p.contains(NSEventPhase::Cancelled) {
                Phase::Cancel
            } else if p.contains(NSEventPhase::Ended) {
                Phase::End
            } else if p.contains(NSEventPhase::Began) {
                Phase::Begin
            } else {
                Phase::Change
            };
            Some(Gesture::Zoom {
                phase,
                delta: event.magnification(),
            })
        }
        NSEventType::SmartMagnify => Some(Gesture::SmartZoom),
        NSEventType::Swipe => {
            let mut cancelled = event.phase().contains(NSEventPhase::Cancelled);
            let mut fingers = 0;
            for touch in event.allTouches().iter() {
                cancelled |= touch.phase().contains(NSTouchPhase::Cancelled);
                if !touch.isResting() {
                    fingers += 1;
                }
            }
            swipes.appkit(fingers, event.deltaX(), event.deltaY(), cancelled)
        }
        _ => None,
    }
}

fn dock_control(event: &CGEvent) -> bool {
    CGEvent::integer_value_field(Some(event), HID_KIND) == 23
        || CGEvent::r#type(Some(event)).0 == 30
}

fn plain_touch(event: &CGEvent) -> bool {
    CGEvent::r#type(Some(event)).0 == 29
        && matches!(CGEvent::integer_value_field(Some(event), HID_KIND), 0 | 11)
        && CGEvent::integer_value_field(Some(event), Field(41)) != 33231
}

// Swallow all system gestures and their series markers during a crossing.
// For a plain, unclassified touch, the CGEvent copy may not contain NSTouch
// objects yet. Let AppKit attach them and deliver it to the key panel instead.
pub(super) fn capture_panel(
    event: &CGEvent,
    swipes: &mut Swipes,
    events: &mut super::stream::Events,
) -> bool {
    let gesture = if dock_control(event) {
        decode(event, swipes)
    } else {
        let pending = plain_touch(event);
        let Some(ns) = NSEvent::eventWithCGEvent(event) else {
            return !pending;
        };
        if pending && ns.r#type() == NSEventType::Gesture && ns.allTouches().is_empty() {
            return false;
        }
        local(&ns, swipes)
    };
    if let Some(gesture) = gesture {
        events.gesture(gesture);
    }
    true
}

fn decode(event: &CGEvent, swipes: &mut Swipes) -> Option<Gesture> {
    let int = |field| CGEvent::integer_value_field(Some(event), field);
    let double = |field| CGEvent::double_value_field(Some(event), field);
    // Some drivers expose motion as a double or float bits; some omit
    // it on lift. Resolve these representations only for known Dock axes.
    let motion = [MOTION, Field(165)]
        .into_iter()
        .find_map(|field| {
            let value = int(field);
            [
                value as f64,
                double(field),
                f64::from(f32::from_bits(value as u32)),
            ]
            .into_iter()
            .find(|n| (1.0..=4.0).contains(n) && n.fract() == 0.)
            .map(|n| n as u8)
        })
        .unwrap_or(0);
    let mut progress = double(PROGRESS);
    if progress == 0. {
        progress = f64::from(f32::from_bits(int(Field(135)) as u32));
    }
    swipes.dock(
        phase(int(PHASE), int(Field(134))),
        motion,
        progress,
        double(VELOCITY),
        modern_dock(),
    )
}

fn tagged(kind: u32) -> Option<CFRetained<CGEvent>> {
    let e = CGEvent::new(None)?;
    CGEvent::set_integer_value_field(Some(&e), Field(55), i64::from(kind));
    CGEvent::set_integer_value_field(Some(&e), Field::EventSourceUserData, MARK);
    Some(e)
}

fn bits(phase: Phase) -> i64 {
    match phase {
        Phase::Begin => 1,
        Phase::Change => 2,
        Phase::End => 4,
        Phase::Cancel => 8,
    }
}

// macOS 27 switched Dock to HID-backed swipes. The old CGEvent pair
// silently does nothing there. Keep native pinch and older Dock animations.
fn modern_dock() -> bool {
    static MODERN: std::sync::LazyLock<bool> = std::sync::LazyLock::new(|| {
        objc2_foundation::NSProcessInfo::processInfo()
            .operatingSystemVersion()
            .majorVersion
            >= 27
    });
    *MODERN
}

pub(super) fn post(gesture: Gesture) -> bool {
    if matches!(gesture, Gesture::Dock { .. }) && modern_dock() {
        return false;
    }
    emit(gesture, |event| {
        CGEvent::post(Location::SessionEventTap, Some(event))
    });
    true
}

fn emit(gesture: Gesture, mut send: impl FnMut(&CGEvent)) {
    let Some(event) = tagged(29) else { return };
    match gesture {
        Gesture::Zoom { phase, delta } => {
            CGEvent::set_integer_value_field(Some(&event), HID_KIND, 8);
            CGEvent::set_integer_value_field(Some(&event), PHASE, bits(phase));
            CGEvent::set_double_value_field(Some(&event), MAGNIFICATION, delta);
        }
        Gesture::Dock {
            phase,
            motion,
            progress,
            velocity,
        } => {
            // A Dock update is a control record followed by a gesture marker.
            let Some(control) = tagged(30) else { return };
            for e in [&*control, &*event] {
                CGEvent::set_integer_value_field(Some(e), Field(41), 33231);
            }
            for (field, value) in [
                (HID_KIND, 23),
                (PHASE, bits(phase)),
                (Field(134), bits(phase)),
                (Field(135), i64::from((progress as f32).to_bits())),
            ] {
                CGEvent::set_integer_value_field(Some(&control), field, value);
            }
            CGEvent::set_double_value_field(Some(&control), PROGRESS, progress);
            // Companion fields encode the integer motion as float bits.
            for field in [Field(119), Field(139)] {
                CGEvent::set_double_value_field(
                    Some(&control),
                    field,
                    f64::from(f32::from_bits(u32::from(motion))),
                );
            }
            for field in [MOTION, Field(165)] {
                CGEvent::set_double_value_field(Some(&control), field, f64::from(motion));
            }
            if matches!(phase, Phase::End | Phase::Cancel) {
                for field in [VELOCITY, Field(130)] {
                    CGEvent::set_double_value_field(Some(&control), field, velocity);
                }
            }
            send(&control);
        }
        _ => return,
    }
    send(&event);
}

pub(super) fn scroll([x, y]: [i16; 2]) -> bool {
    let delta = |n: i16| -i32::from(n.clamp(-320, 320));
    let Some(event) = CGEvent::new_scroll_wheel_event2(
        None,
        objc2_core_graphics::CGScrollEventUnit::Pixel,
        2,
        delta(y),
        delta(x),
        0,
    ) else {
        return false;
    };
    CGEvent::set_integer_value_field(Some(&event), Field::EventSourceUserData, MARK);
    CGEvent::post(Location::SessionEventTap, Some(&event));
    true
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dock_control_and_marker_are_tagged_and_round_trip_without_posting() {
        let mut dock = Swipes::default();
        for phase in [
            Phase::Begin,
            Phase::Change,
            Phase::End,
            Phase::Begin,
            Phase::Cancel,
        ] {
            let gesture = Gesture::Dock {
                phase,
                motion: 2,
                progress: -0.5,
                velocity: 0.,
            };
            let mut types = vec![];
            emit(gesture, |event| {
                let field = |key| CGEvent::integer_value_field(Some(event), key);
                assert_eq!(field(Field::EventSourceUserData), MARK);
                types.push(field(Field(55)));
                if field(HID_KIND) == 23 {
                    let expected =
                        super::super::gesture::dock_frame(phase, 2, -0.5, 0., modern_dock());
                    assert_eq!(decode(event, &mut dock), Some(expected));
                }
            });
            assert_eq!(types, [30, 29]);
        }
    }

    #[test]
    fn standalone_control_without_hid_subtype_uses_alternate_fields_once() {
        let mut swipes = Swipes::default();
        let mut events = super::super::stream::Events::default();
        let event = tagged(30).unwrap();
        CGEvent::set_type(Some(&event), CGEventType(30));
        for (field, value) in [
            (Field(165), 1),
            (Field(134), 4),
            (Field(135), i64::from(0.5f32.to_bits())),
        ] {
            CGEvent::set_integer_value_field(Some(&event), field, value);
        }
        assert!(dock_control(&event));
        for _ in 0..2 {
            assert!(capture_panel(&event, &mut swipes, &mut events));
        }
        assert_eq!(events.gestures.len(), 1);
        assert_eq!(events.gestures[0].dock_action(), Some(Swipe::SpaceRight));
    }

    #[test]
    fn magnify_uses_hid_phase_bits_and_incremental_delta() {
        let mut phases = vec![];
        for phase in [Phase::Begin, Phase::Change, Phase::End, Phase::Cancel] {
            emit(
                Gesture::Zoom {
                    phase,
                    delta: 0.125,
                },
                |event| {
                    phases.push(CGEvent::integer_value_field(Some(event), PHASE));
                    assert_eq!(CGEvent::integer_value_field(Some(event), HID_KIND), 8);
                    assert_eq!(
                        CGEvent::double_value_field(Some(event), MAGNIFICATION),
                        0.125
                    );
                },
            );
        }
        assert_eq!(phases, [1, 2, 4, 8]);
    }
}
