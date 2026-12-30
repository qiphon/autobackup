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

    pub(super) fn deliver(
        &mut self,
        mouse: &mut impl Device,
        packet: &Packet,
        typing: bool,
        keyboard: bool,
    ) -> InputResult<()> {
        self.notice = None;
        if packet.stroke.is_some() && !keyboard {
            return Err(InputError::InvalidInput("keyboard not authorized"));
        }
        // Report the result of a completed action, never intermediate samples.
        // Early exits for the secure desktop or a pending release are blocked.
        if self.windows && !typing && packet.desktop_action().is_some() {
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
            result => result,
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
                && let Some(action) = packet.desktop_action()
            {
                // Commit exactly once, using Windows scan codes even when the
                // Mac sends no keyboard events. A refusal is never retried.
                self.gesture.cancel();
                if permitted {
                    mouse.desktop_action(action)?;
                    self.notice = Some(SwipeStatus::Sent);
                } else {
                    self.notice = Some(SwipeStatus::Denied);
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
