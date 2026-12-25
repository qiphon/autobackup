// The main WKWebView cannot receive clicks, scroll or IME events when it is
// miniaturized. Use a session-scoped nonactivating panel on the source screen.
// No global event monitor: only the panel's own events are eligible.
use super::stream::{Events, Feed, PERIOD, Stream};
use objc2::runtime::{NSObjectProtocol, ProtocolObject};
use objc2::{DefinedClass, MainThreadMarker, MainThreadOnly, define_class, msg_send, rc::Retained};
use objc2_app_kit::{
    NSBackingStoreType, NSColor, NSCursor, NSEvent, NSEventModifierFlags as Flags,
    NSEventType as Kind, NSFloatingWindowLevel, NSPanel, NSScreen, NSTextInputClient, NSTextView,
    NSWindowCollectionBehavior as Behavior, NSWindowStyleMask,
};
use objc2_foundation::{
    NSActivityOptions, NSArray, NSPoint, NSProcessInfo, NSRect, NSRunLoop, NSRunLoopCommonModes,
    NSSize, NSTimer, ns_string,
};
use std::{
    cell::{Cell, RefCell},
    sync::Arc,
    time::Instant,
};

#[link(name = "CoreGraphics", kind = "framework")]
unsafe extern "C" {
    fn CGWarpMouseCursorPosition(point: NSPoint) -> i32;
}

#[derive(Default)]
struct State {
    field: Option<Retained<NSTextView>>,
    buttons: Cell<u8>,
    overflow: Cell<bool>,
    events: RefCell<Events>,
}

define_class!(
    // SAFETY: NSPanel is subclassable, all state and callbacks are main-thread only.
    #[unsafe(super(NSPanel))]
    #[thread_kind = MainThreadOnly]
    #[name = "AutoBackupCrossScreenPanel"]
    #[ivars = State]
    struct InputPanel;

    impl InputPanel {
        #[unsafe(method(canBecomeKeyWindow))]
        fn can_become_key(&self) -> bool { true }

        #[unsafe(method(canBecomeMainWindow))]
        fn can_become_main(&self) -> bool { false }

        #[unsafe(method(samplePointer:))]
        fn sample_pointer(&self, timer: &NSTimer) {
            ACTIVE.with(|slot| {
                // A nested AppKit run loop or a timer from a previous crossing
                // must never borrow or sample a different session's panel.
                let Ok(mut slot) = slot.try_borrow_mut() else { return };
                let Some(s) = slot.as_mut() else { return };
                if !std::ptr::eq(self, &*s.panel) { return; }
                let sample = s.poll();
                let Some(sampler) = &mut s.sampler else { return };
                if !sampler.publish(sample) {
                    timer.invalidate();
                }
            });
        }

        #[unsafe(method(sendEvent:))]
        fn send_event(&self, event: &NSEvent) {
            let state = self.ivars();
            let kind = event.r#type();
            if self.isKeyWindow() {
                match kind {
                    Kind::KeyDown => {
                        if event.keyCode() == 53 {
                            state.events.borrow_mut().stopped = true;
                            self.orderOut(None);
                        } else if let Some(field) = &state.field {
                            state.key(event, field);
                        }
                        return;
                    }
                    Kind::LeftMouseDown | Kind::RightMouseDown | Kind::OtherMouseDown |
                    Kind::LeftMouseUp | Kind::RightMouseUp | Kind::OtherMouseUp => {
                        let bit = match event.buttonNumber() { 0 => 1, 1 => 2, 2 => 4, _ => return };
                        let held = state.buttons.get();
                        let down = matches!(kind, Kind::LeftMouseDown | Kind::RightMouseDown | Kind::OtherMouseDown);
                        let next = if down {held | bit} else {held & !bit};
                        let mut events = state.events.borrow_mut();
                        if events.changes.len() >= 32 { state.overflow.set(true); return; }
                        state.buttons.set(next);
                        events.changes.push(next);
                        return;
                    }
                    Kind::ScrollWheel => {
                        let unit = if event.hasPreciseScrollingDeltas() { 40. } else { 1. };
                        let mut events = state.events.borrow_mut();
                        events.wheel -= event.scrollingDeltaY() / unit;
                        events.horizontal -= event.scrollingDeltaX() / unit;
                        return;
                    }
                    _ => {}
                }
            }
            // SAFETY: preserve the superclass handler for other AppKit events.
            unsafe { let _: () = msg_send![super(self), sendEvent: event]; }
        }
    }
);

