// Only the Windows driver may temporarily lose access to the input desktop.
// Keep processing the authenticated channel, never retry a blocked packet.
use super::{BUTTONS, DRAG_TIMEOUT, Packet, apply, gesture, input};
use enigo::{Direction, Enigo, InputError, InputResult, Keyboard, Mouse};
use std::time::{Duration, Instant};

#[derive(Clone, Copy, Debug, PartialEq, serde::Serialize)]
#[serde(rename_all = "lowercase")]
pub(super) enum SwipeStatus {
    Denied,
    Blocked,
    Sent,
}

pub(super) trait Device: Mouse + Keyboard {
    fn desktop_action(&mut self, action: gesture::Swipe) -> InputResult<()>
    where
        Self: Sized,
    {
        action.perform(self, false);
        Ok(())
    }

    fn accessible(&self) -> bool {
        true
    }

    fn release_modifiers(&mut self) -> bool {
        true
    }
}

impl Device for Enigo {
    #[cfg(windows)]
    fn desktop_action(&mut self, action: gesture::Swipe) -> InputResult<()> {
        super::windows_swipe::send(action)
    }

    #[cfg(windows)]
    fn accessible(&self) -> bool {
        crate::input_desktop::available()
    }

    #[cfg(windows)]
    fn release_modifiers(&mut self) -> bool {
        // Each keyboard packet is a complete chord. Enigo records only keys
        // pressed by this instance whose releases did not reach Windows.
        let (keys, _) = self.held();
        let mut released = super::windows_swipe::release_pending();
        for key in keys.into_iter().rev() {
            released &= self.key(key, Direction::Release).is_ok();
        }
        released
    }
}

#[derive(Default)]
pub(super) struct Playback {
    windows: bool,
    pub(super) allow_swipes: bool,
    pub(super) notice: Option<SwipeStatus>,
    pub(super) blocked: bool,
    held: u8,
    position: Option<(u16, u16)>,
    gesture: gesture::Playback,
    drag: Option<Instant>,
    wait_for_up: bool,
    retry_release: Option<Instant>,
}

impl Playback {
    pub(super) fn new(windows: bool) -> Self {
        Self {
            windows,
            ..Self::default()
        }
    }

    // Elsewhere the existing stale drag deadline still closes the input channel.
    pub(super) fn fatal_drag(&self) -> Option<Instant> {
        self.drag.filter(|_| !self.windows)
    }

    pub(super) fn deadline(&self) -> Option<Instant> {
        let drag = self
            .drag
            .filter(|_| self.windows)
            .map(|last| last + DRAG_TIMEOUT);
        [self.gesture.deadline(), self.retry_release, drag]
            .into_iter()
            .flatten()
            .min()
    }

    pub(super) fn expire(&mut self, mouse: &mut impl Device, now: Instant) {
        if self.drag.is_some_and(|last| now >= last + DRAG_TIMEOUT)
            || self.retry_release.is_some_and(|deadline| now >= deadline)
        {
            self.interrupt(mouse);
        } else if self
            .gesture
            .deadline()
            .is_some_and(|deadline| now >= deadline)
        {
            self.gesture.cancel();
        }
    }

    pub(super) fn interrupt(&mut self, mouse: &mut impl Device) {
        self.position = None;
        self.drag = None;
        self.gesture.cancel();
        self.wait_for_up |= self.held != 0;
        let accessible = mouse.accessible();
        if accessible {
            for (bit, button) in BUTTONS {
                if self.held & bit != 0 && mouse.button(button, Direction::Release).is_ok() {
                    self.held &= !bit;
                }
            }
        }
        let released = accessible && mouse.release_modifiers();
        self.retry_release =
            (!released || self.held != 0).then(|| Instant::now() + Duration::from_millis(100));
    }

    fn desktop_action(&self, packet: &Packet) -> Option<(gesture::Swipe, bool)> {
        match packet.gesture? {
            frame @ gesture::Gesture::Dock { .. } => {
                self.gesture.windows_dock_end(frame, packet.dock_action)
            }
            _ => packet.desktop_action().map(|action| (action, true)),
        }
    }

