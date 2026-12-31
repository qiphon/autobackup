// One producer state per authorized crossing. The HID thread and the AppKit
// panel serialize only the fast packet calculation, never UI or network I/O.
use super::{
    LEASE, motion,
    stream::{Events, Feed, Stream},
    timing::{Source, Timing},
};
use std::{
    sync::{Mutex, MutexGuard},
    time::{Duration, Instant},
};

#[derive(Debug, PartialEq)]
pub(super) enum Mode {
    Native { idle: bool },
    Panel,
}

pub(super) struct Output {
    pub feed: Feed,
    pub timing: Timing,
    state: Mutex<State>,
}

struct State {
    stream: Stream,
    scale: f64,
    last: Instant,
    renewed: Instant,
    native: bool,
    running: bool,
}

impl Output {
    pub fn new(stream: Stream, scale: f64, renewed: Instant) -> Self {
        Self {
            feed: Feed::default(),
            timing: Timing::default(),
            state: Mutex::new(State {
                stream,
                scale,
                last: Instant::now(),
                renewed,
                native: false,
                running: true,
            }),
        }
    }

    fn lock(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(|e| e.into_inner())
    }

    fn active(&self) -> Option<MutexGuard<'_, State>> {
        let mut state = self.lock();
        if state.running && state.renewed.elapsed() >= LEASE {
            state.running = false;
            self.feed.close(Err("跨屏控制会话已超时。".into()));
        }
        state.running.then_some(state)
    }

    // Take one snapshot for the entire AppKit tick. A stopped worker
    // returning to the Mac must never be mistaken for a failed native tap.
    pub fn mode(&self) -> Option<Mode> {
        let state = self.active()?;
        Some(if state.native {
            Mode::Native {
                idle: state.last.elapsed() >= Duration::from_millis(100),
            }
        } else {
            Mode::Panel
        })
    }

    pub fn idle(&self) -> bool {
        self.lock().last.elapsed() >= Duration::from_millis(100)
    }

    // Report the lock with the existing heartbeat, away from the movement path.
    pub fn renew(&self, now: Instant) -> Option<bool> {
        let mut state = self.active()?;
        state.renewed = now;
        Some(state.stream.return_locked)
    }

    pub fn toggle_return_lock(&self) {
        if let Some(mut state) = self.active() {
            state.stream.toggle_return_lock();
        }
    }

    pub fn stop(&self, result: Result<(), String>) {
        self.lock().running = false;
        self.feed.close(result);
    }

    pub fn enable_native(&self) -> bool {
        let Some(mut state) = self.active() else {
            return false;
        };
        state.native = true;
        true
    }

    pub fn disable_native(&self) {
        self.lock().native = false;
    }

    // The receiver releases a stationary drag after 600 ms without input.
    // The worker must be able to maintain it without a panel timer tick.
    pub fn tick(&self) -> bool {
        let Some(mut state) = self.active() else {
            return false;
        };
        if state.stream.drag_due(state.last.elapsed()) {
            self.publish(&mut state, 0., 0., Events::default());
        }
        state.running
    }

    // Once admitted, this event belongs to the remote desktop even when
    // it is the last movement back across the return edge.
    pub fn movement(&self, delta: [f64; 2]) -> bool {
        let Some(mut state) = self.active().filter(|s| s.native) else {
            return false;
        };
        let Some([dx, dy]) = motion::quartz_delta(delta, state.scale) else {
            return false;
        };
        if dx != 0. || dy != 0. {
            self.timing.motion(Instant::now(), Source::Native);
            self.publish(&mut state, dx, dy, Events::default());
        }
        true
    }

    pub fn button(&self, bit: u8, down: bool) -> bool {
        let Some(mut state) = self.active().filter(|s| s.native) else {
            return false;
        };
        let mut events = Events::default();
        events.changes.push((bit, down));
        self.publish(&mut state, 0., 0., events);
        true
    }

    pub fn panel(&self, dx: f64, dy: f64, events: Events) -> bool {
        let Some(mut state) = self.active() else {
            return false;
        };
        // A tap can become ready while AppKit is reading the cursor.
        let (dx, dy) = if state.native { (0., 0.) } else { (dx, dy) };
        if dx != 0. || dy != 0. {
            self.timing.motion(Instant::now(), Source::Panel);
        }
        self.publish(&mut state, dx, dy, events);
        state.running
    }

    fn publish(&self, state: &mut State, dx: f64, dy: f64, events: Events) {
        match state
            .stream
            .publish(&self.feed, dx, dy, events, &mut state.last)
        {
            // A pending return packet still has to reach the sender.
            Ok(running) => state.running = running,
            Err(error) => {
                state.running = false;
                self.feed.close(Err(error));
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::pointer::gesture::{Gesture, Swipe};

    fn crossing() -> std::sync::Arc<Output> {
        let route = serde_json::from_str(r#"{"display":[0,0,1920,1080,2],"vertical":false,"forward":true,"x":512,"y":30368,"keyboard":true}"#).unwrap();
        std::sync::Arc::new(Output::new(Stream::new(route).unwrap(), 2., Instant::now()))
    }

    #[test]
    fn idle_backoff_ends_immediately_on_panel_or_native_input() {
        let out = crossing();
        for native in [false, true] {
            out.lock().last = Instant::now() - Duration::from_millis(101);
            assert!(out.idle());
            assert!(out.panel(0., 0., Events::default()));
            assert!(out.idle());
            if native {
                assert!(out.enable_native());
                assert!(out.movement([1., 0.]));
            } else {
                assert!(out.panel(1., 0., Events::default()));
            }
            assert!(!out.idle());
        }
    }

    #[tokio::test]
    async fn native_worker_keeps_moving_and_dragging_without_appkit_ticks() {
        let out = crossing();
        assert!(out.enable_native());
        let worker = out.clone();
        std::thread::spawn(move || {
            assert!(worker.movement([12., 3.]));
            assert!(worker.button(1, true));
            for _ in 0..100 {
                assert!(worker.movement([1., 0.]));
            }
            assert!(worker.button(1, false));
            assert!(worker.movement([-10., -3.]));
        })
        .join()
        .unwrap();
        let next = || async {
            tokio::time::timeout(Duration::from_millis(100), out.feed.next())
                .await
                .unwrap()
                .unwrap()
                .unwrap()
                .0
        };
        let down = next().await;
        let up = next().await;
        let last = next().await;
        assert_eq!([down.buttons, up.buttons, last.buttons], [1, 0, 0]);
        assert_eq!(down.x, 1331);
        assert!(up.x > last.x && last.x > down.x);
        assert_eq!(last.y, 30368);
        // A timer observing the same move must not add a second delta.
        let mut events = Events::default();
        events.gesture(Gesture::Swipe {
            action: Swipe::Overview,
        });
        assert!(out.panel(100., 90., events));
        let swipe = next().await;
        assert_eq!(swipe.x, last.x);
        assert_eq!(
            swipe.gesture,
            Some(Gesture::Swipe {
                action: Swipe::Overview
            })
        );
    }

    #[tokio::test]
    async fn revoked_and_expired_sessions_cannot_consume_local_motion_or_be_renewed() {
        for expired in [false, true] {
            let out = crossing();
            assert!(out.enable_native());
            assert!(out.movement([3., 1.]));
            if expired {
                out.lock().renewed = Instant::now() - LEASE;
            } else {
                out.stop(Ok(()));
            }
            assert!(!out.movement([4., 1.]));
            assert!(!out.button(1, true));
            assert!(!out.enable_native());
            assert_eq!(out.renew(Instant::now()), None);
            assert_eq!(out.mode(), None);
            assert!(matches!(out.feed.next().await, Ok(None) | Err(_)));
        }
    }

    #[test]
    fn return_lock_survives_input_source_changes_but_does_not_accumulate_overshoot() {
        let out = crossing();
        assert_eq!(out.renew(Instant::now()), Some(false));
        out.toggle_return_lock();
        assert!(out.panel(-100., 0., Events::default()));
        assert!(out.enable_native());
        assert!(out.movement([-100., 0.]));
        assert_eq!(out.renew(Instant::now()), Some(true));
        out.toggle_return_lock();
        assert!(out.movement([-1., 0.]));
        assert_eq!(out.renew(Instant::now()), Some(false));
        assert!(out.movement([-5., 0.]));
        assert_eq!(out.mode(), None);

        let out = crossing();
        out.toggle_return_lock();
        out.stop(Ok(()));
        out.toggle_return_lock();
        assert_eq!(out.renew(Instant::now()), None);
    }

    #[tokio::test]
    async fn stationary_drag_survives_a_delayed_panel_but_not_a_revoked_lease() {
        let out = crossing();
        assert!(out.enable_native());
        assert!(out.button(1, true));
        let (press, _) = out.feed.next().await.unwrap().unwrap();
        out.lock().last = Instant::now() - Duration::from_millis(250);
        assert_eq!(out.mode(), Some(Mode::Native { idle: true }));
        assert!(out.tick());
        let (held, _) = tokio::time::timeout(Duration::from_millis(100), out.feed.next())
            .await
            .unwrap()
            .unwrap()
            .unwrap();
        assert_eq!((held.buttons, held.x, held.y), (1, press.x, press.y));
        out.lock().renewed = Instant::now() - LEASE;
        assert!(!out.tick());
        assert!(out.feed.next().await.is_err());
    }

    #[tokio::test]
    async fn falling_back_mid_drag_keeps_each_button_until_its_release() {
        let out = crossing();
        assert!(out.enable_native());
        assert!(out.button(1, true));
        out.disable_native();
        assert_eq!(out.mode(), Some(Mode::Panel));
        let mut events = Events::default();
        events.changes.extend([(2, true), (1, false), (2, false)]);
        assert!(out.panel(4., 0., events));
        for expected in [1, 3, 2, 0] {
            let (packet, _) = tokio::time::timeout(Duration::from_millis(100), out.feed.next())
                .await
                .unwrap()
                .unwrap()
                .unwrap();
            assert_eq!(packet.buttons, expected);
        }
    }

    #[tokio::test]
    async fn failed_tap_returns_to_the_panel_and_never_eats_the_final_return() {
        let out = crossing();
        assert!(!out.movement([4., 0.]));
        assert!(out.panel(4., 0., Events::default()));
        assert!(out.enable_native());
        out.disable_native();
        assert!(!out.button(1, true));
        assert!(out.panel(4., 0., Events::default()));
        let (moved, _) = out.feed.next().await.unwrap().unwrap();
        assert!(moved.x > 512);
        assert!(out.enable_native());
        assert!(out.movement([-120., 0.]));
        assert_eq!(out.mode(), None);
        assert!(!out.movement([3., 0.]));
        assert!(!out.panel(0., 0., Events::default()));
        let (last, target) = out.feed.next().await.unwrap().unwrap();
        assert!(target.is_some());
        assert_eq!(last.gesture, Some(Gesture::Cancel));
    }
}