impl State {
    fn key(&self, event: &NSEvent, field: &NSTextView) {
        let flags = event.modifierFlags();
        let shortcut = flags.intersects(Flags::Control | Flags::Command | Flags::Option);
        let named = match event.keyCode() {
            36 | 76 => "Enter",
            48 => "Tab",
            51 => "Backspace",
            117 => "Delete",
            123 => "ArrowLeft",
            124 => "ArrowRight",
            125 => "ArrowDown",
            126 => "ArrowUp",
            115 => "Home",
            119 => "End",
            116 => "PageUp",
            121 => "PageDown",
            122 => "F1",
            120 => "F2",
            99 => "F3",
            118 => "F4",
            96 => "F5",
            97 => "F6",
            98 => "F7",
            100 => "F8",
            101 => "F9",
            109 => "F10",
            103 => "F11",
            111 => "F12",
            _ => "",
        };
        let emit = |key: String, physical: bool| {
            let mut events = self.events.borrow_mut();
            if events.strokes.len() >= 128 {
                self.overflow.set(true);
                return;
            }
            events.strokes.push(super::input::Stroke {
                key,
                physical,
                primary: physical && flags.contains(Flags::Command),
                shift: physical && flags.contains(Flags::Shift),
                alt: physical && flags.contains(Flags::Option),
                ctrl: physical && flags.contains(Flags::Control),
            });
        };
        let marked = field.hasMarkedText();
        if !marked && !named.is_empty() {
            emit(named.into(), true);
        } else if !marked && shortcut {
            if let Some(s) = event.charactersIgnoringModifiers() {
                let s = s.to_string();
                if s.chars().count() == 1 && !s.contains(char::is_control) {
                    emit(s, true);
                }
            }
        } else {
            // Let AppKit compose text. Never send marked (uncommitted) letters.
            field.interpretKeyEvents(&NSArray::from_slice(&[event]));
            if !field.hasMarkedText() {
                let text = field.string().to_string();
                field.setString(ns_string!(""));
                for ch in text.chars().filter(|c| !c.is_control()) {
                    emit(ch.to_string(), !marked && text.len() == 1);
                }
            }
        }
    }
}

struct Sampler {
    timer: Retained<NSTimer>,
    activity: Retained<ProtocolObject<dyn NSObjectProtocol>>,
    feed: Arc<Feed>,
    stream: Stream,
    last: Instant,
}

impl Sampler {
    fn publish(&mut self, sample: Result<(f64, f64, Events), String>) -> bool {
        if matches!(&sample, Ok((_, _, events)) if events.stopped) {
            self.feed.close(Ok(()));
            return false;
        }
        match sample
            .and_then(|(dx, dy, events)| self.stream.update(dx, dy, events, self.last.elapsed()))
        {
            Ok(Some(packet)) => {
                self.last = Instant::now();
                self.feed.push(packet, self.stream.return_point())
            }
            Ok(None) => true,
            Err(error) => {
                self.feed.close(Err(error));
                false
            }
        }
    }
}

impl Drop for Sampler {
    fn drop(&mut self) {
        self.timer.invalidate();
        self.feed.close(Ok(()));
        // SAFETY: This is the original activity token and its only end call.
        unsafe { NSProcessInfo::processInfo().endActivity(&self.activity) };
    }
}