    pub(super) fn deliver(
        &mut self,
        mouse: &mut impl Device,
        packet: &Packet,
        typing: bool,
        keyboard: bool,
    ) -> InputResult<()> {
        self.notice = None;
        self.blocked = true;
        if packet.stroke.is_some() && !keyboard {
            return Err(InputError::InvalidInput("keyboard not authorized"));
        }
        // Report the result of a completed action, never intermediate samples.
        // Early exits for the secure desktop or a pending release are blocked.
        if self.windows && !typing && self.desktop_action(packet).is_some() {
            self.notice = Some(SwipeStatus::Blocked);
        }
        if self.windows && self.drag.is_some_and(|at| at.elapsed() >= DRAG_TIMEOUT) {
            self.interrupt(mouse);
        }
        if !mouse.accessible() {
            self.wait_for_up |= !typing && packet.buttons != 0;
            self.interrupt(mouse);
            return Ok(());
        }
        if self.retry_release.is_some() {
            self.interrupt(mouse);
            if self.retry_release.is_some() {
                self.wait_for_up |= !typing && packet.buttons != 0;
                return Ok(());
            }
        }
        // Each packet carries a full button mask. Replaying a held bit after
        // returning from UAC would create a new press in a different window.
        if self.wait_for_up {
            if packet.buttons != 0 {
                return Ok(());
            }
            self.wait_for_up = false;
        }
        match self.play(mouse, packet, typing, keyboard) {
            Err(InputError::Simulate(_)) if self.windows => {
                self.wait_for_up = !typing && packet.buttons != 0;
                self.interrupt(mouse);
                Ok(())
            }
            result => {
                self.blocked = false;
                result
            }
        }
    }

    fn play(
        &mut self,
        mouse: &mut impl Device,
        packet: &Packet,
        typing: bool,
        keyboard: bool,
    ) -> InputResult<()> {
        apply(mouse, &mut self.held, &mut self.position, packet, typing)?;
        if !typing && let Some(gesture) = packet.gesture {
            let permitted = (keyboard && packet.gesture_keys)
                || (self.windows && self.allow_swipes && gesture.desktop_swipe());
            if self.windows
                && gesture.desktop_swipe()
                && matches!(
                    gesture,
                    gesture::Gesture::Swipe { .. }
                        | gesture::Gesture::Dock {
                            phase: gesture::Phase::End,
                            ..
                        }
                )
            {
                // Commit exactly once, using Windows scan codes even when the
                // Mac sends no keyboard events. A refusal is never retried.
                let resolved = self.desktop_action(packet);
                self.gesture.close_dock();
                if let Some((action, allowed)) = resolved {
                    if permitted && allowed {
                        mouse.desktop_action(action)?;
                        self.notice = Some(SwipeStatus::Sent);
                    } else {
                        self.notice = Some(SwipeStatus::Denied);
                    }
                }
            } else {
                let frame = if self.windows
                    && let Some(action) = packet.dock_action
                    && gesture.dock_action() == Some(action)
                {
                    self.gesture.cancel();
                    gesture::Gesture::Swipe { action }
                } else {
                    gesture
                };
                self.gesture.apply(mouse, frame, permitted);
            }
            if !mouse.release_modifiers() {
                return Err(InputError::Simulate("interrupted gesture"));
            }
        }
        if let Some(stroke) = &packet.stroke {
            input::type_key(mouse, stroke)?;
        }
        self.drag = (self.held != 0).then(Instant::now);
        Ok(())
    }
}

#[cfg(all(test, not(target_os = "macos")))]
mod tests {
    use super::*;
    use SwipeStatus::*;
    use enigo::{Axis, Button, Coordinate, Key};
    use gesture::{Gesture, Phase::*, Swipe::*};

    #[derive(Default)]
    struct Recorder {
        actions: Vec<gesture::Swipe>,
        blocked: bool,
    }

    impl Device for Recorder {
        fn desktop_action(&mut self, action: gesture::Swipe) -> InputResult<()> {
            self.actions.push(action);
            if self.blocked {
                return Err(InputError::Simulate("blocked"));
            }
            Ok(())
        }
    }

    impl Keyboard for Recorder {
        fn key(&mut self, _: Key, _: Direction) -> InputResult<()> {
            panic!("Windows desktop swipes must not use the generic keyboard path")
        }
        fn raw(&mut self, _: u16, _: Direction) -> InputResult<()> {
            unreachable!()
        }
        fn fast_text(&mut self, _: &str) -> InputResult<Option<()>> {
            unreachable!()
        }
    }

    impl Mouse for Recorder {
        fn main_display(&self) -> InputResult<(i32, i32)> {
            Ok((1280, 720))
        }
        fn location(&self) -> InputResult<(i32, i32)> {
            Ok((0, 0))
        }
        fn move_mouse(&mut self, _: i32, _: i32, _: Coordinate) -> InputResult<()> {
            Ok(())
        }
        fn button(&mut self, _: Button, _: Direction) -> InputResult<()> {
            unreachable!()
        }
        fn scroll(&mut self, _: i32, _: Axis) -> InputResult<()> {
            unreachable!()
        }
    }

