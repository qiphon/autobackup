/**
 * @Description 非激活面板负责跨屏授权、键盘和手势，鼠标优先由独立线程采集。
 * @FilePath src-tauri/src/pointer/mac.rs
 */
use super::gesture::{Gesture, Swipe};
use super::stream::{Events, PERIOD, Stream};
use super::{
    capture::{Mode, Output},
    mac_hid,
    panel_motion::PanelMotion,
    quartz,
};
use objc2::runtime::{NSObjectProtocol, ProtocolObject};
use objc2::{DefinedClass, MainThreadMarker, MainThreadOnly, define_class, msg_send, rc::Retained};
use objc2_app_kit::{
    NSBackingStoreType, NSColor, NSCursor, NSEvent, NSEventModifierFlags as Flags,
    NSEventType as Kind, NSF14FunctionKey, NSFloatingWindowLevel, NSPanel, NSRunningApplication,
    NSScreen, NSScrollLockFunctionKey, NSTextInputClient, NSTextView,
    NSWindowCollectionBehavior as Behavior, NSWindowStyleMask, NSWorkspace,
};
use objc2_core_graphics::{
    CGAssociateMouseAndMouseCursorPosition, CGError, CGWarpMouseCursorPosition,
};
use objc2_foundation::{
    NSActivityOptions, NSArray, NSDate, NSPoint, NSProcessInfo, NSRect, NSRunLoop,
    NSRunLoopCommonModes, NSTimer, ns_string,
};
use std::{
    cell::{Cell, OnceCell, RefCell},
    sync::Arc,
    time::{Duration, Instant},
};

#[derive(Default)]
struct State {
    field: Option<Retained<NSTextView>>,
    output: OnceCell<Arc<Output>>,
    overflow: Cell<bool>,
    events: RefCell<Events>,
    swipes: RefCell<super::mac_swipe::Swipes>,
}