pub(super) fn attach(id: u32, stream: Stream, feed: Arc<Feed>) -> Result<(), String> {
    ACTIVE.with_borrow_mut(|slot| {
        let s = slot
            .as_mut()
            .filter(|s| s.id == id && s.sampler.is_none())
            .ok_or("跨屏控制会话已结束或正在使用。")?;
        // SAFETY: InputPanel implements samplePointer: with a single NSTimer
        // argument. Creation, callback and invalidation all run on AppKit.
        let timer = unsafe {
            NSTimer::timerWithTimeInterval_target_selector_userInfo_repeats(
                PERIOD.as_secs_f64(),
                &s.panel,
                objc2::sel!(samplePointer:),
                None,
                true,
            )
        };
        timer.setTolerance(0.);
        let activity = NSProcessInfo::processInfo().beginActivityWithOptions_reason(
            NSActivityOptions::UserInitiatedAllowingIdleSystemSleep
                | NSActivityOptions::LatencyCritical,
            ns_string!("AutoBackup cross-screen pointer control"),
        );
        // SAFETY: Install on the current (main) run loop, including tracking modes.
        unsafe { NSRunLoop::mainRunLoop().addTimer_forMode(&timer, NSRunLoopCommonModes) };
        s.sampler = Some(Sampler {
            timer,
            activity,
            feed,
            stream,
            last: Instant::now(),
        });
        Ok(())
    })
}

struct Session {
    id: u32,
    panel: Retained<InputPanel>,
    sampler: Option<Sampler>,
    renewed: Instant,
    scale: f64,
    primary_height: f64,
    center: NSPoint,
    motion: super::Capture,
    landing_attempts: u8,
}

thread_local! {
    static ACTIVE: RefCell<Option<Session>> = const { RefCell::new(None) };
    static NEXT: Cell<u32> = const { Cell::new(0) };
}

fn warp(point: NSPoint) -> Result<(), String> {
    // SAFETY: Quartz takes screen coordinates in global logical points.
    if unsafe { CGWarpMouseCursorPosition(point) } == 0 {
        Ok(())
    } else {
        Err(super::POSITION_ERROR.into())
    }
}

impl Drop for Session {
    fn drop(&mut self) {
        self.sampler.take();
        self.panel.orderOut(None);
        NSCursor::unhide();
    }
}

pub(super) fn start(mtm: MainThreadMarker, keyboard: bool) -> Result<u32, String> {
    ACTIVE.with_borrow_mut(|slot| slot.take());
    let screens = NSScreen::screens(mtm);
    let primary = screens.firstObject().ok_or("没有主屏幕")?;
    let primary_height = primary.frame().size.height;
    let scale = primary.backingScaleFactor();
    let mouse = NSEvent::mouseLocation();
    let screen = screens
        .iter()
        .find(|s| {
            let frame = s.frame();
            (mouse.x - frame.mid().x).abs() <= frame.size.width / 2.
                && (mouse.y - frame.mid().y).abs() <= frame.size.height / 2.
        })
        .unwrap_or(primary);
    let frame = screen.visibleFrame();
    let center = frame.mid();
    let size = NSSize::new(frame.size.width.min(700.), frame.size.height.min(500.));
    let rect = NSRect::new(
        NSPoint::new(center.x - size.width / 2., center.y - size.height / 2.),
        size,
    );
    let field = keyboard.then(|| {
        let view =
            NSTextView::initWithFrame(NSTextView::alloc(mtm), NSRect::new(NSPoint::ZERO, size));
        view.setDrawsBackground(false);
        view.setTextColor(Some(&NSColor::clearColor()));
        view.setInsertionPointColor(Some(&NSColor::clearColor()));
        view.setRichText(false);
        view.setAllowsUndo(false);
        view
    });
    let allocated = InputPanel::alloc(mtm).set_ivars(State {
        field,
        ..Default::default()
    });
    // SAFETY: NSPanel's designated initializer with a valid rect, on the main thread.
    let panel: Retained<InputPanel> = unsafe {
        msg_send![super(allocated),
        initWithContentRect: rect, styleMask: NSWindowStyleMask::NonactivatingPanel,
        backing: NSBackingStoreType::Buffered, defer: false]
    };
    panel.setHasShadow(false);
    panel.setBecomesKeyOnlyIfNeeded(false);
    panel.setOpaque(false);
    // A completely clear pixel is click-through on macOS.
    panel.setBackgroundColor(Some(&NSColor::colorWithWhite_alpha(0., 1. / 255.)));
    panel.setExcludedFromWindowsMenu(true);
    panel.setHidesOnDeactivate(false);
    panel.setLevel(NSFloatingWindowLevel);
    panel.setCollectionBehavior(
        Behavior::MoveToActiveSpace | Behavior::FullScreenAuxiliary | Behavior::Transient,
    );
    if let Some(field) = &panel.ivars().field {
        panel.setContentView(Some(field));
        panel.makeFirstResponder(Some(field));
    }
    panel.makeKeyAndOrderFront(None);
    NSCursor::hide();
    let id = NEXT.with(|n| {
        n.set(n.get().wrapping_add(1).max(1));
        n.get()
    });
    let motion = super::Capture::new(
        [rect.origin.x.round() as i32, rect.origin.y.round() as i32],
        [(size.width / 2.) as i32, (size.height / 2.) as i32],
        1.,
    );
    let mut session = Session {
        id,
        panel,
        sampler: None,
        renewed: Instant::now(),
        scale,
        primary_height,
        center,
        motion,
        landing_attempts: 0,
    };
    session.recenter()?;
    ACTIVE.with_borrow_mut(|slot| *slot = Some(session));
    Ok(id)
}