    fn dock(phase: gesture::Phase, motion: u8, progress: f64) -> Packet {
        let mut p: Packet = serde_json::from_str(r#"{"x":0,"y":0,"buttons":0,"wheel":0}"#).unwrap();
        p.gesture = Some(Gesture::Dock {
            phase,
            motion,
            progress,
            velocity: 0.,
        });
        p
    }

    fn receive(state: &mut Playback, mouse: &mut Recorder, p: Packet) -> Option<SwipeStatus> {
        state.deliver(mouse, &p, false, false).unwrap();
        state.notice.take()
    }

    #[test]
    fn legacy_dock_uses_the_windows_driver_and_reports_the_actual_result() {
        let mut state = Playback::new(true);
        let mut mouse = Recorder::default();
        state.allow_swipes = true;
        assert_eq!(
            receive(&mut state, &mut mouse, dock(End, 1, 0.5)),
            Some(Sent)
        );
        assert_eq!(receive(&mut state, &mut mouse, dock(End, 1, 0.5)), None);
        for frame in [dock(Begin, 2, 0.), dock(Change, 2, -0.8)] {
            assert_eq!(receive(&mut state, &mut mouse, frame), None);
        }
        assert_eq!(
            receive(&mut state, &mut mouse, dock(End, 2, 0.)),
            Some(Sent)
        );
        assert_eq!(receive(&mut state, &mut mouse, dock(End, 2, 0.)), None);
        assert!(state.deadline().is_none());
        mouse.blocked = true;
        receive(&mut state, &mut mouse, dock(Change, 1, -0.6));
        assert_eq!(
            receive(&mut state, &mut mouse, dock(End, 1, 0.)),
            Some(Blocked)
        );
        assert!(state.blocked);
        assert_eq!(mouse.actions, [SpaceRight, Overview, SpaceLeft]);
    }

    #[test]
    fn declared_action_must_match_the_last_progress_even_when_end_omits_it() {
        let mut state = Playback::new(true);
        let mut mouse = Recorder::default();
        state.allow_swipes = true;
        for (action, notice) in [(Overview, None), (AppWindows, Some(Sent))] {
            receive(&mut state, &mut mouse, dock(Begin, 2, -0.8));
            receive(&mut state, &mut mouse, dock(Change, 2, 0.7));
            let mut end = dock(End, 2, 0.);
            end.dock_action = Some(action);
            assert_eq!(receive(&mut state, &mut mouse, end), notice);
        }
        assert_eq!(mouse.actions, [AppWindows]);
    }

    #[test]
    fn dock_requires_consent_throughout_the_swipe() {
        let mut state = Playback::new(true);
        let mut mouse = Recorder::default();
        for (begin, change, end) in [
            (false, true, true),
            (true, false, true),
            (true, true, false),
        ] {
            state.allow_swipes = begin;
            receive(&mut state, &mut mouse, dock(Begin, 1, 0.));
            state.allow_swipes = change;
            receive(&mut state, &mut mouse, dock(Change, 1, -0.6));
            state.allow_swipes = end;
            assert_eq!(
                receive(&mut state, &mut mouse, dock(End, 1, 0.)),
                Some(Denied)
            );
        }
        state.allow_swipes = true;
        receive(&mut state, &mut mouse, dock(Begin, 1, 0.));
        let mut end = dock(End, 1, -0.8);
        end.dock_action = Some(Overview);
        assert_eq!(receive(&mut state, &mut mouse, end), None);
        assert!(mouse.actions.is_empty());
    }

    #[test]
    fn canceled_expired_changed_axis_and_reversed_dock_do_not_commit() {
        let mut mouse = Recorder::default();
        let mut state = Playback::new(true);
        state.allow_swipes = true;
        let mut cancel = dock(Cancel, 2, 0.);
        cancel.gesture = Some(Gesture::Cancel);
        for frame in [
            cancel,
            dock(Cancel, 2, 0.),
            dock(Change, 2, 0.),
            dock(End, 1, 0.),
        ] {
            receive(&mut state, &mut mouse, dock(Begin, 2, -0.5));
            assert_eq!(receive(&mut state, &mut mouse, frame), None);
            assert_eq!(receive(&mut state, &mut mouse, dock(End, 2, 0.)), None);
        }
        receive(&mut state, &mut mouse, dock(Change, 2, 0.6));
        state.expire(&mut mouse, state.deadline().unwrap());
        assert_eq!(receive(&mut state, &mut mouse, dock(End, 2, 0.6)), None);
        assert_eq!(receive(&mut state, &mut mouse, dock(End, 2, 0.)), None);
        assert!(mouse.actions.is_empty());
    }
}