fn return_lock_key(event: &NSEvent) -> bool {
    // PC Scroll Lock typically arrives as the Mac F14 key (kVK_F14).
    event.keyCode() == 107
        || (event.modifierFlags().contains(Flags::Function)
            && event.charactersIgnoringModifiers().is_some_and(|text| {
                text.length() == 1
                    && [NSF14FunctionKey, NSScrollLockFunctionKey]
                        .contains(&u32::from(text.characterAtIndex(0)))
            }))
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

        #[unsafe(method(resignKeyWindow))]
        fn resign_key_window(&self) {
            // Losing focus of the input panel revokes the worker immediately.
            // The visibility and activation of the main WebView are irrelevant.
            if let Some(output) = self.ivars().output.get() {
                output.stop(Err("跨屏控制已失去焦点。".into()));
            }
            // SAFETY: forward this NSWindow lifecycle event to NSPanel.
            unsafe { let _: () = msg_send![super(self), resignKeyWindow]; }
        }

        #[unsafe(method(samplePointer:))]
        fn sample_pointer(&self, _timer: &NSTimer) {
            self.sample(None);
        }

        #[unsafe(method(sendEvent:))]
        fn send_event(&self, event: &NSEvent) {
            let state = self.ivars();
            let kind = event.r#type();
            if self.isKeyWindow() {
                match kind {
                    Kind::MouseMoved | Kind::LeftMouseDragged | Kind::RightMouseDragged |
                    Kind::OtherMouseDragged => {
                        self.sample(Some(event));
                        return;
                    }
                    Kind::KeyDown | Kind::KeyUp if return_lock_key(event) => {
                        if kind == Kind::KeyDown && !event.isARepeat()
                            && let Some(output) = state.output.get()
                        {
                            output.toggle_return_lock();
                        }
                        return;
                    }
                    Kind::KeyDown => {
                        if event.keyCode() == 53 {
                            state.events.borrow_mut().stopped = true;
                            if let Some(output) = state.output.get() {
                                output.stop(Ok(()));
                            }
                            self.orderOut(None);
                        } else if let Some(field) = &state.field {
                            state.key(event, field);
                            self.sample(None);
                        }
                        return;
                    }
                    Kind::LeftMouseDown | Kind::RightMouseDown | Kind::OtherMouseDown |
                    Kind::LeftMouseUp | Kind::RightMouseUp | Kind::OtherMouseUp => {
                        let bit = match event.buttonNumber() { 0 => 1, 1 => 2, 2 => 4, _ => return };
                        let down = matches!(kind, Kind::LeftMouseDown | Kind::RightMouseDown | Kind::OtherMouseDown);
                        let mut events = state.events.borrow_mut();
                        if events.changes.len() >= 32 { state.overflow.set(true); return; }
                        events.changes.push((bit, down));
                        drop(events);
                        self.sample(None);
                        return;
                    }
                    Kind::Gesture | Kind::Rotate | Kind::Magnify | Kind::SmartMagnify | Kind::Swipe => {
                        // Local fallback when Accessibility is not available.
                        if let Some(gesture) = quartz::local(event, &mut state.swipes.borrow_mut()) {
                            state.events.borrow_mut().gesture(gesture);
                            self.sample(None);
                        }
                        return;
                    }
                    Kind::ScrollWheel => {
                        let precise = event.hasPreciseScrollingDeltas();
                        let unit = if precise { 40. } else { 1. };
                        let mut events = state.events.borrow_mut();
                        events.precise |= precise;
                        events.wheel -= event.scrollingDeltaY() / unit;
                        events.horizontal -= event.scrollingDeltaX() / unit;
                        drop(events);
                        self.sample(None);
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

impl InputPanel {
    // Only forward movement delivered to this key panel. Timers and other
    // events can drain buttons, scrolls and gestures without replaying it.
    fn sample(&self, motion_event: Option<&NSEvent>) {
        ACTIVE.with(|slot| {
            let Ok(mut slot) = slot.try_borrow_mut() else {
                return;
            };
            let Some(s) = slot.as_mut() else { return };
            let Some(sampler) = &s.sampler else { return };
            if !std::ptr::eq(self, &*s.panel) || !sampler.timer.isValid() {
                return;
            }
            s.publish(motion_event);
        });
    }
}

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
                meta: false,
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
    idle: bool,
    coalescing: bool,
    timer: Retained<NSTimer>,
    activity: Retained<ProtocolObject<dyn NSObjectProtocol>>,
    output: Arc<Output>,
}

impl Drop for Sampler {
    fn drop(&mut self) {
        self.timer.invalidate();
        NSEvent::setMouseCoalescingEnabled(self.coalescing);
        self.output.stop(Ok(()));
        // SAFETY: This is the original activity token and its only end call.
        unsafe { NSProcessInfo::processInfo().endActivity(&self.activity) };
    }
}

pub(super) fn attach(id: u32, stream: Stream) -> Result<Arc<Output>, String> {
    ACTIVE.with_borrow_mut(|slot| {
        let s = slot
            .as_mut()
            .filter(|s| s.id == id && s.sampler.is_none())
            .ok_or("跨屏控制会话已结束或正在使用。")?;
        if !s.panel.isKeyWindow()
            || s.panel.ivars().events.borrow().stopped
            || s.renewed.elapsed() >= super::LEASE
        {
            return Err("跨屏控制会话已结束。".into());
        }
        let output = Arc::new(Output::new(stream, s.scale, s.renewed));
        output.timing.entry(s.entered_active);
        if let Some(active) = frontmost() {
            output.timing.activation(active);
        }
        let _ = s.panel.ivars().output.set(output.clone());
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
        // In panel fallback mode, request each movement while this session
        // is active. Restore the process setting on every exit path.
        let coalescing = NSEvent::isMouseCoalescingEnabled();
        NSEvent::setMouseCoalescingEnabled(false);
        s.sampler = Some(Sampler {
            idle: false,
            coalescing,
            timer,
            activity,
            output: output.clone(),
        });
        mac_hid::start(output.clone());
        Ok(output)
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
    motion: PanelMotion,
    entered_active: Option<bool>,
    was_native: bool,
    pin_attempted: bool,
    detached: bool,
    warped_at: Instant,
    taps: Vec<quartz::Tap>,
    last_swipe: Option<(Swipe, Instant)>,
}

thread_local! {
    static ACTIVE: RefCell<Option<Session>> = const { RefCell::new(None) };
    static NEXT: Cell<u32> = const { Cell::new(0) };
}

/**
 * 回中及回屏后立即恢复鼠标关联，避免系统短暂停止响应物理移动。
 * 非激活面板可能无法更改关联，此时保留已生效的定位结果。
 */
fn warp(point: NSPoint) -> Result<(), String> {
    if CGWarpMouseCursorPosition(point) != CGError::Success {
        return Err(super::POSITION_ERROR.into());
    }
    let _ = CGAssociateMouseAndMouseCursorPosition(true);
    Ok(())
}

impl Drop for Session {
    fn drop(&mut self) {
        self.release_motion();
        self.taps.clear();
        self.sampler.take();
        self.panel.orderOut(None);
        NSCursor::unhide();
    }
}

// A non-activating key panel and the app owning the desktop focus can
// differ. Compare process instances without collecting application names.
fn frontmost() -> Option<bool> {
    NSWorkspace::sharedWorkspace()
        .frontmostApplication()
        .map(|owner| owner == NSRunningApplication::currentApplication())
}

pub(super) fn start(mtm: MainThreadMarker, keyboard: bool) -> Result<(u32, bool), String> {
    ACTIVE.with_borrow_mut(|slot| slot.take());
    let entered_active = frontmost();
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
    // Use the visible area of this display, excluding the menu bar and Dock.
    // An attached cursor can now travel much farther before a physical warp.
    let size = frame.size;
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
        initWithContentRect: frame, styleMask: NSWindowStyleMask::NonactivatingPanel,
        backing: NSBackingStoreType::Buffered, defer: false]
    };
    panel.setHasShadow(false);
    panel.setAcceptsMouseMovedEvents(true);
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
    if let Some(view) = panel.contentView() {
        view.setAllowedTouchTypes(objc2_app_kit::NSTouchTypeMask::Indirect);
        view.setWantsRestingTouches(false);
    }
    panel.makeKeyAndOrderFront(None);
    NSCursor::hide();
    let id = NEXT.with(|n| {
        n.set(n.get().wrapping_add(1).max(1));
        n.get()
    });
    let mut session = Session {
        id,
        panel,
        sampler: None,
        renewed: Instant::now(),
        scale,
        primary_height,
        center,
        motion: PanelMotion::new([size.width, size.height]),
        entered_active,
        was_native: false,
        pin_attempted: false,
        detached: false,
        warped_at: Instant::now(),
        taps: quartz::Tap::install(),
        last_swipe: None,
    };
    session.recenter()?;
    let has_tap = session.taps.iter().any(quartz::Tap::intercepts_system);
    ACTIVE.with_borrow_mut(|slot| *slot = Some(session));
    Ok((id, has_tap))
}

pub(super) fn restore_tap() {
    ACTIVE.with(|slot| {
        if let Ok(mut slot) = slot.try_borrow_mut()
            && let Some(session) = slot.as_mut()
        {
            if let Ok(mut swipes) = session.panel.ivars().swipes.try_borrow_mut() {
                swipes.reset();
            }
            for tap in &session.taps {
                tap.enable();
            }
        }
    });
}

pub(super) fn capture_gesture(event: &objc2_core_graphics::CGEvent) -> bool {
    ACTIVE.with(|slot| {
        let Ok(mut slot) = slot.try_borrow_mut() else {
            return false;
        };
        let Some(s) = slot.as_mut() else { return false };
        if s.taps.is_empty() || !s.capturing() {
            return false;
        }
        let Ok(mut events) = s.panel.ivars().events.try_borrow_mut() else {
            return false;
        };
        if events.stopped {
            return false;
        }
        let Ok(mut swipes) = s.panel.ivars().swipes.try_borrow_mut() else {
            return false;
        };
        let consumed = quartz::capture_panel(event, &mut swipes, &mut events);
        let ready = !events.gestures.is_empty();
        drop(swipes);
        drop(events);
        if ready {
            s.publish(None);
        }
        consumed
    })
}

impl Session {
    fn capturing(&self) -> bool {
        self.panel.isKeyWindow()
            && self.renewed.elapsed() < super::LEASE
            && self
                .sampler
                .as_ref()
                .is_some_and(|sampler| sampler.timer.isValid())
            && self
                .panel
                .ivars()
                .events
                .try_borrow()
                .is_ok_and(|events| !events.stopped)
    }

    fn release_motion(&mut self) {
        self.was_native = false;
        if std::mem::take(&mut self.detached) {
            let _ = CGAssociateMouseAndMouseCursorPosition(true);
        }
    }

    fn publish(&mut self, motion_event: Option<&NSEvent>) {
        let Some(sampler) = &self.sampler else { return };
        let output = sampler.output.clone();
        // The worker may already have queued the final return packet.
        // Don't rebase the cursor or discard that packet on the next tick.
        let Some(mode) = output.mode() else {
            sampler.timer.invalidate();
            self.release_motion();
            return;
        };
        if motion_event.is_some() && mode != Mode::Panel {
            return;
        }
        let running = match self.poll(&output, mode, motion_event) {
            Ok((_, _, events)) if events.stopped => {
                output.stop(Ok(()));
                false
            }
            Ok((dx, dy, events)) => output.panel(dx, dy, events),
            Err(error) => {
                output.stop(Err(error));
                false
            }
        };
        if !running {
            if let Some(sampler) = &self.sampler {
                sampler.timer.invalidate();
            }
            self.release_motion();
        } else if let Some(sampler) = &mut self.sampler {
            // Mouse/key/scroll callbacks publish immediately, even during
            // backoff. Restore the 8 ms watchdog on the first active event.
            let idle = output.idle();
            if idle || sampler.idle {
                let period = if idle { PERIOD * 4 } else { PERIOD };
                sampler
                    .timer
                    .setFireDate(&NSDate::dateWithTimeIntervalSinceNow(period.as_secs_f64()));
            }
            sampler.idle = idle;
        }
    }

    fn pin(&self) -> NSPoint {
        NSPoint::new(self.center.x, self.primary_height - self.center.y)
    }

    fn recenter(&mut self) -> Result<(), String> {
        warp(self.pin())?;
        self.motion
            .rebase(NSProcessInfo::processInfo().systemUptime());
        self.warped_at = Instant::now();
        Ok(())
    }
}

// Only the owner in the webview may renew the session. The native input
// loop must never keep its own authorization alive after a crash or reload.
pub(super) fn renew(id: u32) -> Option<(bool, Option<Swipe>, bool, bool)> {
    ACTIVE.with_borrow_mut(|slot| {
        let s = slot.as_mut().filter(|s| s.id == id)?;
        if s.renewed.elapsed() > super::LEASE {
            return None;
        }
        if !s.panel.isKeyWindow() {
            if let Some(sampler) = &s.sampler {
                sampler.output.stop(Err("跨屏控制已失去焦点。".into()));
            }
            return None;
        }
        let now = Instant::now();
        let locked = match &s.sampler {
            Some(sampler) => {
                if let Some(active) = frontmost() {
                    sampler.output.timing.activation(active);
                    if !active && s.detached && !s.was_native {
                        // A background panel cannot rely on cursor detachment.
                        s.detached =
                            CGAssociateMouseAndMouseCursorPosition(true) != CGError::Success;
                    }
                }
                sampler.output.renew(now)?
            }
            None => false,
        };
        s.renewed = now;
        let captured = s
            .last_swipe
            .filter(|(_, at)| at.elapsed() < Duration::from_secs(3));
        let delivered = captured.is_some_and(|(action, at)| {
            s.sampler
                .as_ref()
                .is_some_and(|sampler| sampler.output.feed.confirmed(action, at))
        });
        let available = quartz::Tap::refresh(&mut s.taps);
        Some((
            available,
            captured.map(|(action, _)| action),
            delivered,
            locked,
        ))
    })
}

impl Session {
    fn cursor_offset(&self) -> [f64; 2] {
        let p = NSEvent::mouseLocation();
        [p.x - self.center.x, self.center.y - p.y]
    }

    fn poll(
        &mut self,
        output: &Output,
        mode: Mode,
        movement: Option<&NSEvent>,
    ) -> Result<(f64, f64, Events), String> {
        if self.renewed.elapsed() > super::LEASE {
            return Err("跨屏控制会话已超时。".into());
        }
        let (mut x, mut y) = (0., 0.);
        let state = self.panel.ivars();
        let events = state.events.take();
        // Show recognition independently of the receiver's shortcut grant.
        // Report only the direction for this crossing, never any raw touches.
        if let Some(action) = events.gestures.iter().rev().find_map(|&g| match g {
            Gesture::Swipe { action } => Some(action),
            _ if g.desktop_swipe() => g.dock_action(),
            _ => None,
        }) {
            self.last_swipe = Some((action, Instant::now()));
        }
        if !events.stopped {
            if !self.panel.isKeyWindow() {
                return Err("跨屏控制已失去焦点。".into());
            }
            if state.overflow.get() {
                return Err("输入积压，已停止控制。".into());
            }
            if let Mode::Native { idle } = mode {
                if !self.was_native {
                    // A nonactivating panel may not be allowed to detach.
                    // Consuming HID movement still works. Never warp based on
                    // a proposed event location or retry detachment per event.
                    self.detached = self.detached
                        || CGAssociateMouseAndMouseCursorPosition(false) == CGError::Success;
                    self.was_native = true;
                }
                // Only correct actual drift after a burst. A Quartz warp
                // during continuous motion can suppress physical input.
                if self.warped_at.elapsed() >= Duration::from_millis(100) && idle {
                    if self.motion.outside(self.cursor_offset()) {
                        output.timing.warp();
                        self.release_motion();
                        self.recenter()?;
                    }
                }
                return Ok((0., 0., events));
            }
            if self.was_native {
                // The worker lost its tap. Rebase before resuming AppKit.
                self.release_motion();
                output.timing.warp();
                self.recenter()?;
                return Ok((0., 0., events));
            }
            let ([dx, dy], recenter) = if let Some(event) = movement {
                let p = event.locationInWindow();
                let point = self.motion.offset(p.x, p.y);
                self.motion
                    .event(event.timestamp(), point, [event.deltaX(), event.deltaY()])
            } else if !self.detached {
                let uptime = NSProcessInfo::processInfo().systemUptime();
                if !self.motion.needs_poll(uptime) {
                    return Ok((0., 0., events));
                }
                let point = self.cursor_offset();
                if self.motion.stalled(point, self.warped_at.elapsed()) {
                    return Err(super::POSITION_ERROR.into());
                }
                self.motion.poll(uptime, point)
            } else {
                return Ok((0., 0., events));
            };
            x = dx * self.scale;
            y = dy * self.scale;
            if movement.is_none() && (dx != 0. || dy != 0.) {
                output.timing.panel_poll();
            }
            if recenter {
                output.timing.warp();
                self.release_motion();
                self.recenter()?;
            } else if movement.is_some() && self.motion.landed() && !self.pin_attempted {
                // Detachment is supported for a foreground app only. Wait
                // for a clean landing, and never retry on each movement.
                self.pin_attempted = true;
                if frontmost() == Some(true) {
                    self.detached =
                        CGAssociateMouseAndMouseCursorPosition(false) == CGError::Success;
                    output.timing.pinned(self.detached);
                }
            }
        }
        Ok((x, y, events))
    }
}

pub(super) fn finish(id: u32, target: Option<[f64; 2]>) -> Result<(), String> {
    let Some(mut session) = ACTIVE.with_borrow_mut(|slot| slot.take_if(|s| s.id == id)) else {
        return Ok(());
    };
    session.release_motion();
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