impl Session {
    fn recenter(&mut self) -> Result<(), String> {
        warp(NSPoint::new(
            self.center.x,
            self.primary_height - self.center.y,
        ))?;
        // A queued Quartz warp may still read back the old edge. Never count
        // that jump as a physical movement back to the original screen.
        let p = NSEvent::mouseLocation();
        self.motion.land([p.x, p.y]);
        self.landing_attempts = 0;
        Ok(())
    }
}

// Only the owner in the webview may renew the session. The native input
// loop must never keep its own authorization alive after a crash or reload.
pub(super) fn renew(id: u32) -> bool {
    ACTIVE.with_borrow_mut(|slot| {
        let Some(s) = slot.as_mut().filter(|s| s.id == id) else {
            return false;
        };
        if s.renewed.elapsed() > super::LEASE {
            return false;
        }
        s.renewed = Instant::now();
        true
    })
}

impl Session {
    fn poll(&mut self) -> Result<(f64, f64, Events), String> {
        if self.renewed.elapsed() > super::LEASE {
            return Err("跨屏控制会话已超时。".into());
        }
        let (mut x, mut y) = (0., 0.);
        let state = self.panel.ivars();
        let events = state.events.take();
        if !events.stopped {
            if !self.panel.isKeyWindow() {
                return Err("跨屏控制已失去焦点。".into());
            }
            if state.overflow.get() {
                return Err("输入积压，已停止控制。".into());
            }
            let p = NSEvent::mouseLocation();
            if let Some(([dx, dy], recenter)) = self.motion.sample([p.x, p.y]) {
                x = dx * self.scale;
                y = -dy * self.scale;
                if recenter {
                    self.recenter()?;
                }
            } else if !self.motion.land([p.x, p.y]) {
                self.landing_attempts += 1;
                if self.landing_attempts >= 8 {
                    return Err(super::POSITION_ERROR.into());
                }
            }
        }
        Ok((x, y, events))
    }
}

pub(super) fn finish(id: u32, target: Option<[f64; 2]>) -> Result<(), String> {
    let Some(session) = ACTIVE.with_borrow_mut(|slot| slot.take_if(|s| s.id == id)) else {
        return Ok(());
    };
    if let Some([x, y]) = target {
        warp(NSPoint::new(x / session.scale, y / session.scale))?;
    }
    Ok(())
}

pub(super) fn expire(id: u32) -> bool {
    ACTIVE.with_borrow_mut(|slot| {
        if let Some(s) = slot.as_ref().filter(|s| s.id == id) {
            if s.renewed.elapsed() <= super::LEASE {
                return false;
            }
            slot.take();
        }
        true
    })
}
