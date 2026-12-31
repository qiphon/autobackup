// Native mouse input and AppKit share a single ordered packet stream.
// Only normalized, authorized packets enter the existing encrypted transport.
use super::{
    Packet,
    gesture::{Gesture, Phase, Swipe},
    input::Stroke,
    timing::Timing,
};
use serde::Deserialize;
use std::{
    collections::VecDeque,
    sync::Mutex,
    task::{Poll, Waker},
    time::{Duration, Instant},
};

pub(super) const PERIOD: Duration = Duration::from_millis(8);
const MAX_PENDING: usize = 32;

// One sender owns the ordered connection. Keep only the latest absolute position
// during a slow reply, but preserve the position and order of discrete input.
#[derive(Default)]
pub(super) struct Feed {
    pending: Mutex<Pending>,
}

#[derive(Default)]
struct Pending {
    waiter: Option<Waker>,
    actions: VecDeque<Queued>,
    motion: Option<(Packet, Instant)>,
    merged_motion: u64,
    buttons: u8,
    target: Option<[f64; 2]>,
    ended: Option<Result<(), String>>,
    confirmed: Option<(Swipe, Instant)>,
}

struct Queued {
    queued_at: Instant,
    packet: Packet,
    discrete: bool,
}

// Interleaved scroll and gesture samples can defeat adjacent merging. Preserve
// the boundaries of each swipe and the newest change before its end: a Dock
// end can carry zero progress, so preserving the end alone is insufficient.
fn compact<T>(queue: &mut VecDeque<T>, inspect: impl Fn(&T) -> (bool, Option<Gesture>)) {
    let (mut keep_dock, mut keep_zoom) = (true, true);
    for item in std::mem::take(queue).into_iter().rev() {
        let (discrete, gesture) = inspect(&item);
        let keep = match gesture {
            Some(Gesture::Dock {
                phase: Phase::Change,
                ..
            }) => std::mem::take(&mut keep_dock),
            Some(Gesture::Zoom {
                phase: Phase::Change,
                ..
            }) => std::mem::take(&mut keep_zoom),
            Some(
                Gesture::Dock { .. }
                | Gesture::Zoom { .. }
                | Gesture::Swipe { .. }
                | Gesture::Cancel,
            ) => {
                keep_dock = true;
                keep_zoom = true;
                true
            }
            _ => false,
        };
        if discrete || keep {
            queue.push_front(item);
        }
    }
}

// Never merge across a click, key, gesture boundary or a change of gesture.
// Keep the latest coordinates and cap any delayed scroll to one normal packet.
fn merge_tail(prev: &mut Packet, next: &Packet) -> bool {
    if prev.pixels.is_some() != next.pixels.is_some() {
        return false;
    }
    match (&mut prev.gesture, next.gesture) {
        (Some(a), Some(b)) => {
            if !a.merge(b) {
                return false;
            }
        }
        (None, None) => {}
        _ => return false,
    }
    if let (Some(a), Some(b)) = (&mut prev.pixels, next.pixels) {
        for i in 0..2 {
            a[i] = a[i].saturating_add(b[i]).clamp(-320, 320);
        }
    }
    prev.x = next.x;
    prev.y = next.y;
    prev.wheel = prev.wheel.saturating_add(next.wheel).clamp(-8, 8);
    prev.horizontal = prev.horizontal.saturating_add(next.horizontal).clamp(-8, 8);
    true
}

impl Feed {
    // Each reply confirms queue admission. Windows executes on its own thread.
    pub fn confirm(&self, action: Swipe, queued_at: Instant) {
        if let Ok(mut q) = self.pending.lock() {
            // A delayed ACK must not confirm a newer swipe in the same direction.
            q.confirmed = Some((action, queued_at));
        }
    }

    pub fn confirmed(&self, action: Swipe, captured: Instant) -> bool {
        self.pending.lock().is_ok_and(|q| {
            q.confirmed
                .is_some_and(|(sent, at)| sent == action && at >= captured)
        })
    }

    pub fn push(&self, mut packet: Packet, target: Option<[f64; 2]>) -> bool {
        let mut q = self.pending.lock().unwrap_or_else(|e| e.into_inner());
        if q.ended.is_some() || q.target.is_some() {
            return false;
        }
        let discrete = packet.buttons != q.buttons || packet.stroke.is_some();
        let action = discrete
            || packet.pixels.is_some()
            || packet.gesture.is_some()
            || packet.wheel != 0
            || packet.horizontal != 0;
        q.buttons = packet.buttons;
        if target.is_some() {
            // A deliberate return releases the buttons. Never replay buffered
            // input after the user has pulled back across the boundary.
            q.actions.clear();
            q.target = target;
            q.motion = Some((packet, Instant::now()));
        } else if action {
            q.motion = None;
            let merged = !discrete
                && q.actions
                    .back_mut()
                    .is_some_and(|last| !last.discrete && merge_tail(&mut last.packet, &packet));
            if !merged {
                if q.actions.len() >= MAX_PENDING {
                    compact(&mut q.actions, |p| (p.discrete, p.packet.gesture));
                }
                if q.actions.len() >= MAX_PENDING {
                    // No replaceable samples remain. Retain the existing
                    // fail-safe for excessive boundaries, keys or clicks.
                    q.actions.retain(|p| p.discrete);
                    packet.gesture = Some(Gesture::Cancel);
                }
                if q.actions.len() < MAX_PENDING {
                    q.actions.push_back(Queued {
                        packet,
                        discrete,
                        queued_at: Instant::now(),
                    });
                } else if discrete {
                    q.actions.clear();
                    q.ended = Some(Err("输入积压，已停止控制。".into()));
                }
            }
        } else if let Some((latest, _)) = &mut q.motion {
            // Keep the first enqueue time. Replacing it with each sample
            // would hide a stalled sender during continuous movement.
            *latest = packet;
            q.merged_motion += 1;
        } else {
            q.motion = Some((packet, Instant::now()));
        }
        let running = q.ended.is_none() && q.target.is_none();
        let waiter = q.waiter.take();
        drop(q);
        if let Some(waker) = waiter {
            waker.wake();
        }
        running
    }

    pub fn close(&self, result: Result<(), String>) {
        let mut q = self.pending.lock().unwrap_or_else(|e| e.into_inner());
        q.ended.get_or_insert(result);
        q.actions.clear();
        q.motion = None;
        let waiter = q.waiter.take();
        drop(q);
        if let Some(waker) = waiter {
            waker.wake();
        }
    }

    #[cfg(test)]
    pub async fn next(&self) -> Result<Option<(Packet, Option<[f64; 2]>)>, String> {
        Ok(self
            .next_timed(&Timing::default())
            .await?
            .map(|(p, t, _)| (p, t)))
    }

    pub async fn next_timed(
        &self,
        timing: &Timing,
    ) -> Result<Option<(Packet, Option<[f64; 2]>, Instant)>, String> {
        // The crossing has one consumer. Register its waker while checking
        // the queue under the same lock. ACKs can cancel the select branch,
        // but cannot lose a queued input or leave an extra wake permit.
        std::future::poll_fn(|cx| {
            let mut q = self.pending.lock().map_err(|_| "鼠标服务不可用")?;
            if let Some(end) = &q.ended {
                return Poll::Ready(end.clone().map(|()| None));
            }
            let next = q
                .actions
                .pop_front()
                .map(|item| (item.packet, item.queued_at))
                .or_else(|| q.motion.take());
            let Some((packet, queued_at)) = next else {
                if !q.waiter.as_ref().is_some_and(|w| w.will_wake(cx.waker())) {
                    q.waiter = Some(cx.waker().clone());
                }
                return Poll::Pending;
            };
            let target = q.target;
            let merged = std::mem::take(&mut q.merged_motion);
            drop(q);
            timing.queued(queued_at.elapsed(), merged);
            Poll::Ready(Ok(Some((packet, target, queued_at))))
        })
        .await
    }
}

#[derive(Deserialize)]
pub struct Route {
    display: [f64; 5],
    vertical: bool,
    forward: bool,
    x: u16,
    y: u16,
    pub(super) keyboard: bool,
    #[serde(default)]
    reverse: bool,
    #[serde(default)]
    swap: bool,
}

#[derive(Default)]
pub(super) struct Events {
    // Apply transitions here so switching input sources preserves held buttons.
    pub changes: Vec<(u8, bool)>,
    pub wheel: f64,
    pub horizontal: f64,
    pub precise: bool,
    pub strokes: Vec<Stroke>,
    pub gestures: VecDeque<Gesture>,
    pub stopped: bool,
}

// Gesture changes can arrive faster than both the sampler and the network.
fn queue_gesture(queue: &mut VecDeque<Gesture>, gesture: Gesture) {
    if let Some(g) = gesture.bounded()
        && !queue.back_mut().is_some_and(|last| last.merge(g))
    {
        if queue.len() >= MAX_PENDING {
            compact(queue, |g| (false, Some(*g)));
        }
        if queue.len() >= MAX_PENDING {
            // Abandon a pathological gesture sequence without losing the session.
            queue.clear();
            queue.push_back(Gesture::Cancel);
        } else {
            queue.push_back(g);
        }
    }
}

impl Events {
    pub fn gesture(&mut self, gesture: Gesture) {
        queue_gesture(&mut self.gestures, gesture);
    }
}

pub(super) struct Stream {
    route: Route,
    overshoot: f64,
    pub(super) return_locked: bool,
    returning: bool,
    buttons: u8,
    changes: VecDeque<(u8, bool)>,
    strokes: VecDeque<Stroke>,
    gestures: VecDeque<Gesture>,
    wheel: f64,
    horizontal: f64,
}

impl Stream {
    pub fn new(route: Route) -> Result<Self, String> {
        let [_, _, w, h, scale] = route.display;
        if !route.display.iter().all(|x| x.is_finite()) || w < 1. || h < 1. || scale <= 0. {
            return Err("无法获取本机屏幕尺寸。".into());
        }
        Ok(Self {
            route,
            overshoot: 0.,
            return_locked: false,
            returning: false,
            buttons: 0,
            changes: VecDeque::new(),
            strokes: VecDeque::new(),
            gestures: VecDeque::new(),
            wheel: 0.,
            horizontal: 0.,
        })
    }

    pub fn drag_due(&self, elapsed: Duration) -> bool {
        self.buttons != 0 && elapsed >= Duration::from_millis(200)
    }

    pub fn toggle_return_lock(&mut self) {
        self.return_locked = !self.return_locked;
        self.overshoot = 0.;
    }

    // Match mouseEdge.ts on mixed-scale displays, including negative origins.
    pub fn return_point(&self) -> Option<[f64; 2]> {
        let Route {
            display: [left, top, w, h, scale],
            vertical,
            forward,
            x,
            y,
            ..
        } = self.route;
        if !self.returning {
            return None;
        }
        let (span, across, offset) = if vertical { (h, w, x) } else { (w, h, y) };
        let inset = (16. * scale).min((span / 2.).floor());
        let along = if forward { span - 1. - inset } else { inset };
        let other = (f64::from(offset) / 65535. * (across - 1.)).round();
        Some(if vertical {
            [left + other, top + along]
        } else {
            [left + along, top + other]
        })
    }

    // One coalesced AppKit callback can contain Begin, Change and End. Drain
    // its discrete events now, even if the next background timer is delayed.
    pub fn publish(
        &mut self,
        feed: &Feed,
        dx: f64,
        dy: f64,
        events: Events,
        last: &mut Instant,
    ) -> Result<bool, String> {
        let mut next = self.update(dx, dy, events, last.elapsed())?;
        while let Some(packet) = next {
            *last = Instant::now();
            if !feed.push(packet, self.return_point()) {
                return Ok(false);
            }
            if self.changes.is_empty() && self.strokes.is_empty() && self.gestures.is_empty() {
                break;
            }
            next = self.update(0., 0., Events::default(), Duration::ZERO)?;
        }
        Ok(true)
    }

    pub fn update(
        &mut self,
        dx: f64,
        dy: f64,
        mut events: Events,
        elapsed: Duration,
    ) -> Result<Option<Packet>, String> {
        if self.changes.len() + events.changes.len() > 32
            || self.strokes.len() + events.strokes.len() > 128
        {
            return Err("输入积压，已停止控制。".into());
        }
        self.changes.extend(events.changes);
        for gesture in events.gestures {
            queue_gesture(&mut self.gestures, gesture);
        }
        if self.route.keyboard {
            if self.route.swap {
                for stroke in &mut events.strokes {
                    if stroke.physical {
                        // Explicit mapping overrides the automatic Command/Ctrl
                        // translation performed by the receiving platform.
                        (stroke.ctrl, stroke.meta, stroke.primary) =
                            (stroke.primary, stroke.ctrl, false);
                    }
                }
            }
            self.strokes.extend(events.strokes);
        }
        if self.route.reverse {
            events.wheel = -events.wheel;
            events.horizontal = -events.horizontal;
        }
        self.wheel = (self.wheel + events.wheel).clamp(-8., 8.);
        self.horizontal = (self.horizontal + events.horizontal).clamp(-8., 8.);
        let pixels = events
            .precise
            .then(|| {
                [events.horizontal, events.wheel]
                    .map(|lines| (lines * 40.).round().clamp(-320., 320.) as i16)
            })
            .filter(|delta| *delta != [0, 0]);
        let drag_due = self.drag_due(elapsed);
        let route = &mut self.route;
        let [_, _, w, h, scale] = route.display;
        let (axis, span, delta) = if route.vertical {
            (route.y, h, dy)
        } else {
            (route.x, w, dx)
        };
        let remaining =
            f64::from(if route.forward { axis } else { u16::MAX - axis }) * span / 65535.;
        let outward = if route.forward { -delta } else { delta };
        route.x = (f64::from(route.x) + dx * 65535. / w).round() as u16;
        route.y = (f64::from(route.y) + dy * 65535. / h).round() as u16;
        let axis = if route.vertical { route.y } else { route.x };
        if self.return_locked
            || axis != (if route.forward { 0 } else { u16::MAX })
            || !self.changes.is_empty()
            || outward < 0.
        {
            self.overshoot = 0.;
        } else {
            self.overshoot += (outward - remaining).max(0.);
        }
        self.returning = self.overshoot >= (if self.buttons == 0 { 6. } else { 64. }) * scale;
        let wheel = self.wheel as i8;
        let horizontal = self.horizontal as i8;
        if !self.returning
            && dx == 0.
            && dy == 0.
            && self.changes.is_empty()
            && self.strokes.is_empty()
            && self.gestures.is_empty()
            && pixels.is_none()
            && wheel == 0
            && horizontal == 0
            && !drag_due
        {
            return Ok(None);
        }
        self.wheel -= f64::from(wheel);
        self.horizontal -= f64::from(horizontal);
        let stroke = if self.returning {
            self.buttons = 0;
            None
        } else if let Some((bit, down)) = self.changes.pop_front() {
            if down {
                self.buttons |= bit;
            } else {
                self.buttons &= !bit;
            }
            None
        } else {
            self.strokes.pop_front()
        };
        let gesture = if self.returning {
            Some(Gesture::Cancel)
        } else if stroke.is_none() {
            self.gestures.pop_front()
        } else {
            None
        };
        Ok(Some(Packet {
            x: route.x,
            y: route.y,
            buttons: self.buttons,
            wheel,
            horizontal,
            stroke,
            gesture,
            pixels,
            gesture_keys: false,
            dock_action: None,
        }))
    }
}

#[cfg(test)]
mod tests {
    use super::super::gesture::Swipe;
    use super::*;

    fn route() -> Route {
        Route {
            display: [0., 0., 1920., 1080., 1.],
            vertical: false,
            forward: true,
            x: 512,
            y: 30368,
            keyboard: true,
            reverse: false,
            swap: false,
        }
    }

    fn stroke() -> Stroke {
        Stroke {
            key: "a".into(),
            physical: true,
            primary: false,
            ctrl: false,
            meta: false,
            alt: false,
            shift: false,
        }
    }

    #[test]
    fn crossing_options_reverse_both_scroll_axes_and_swap_only_physical_shortcuts() {
        let mut stream = Stream::new(Route {
            reverse: true,
            swap: true,
            ..route()
        })
        .unwrap();
        let events = Events {
            wheel: 1.25,
            horizontal: -2.5,
            precise: true,
            strokes: vec![
                Stroke {
                    ctrl: true,
                    ..stroke()
                },
                Stroke {
                    primary: true,
                    ..stroke()
                },
                Stroke {
                    primary: true,
                    physical: false,
                    ..stroke()
                },
            ],
            ..Events::default()
        };
        let first = stream.update(0., 0., events, PERIOD).unwrap().unwrap();
        assert_eq!((first.horizontal, first.wheel), (2, -1));
        assert_eq!(first.pixels, Some([100, -50]));
        let first = first.stroke.unwrap();
        assert!(first.meta && !first.primary && !first.ctrl);
        for (ctrl, primary) in [(true, false), (false, true)] {
            let next = stream
                .update(0., 0., Events::default(), PERIOD)
                .unwrap()
                .unwrap()
                .stroke
                .unwrap();
            assert_eq!((next.ctrl, next.primary, next.meta), (ctrl, primary, false));
        }
    }

    #[tokio::test]
    async fn a_background_burst_drains_the_swipe_end_without_another_timer_tick() {
        use super::super::gesture::Phase::*;
        let feed = Feed::default();
        let mut stream = Stream::new(route()).unwrap();
        let mut events = Events::default();
        events.gesture(dock(Begin, 0.));
        events.gesture(dock(Change, 0.5));
        events.gesture(dock(End, 0.5));
        let captured = std::time::Instant::now();
        let mut last = Instant::now();
        assert!(stream.publish(&feed, 0., 0., events, &mut last).unwrap());
        for phase in [Begin, Change, End] {
            let (mut packet, _, at) =
                tokio::time::timeout(PERIOD, feed.next_timed(&Timing::default()))
                    .await
                    .unwrap()
                    .unwrap()
                    .unwrap();
            packet.prepare_gesture(false);
            assert_eq!(
                packet.gesture,
                Some(dock(phase, if phase == Begin { 0. } else { 0.5 }))
            );
            assert!(!feed.confirmed(Swipe::SpaceRight, captured));
            if phase == End {
                feed.confirm(packet.desktop_action().unwrap(), at);
            }
        }
        assert!(feed.confirmed(Swipe::SpaceRight, captured));
        assert!(!feed.confirmed(Swipe::Overview, captured));
        assert!(!feed.confirmed(Swipe::SpaceRight, std::time::Instant::now() + PERIOD));
        assert!(tokio::time::timeout(PERIOD, feed.next()).await.is_err());
    }

    #[tokio::test]
    async fn a_slow_reply_cannot_confirm_the_next_swipe_in_the_same_direction() {
        let feed = Feed::default();
        let mut stream = Stream::new(route()).unwrap();
        let mut last = Instant::now();
        let mut swipe = || {
            let mut events = Events::default();
            events.gesture(Gesture::Swipe {
                action: Swipe::Overview,
            });
            stream.publish(&feed, 0., 0., events, &mut last).unwrap();
        };
        swipe();
        let (_, _, first_at) = feed.next_timed(&Timing::default()).await.unwrap().unwrap();
        tokio::time::sleep(Duration::from_millis(1)).await;
        let second = Instant::now();
        swipe();
        let (_, _, second_at) = feed.next_timed(&Timing::default()).await.unwrap().unwrap();
        feed.confirm(Swipe::Overview, first_at);
        assert!(!feed.confirmed(Swipe::Overview, second));
        feed.confirm(Swipe::Overview, second_at);
        assert!(feed.confirmed(Swipe::Overview, second));
    }

    #[tokio::test]
    async fn relative_moves_and_drags_use_each_delta_once_even_without_polling() {
        let feed = Feed::default();
        let mut stream = Stream::new(route()).unwrap();
        let mut events = Events::default();
        events.changes.push((1, true));
        let motion = |x, y| super::super::motion::quartz_delta([x, y], 2.).unwrap();
        let mut last = Instant::now();
        let [dx, dy] = motion(12., 3.);
        assert!(stream.publish(&feed, dx, dy, events, &mut last).unwrap());
        let [dx, dy] = motion(-12., -3.);
        assert!(
            stream
                .publish(&feed, dx, dy, Events::default(), &mut last)
                .unwrap()
        );
        assert!(
            stream
                .publish(&feed, 0., 0., Events::default(), &mut last)
                .unwrap()
        );
        let (down, _) = feed.next().await.unwrap().unwrap();
        let (back, _) = feed.next().await.unwrap().unwrap();
        assert_eq!(down.buttons, 1);
        assert!(down.x > back.x && down.y > back.y);
        assert_eq!((back.x, back.y), (route().x, route().y));
        assert!(tokio::time::timeout(PERIOD, feed.next()).await.is_err());
        assert!(super::super::motion::quartz_delta([f64::NAN, 0.], 2.).is_none());
    }

    #[tokio::test]
    async fn cancelled_wait_and_coalesced_motion_wake_only_once() {
        use std::sync::{
            Arc,
            atomic::{AtomicUsize, Ordering},
        };
        use std::task::{Context, Wake};
        #[derive(Default)]
        struct Wakes(AtomicUsize);
        impl Wake for Wakes {
            fn wake(self: Arc<Self>) {
                self.0.fetch_add(1, Ordering::Relaxed);
            }
        }

        let feed = Feed::default();
        let old = Arc::new(Wakes::default());
        let active = Arc::new(Wakes::default());
        let waker = Waker::from(active.clone());
        // A select branch lost to a reply. Only the new waiter should wake.
        let stale = Waker::from(old.clone());
        assert!(
            std::pin::pin!(feed.next())
                .poll(&mut Context::from_waker(&stale))
                .is_pending()
        );
        let mut next = std::pin::pin!(feed.next());
        assert!(
            next.as_mut()
                .poll(&mut Context::from_waker(&waker))
                .is_pending()
        );
        let mut state = Stream::new(route()).unwrap();
        for _ in 0..8 {
            let p = state
                .update(5., 0., Events::default(), PERIOD)
                .unwrap()
                .unwrap();
            assert!(feed.push(p, None));
        }
        assert_eq!(old.0.load(Ordering::Relaxed), 0);
        assert_eq!(active.0.load(Ordering::Relaxed), 1);
        assert!(next.await.unwrap().is_some());
        let mut final_wait = std::pin::pin!(feed.next());
        assert!(
            final_wait
                .as_mut()
                .poll(&mut Context::from_waker(&waker))
                .is_pending()
        );
        feed.close(Ok(()));
        assert_eq!(active.0.load(Ordering::Relaxed), 2);
        assert!(final_wait.await.unwrap().is_none());
    }

    #[tokio::test]
    async fn slow_ack_coalesces_motion_without_replaying_missed_ticks() {
        assert_eq!(PERIOD, Duration::from_millis(8));
        let mut state = Stream::new(route()).unwrap();
        let feed = Feed::default();
        let timing = Timing::default();
        let first = state
            .update(5., 0., Events::default(), PERIOD)
            .unwrap()
            .unwrap();
        assert!(feed.push(first, None));
        let (sent, _, _) = feed.next_timed(&timing).await.unwrap().unwrap();
        // Simulate a delayed ACK while 64 more AppKit samples arrive.
        let delay = Duration::from_millis(512);
        for i in 0..64 {
            let p = state
                .update(3., 1., Events::default(), PERIOD)
                .unwrap()
                .unwrap();
            assert!(feed.push(p, None));
            if i == 0 {
                feed.pending.lock().unwrap().motion.as_mut().unwrap().1 -= delay;
            }
        }
        let (latest, _, _) = feed.next_timed(&timing).await.unwrap().unwrap();
        assert_eq!((latest.x, latest.y), (sent.x + 64 * 102, sent.y + 64 * 61));
        assert!(
            tokio::time::timeout(PERIOD, feed.next_timed(&timing))
                .await
                .is_err()
        );
        let stats = timing.finish().unwrap();
        assert_eq!((stats.dequeued, stats.merged_motion), (2, 63));
        assert!(stats.longest_queue >= delay);
    }

    #[tokio::test]
    async fn scroll_burst_keeps_sub_line_pixels_and_never_fills_the_click_queue() {
        let mut state = Stream::new(route()).unwrap();
        let feed = Feed::default();
        let timing = Timing::default();
        // More than 32 precise samples arrive during one delayed reply.
        for i in 0..128 {
            let events = Events {
                wheel: 0.025,
                horizontal: -0.05,
                precise: true,
                changes: if i == 64 { vec![(1, true)] } else { vec![] },
                ..Default::default()
            };
            let packet = state.update(0., 0., events, PERIOD).unwrap().unwrap();
            assert_eq!(packet.pixels, Some([-2, 1]));
            assert!(feed.push(packet, None));
        }
        let mut lines = [0, 0];
        for (buttons, pixels) in [(0, [-128, 64]), (1, [-2, 1]), (1, [-126, 63])] {
            let (p, _, _) = feed.next_timed(&timing).await.unwrap().unwrap();
            assert_eq!((p.buttons, p.pixels), (buttons, Some(pixels)));
            lines[0] += p.horizontal;
            lines[1] += p.wheel;
        }
        assert_eq!(lines, [-6, 3]); // fallback for older and non-Mac peers
        let stats = timing.finish().unwrap();
        assert_eq!((stats.dequeued, stats.merged_motion), (3, 0));
        assert!(tokio::time::timeout(PERIOD, feed.next()).await.is_err());
    }

    #[tokio::test]
    async fn pinch_and_dock_coalesce_only_changes_and_return_cancels_the_gesture() {
        use super::super::gesture::Phase::*;
        let mut state = Stream::new(route()).unwrap();
        let feed = Feed::default();
        let zoom = |phase, delta| Gesture::Zoom { phase, delta };
        let dock = |phase, progress| Gesture::Dock {
            phase,
            motion: 2,
            progress,
            velocity: 0.,
        };
        let mut send = |g| {
            let mut events = Events::default();
            events.gesture(g);
            let packet = state.update(0., 0., events, PERIOD).unwrap().unwrap();
            assert!(feed.push(packet, None));
        };
        send(zoom(Begin, 0.));
        for _ in 0..64 {
            send(zoom(Change, 1. / 128.));
        }
        send(zoom(End, 0.));
        send(dock(Begin, 0.));
        for i in 1..=64 {
            send(dock(Change, -(i as f64) / 128.));
        }
        send(dock(Cancel, 0.));
        for g in [
            zoom(Begin, 0.),
            zoom(Change, 0.5),
            zoom(End, 0.),
            dock(Begin, 0.),
            dock(Change, -0.5),
            dock(Cancel, 0.),
        ] {
            let (p, _) = feed.next().await.unwrap().unwrap();
            assert_eq!(p.gesture, Some(g));
            assert!(p.stroke.is_none());
        }
        let mut events = Events::default();
        events.gesture(zoom(Begin, 0.));
        for _ in 0..200 {
            events.gesture(zoom(Change, 0.001));
        }
        assert_eq!(events.gestures.len(), 2);
        let p = state.update(-500., 0., events, PERIOD).unwrap().unwrap();
        assert_eq!(p.gesture, Some(Gesture::Cancel));
        assert!(state.return_point().is_some());
    }

    fn dock(phase: Phase, progress: f64) -> Gesture {
        Gesture::Dock {
            phase,
            motion: 1,
            progress,
            velocity: 0.,
        }
    }

    #[test]
    fn saturated_sampler_keeps_the_last_dock_change_end_and_discrete_swipe() {
        let mut events = Events::default();
        let swipe = Gesture::Swipe {
            action: Swipe::Overview,
        };
        events.gesture(swipe);
        events.gesture(dock(Phase::Begin, 0.));
        for i in 1..=15 {
            events.gesture(Gesture::SmartZoom);
            events.gesture(dock(Phase::Change, i as f64 / 20.));
        }
        assert_eq!(events.gestures.len(), 32);
        events.gesture(dock(Phase::End, 0.));
        assert_eq!(
            events.gestures,
            [
                swipe,
                dock(Phase::Begin, 0.),
                dock(Phase::Change, 0.75),
                dock(Phase::End, 0.),
            ]
        );
    }

    #[tokio::test]
    async fn slow_ack_keeps_swipes_and_cancellation_through_scroll_pressure_until_return() {
        let mut state = Stream::new(route()).unwrap();
        let feed = Feed::default();
        let swipe = Gesture::Swipe {
            action: Swipe::SpaceRight,
        };
        let mut send = |gesture| {
            let mut events = Events::default();
            if let Some(g) = gesture {
                events.gesture(g);
            } else {
                events.wheel = 1.;
            }
            let packet = state.update(0., 0., events, PERIOD).unwrap().unwrap();
            assert!(feed.push(packet, None));
        };
        for _ in 0..16 {
            send(None);
            send(Some(Gesture::SmartZoom));
        }
        // The swipe arrives at the queue limit. Another full queue follows,
        // this time with a missing offset on the final Dock control record.
        send(Some(swipe));
        send(Some(dock(Phase::Begin, 0.)));
        for i in 1..=15 {
            send(None);
            send(Some(dock(Phase::Change, i as f64 / 20.)));
        }
        send(Some(dock(Phase::End, 0.)));
        send(Some(dock(Phase::Begin, -0.6)));
        send(Some(dock(Phase::Cancel, 0.)));
        for expected in [
            swipe,
            dock(Phase::Begin, 0.),
            dock(Phase::Change, 0.75),
            dock(Phase::End, 0.),
            dock(Phase::Begin, -0.6),
            dock(Phase::Cancel, 0.),
        ] {
            let (p, _) = tokio::time::timeout(PERIOD, feed.next())
                .await
                .unwrap()
                .unwrap()
                .unwrap();
            assert_eq!(p.gesture, Some(expected));
            assert!(!p.gesture_keys);
        }
        send(Some(swipe));
        let packet = state
            .update(-500., 0., Events::default(), PERIOD)
            .unwrap()
            .unwrap();
        assert!(!feed.push(packet, state.return_point()));
        let (p, target) = feed.next().await.unwrap().unwrap();
        assert!(target.is_some());
        assert_eq!(p.gesture, Some(Gesture::Cancel));
    }

    #[tokio::test]
    async fn mixed_gesture_overload_keeps_keys_and_button_transitions() {
        let mut state = Stream::new(route()).unwrap();
        let feed = Feed::default();
        for i in 0..130 {
            let mut events = Events::default();
            match i {
                0 => events.changes.push((1, true)),
                30 => events.strokes.push(stroke()),
                129 => events.changes.push((1, false)),
                n if n % 2 == 0 => events.gesture(Gesture::SmartZoom),
                _ => events.wheel = 1.,
            }
            let packet = state.update(0., 0., events, PERIOD).unwrap().unwrap();
            assert!(feed.push(packet, None));
        }
        let mut actions = vec![];
        while let Ok(Ok(Some((p, _)))) = tokio::time::timeout(PERIOD, feed.next()).await {
            if p.stroke.is_some() || p.buttons == 0 || actions.is_empty() {
                actions.push((p.buttons, p.stroke.is_some()));
            }
        }
        assert_eq!(actions, [(1, false), (1, true), (0, false)]);
    }

    #[tokio::test]
    async fn slow_ack_keeps_click_coordinates_scroll_and_keystrokes_in_order() {
        let mut state = Stream::new(route()).unwrap();
        let feed = Feed::default();
        for events in [
            Events::default(),
            Events {
                changes: vec![(1, true)],
                ..Default::default()
            },
            Events {
                changes: vec![(1, false)],
                ..Default::default()
            },
            Events {
                strokes: vec![stroke()],
                ..Default::default()
            },
            Events {
                wheel: 2.,
                ..Default::default()
            },
            Events::default(),
        ] {
            let p = state.update(3., 0., events, PERIOD).unwrap().unwrap();
            assert!(feed.push(p, None));
        }
        for (i, buttons) in [1, 0, 0, 0, 0].into_iter().enumerate() {
            let (p, target) = feed.next().await.unwrap().unwrap();
            assert_eq!(p.x, 512 + (i as u16 + 2) * 102);
            assert_eq!(p.buttons, buttons);
            assert_eq!(p.stroke.is_some(), i == 2);
            assert_eq!(p.wheel, if i == 3 { 2 } else { 0 });
            assert!(target.is_none());
        }
    }

    #[tokio::test]
    async fn stop_focus_loss_overflow_and_return_discard_pending_input() {
        for result in [Ok(()), Err("失去焦点".to_owned())] {
            let feed = Feed::default();
            let mut state = Stream::new(route()).unwrap();
            let p = state
                .update(2., 0., Events::default(), PERIOD)
                .unwrap()
                .unwrap();
            assert!(feed.push(p, None));
            feed.close(result.clone());
            feed.close(Ok(()));
            assert_eq!(
                feed.next().await.map(|p| p.is_some()),
                result.map(|_| false)
            );
        }
        let mut state = Stream::new(route()).unwrap();
        let feed = Feed::default();
        for i in 0..33 {
            let e = Events {
                strokes: vec![stroke()],
                ..Default::default()
            };
            let p = state.update(0., 0., e, PERIOD).unwrap().unwrap();
            assert_eq!(feed.push(p, None), i < 32);
        }
        assert!(feed.next().await.is_err());
        let feed = Feed::default();
        let p = state
            .update(
                0.,
                0.,
                Events {
                    changes: vec![(1, true)],
                    ..Default::default()
                },
                PERIOD,
            )
            .unwrap()
            .unwrap();
        assert!(feed.push(p, None));
        let end = state
            .update(-200., 0., Events::default(), PERIOD)
            .unwrap()
            .unwrap();
        assert!(!feed.push(end, state.return_point()));
        let (p, target) = feed.next().await.unwrap().unwrap();
        assert_eq!((p.buttons, target), (0, Some([1903., 500.])));
    }

    #[test]
    fn minimized_panel_preserves_click_order_and_normalized_return_point() {
        let mut state = Stream::new(route()).unwrap();
        let events = Events {
            changes: vec![(1, true), (1, false)],
            wheel: 1.5,
            horizontal: -1.,
            strokes: vec![stroke()],
            ..Events::default()
        };
        let press = state
            .update(15., 0., events, Duration::ZERO)
            .unwrap()
            .unwrap();
        assert_eq!(
            (
                press.x,
                press.y,
                press.buttons,
                press.wheel,
                press.horizontal
            ),
            (1024, 30368, 1, 1, -1)
        );
        assert!(press.stroke.is_none());
        let release = state
            .update(0., 0., Events::default(), Duration::ZERO)
            .unwrap()
            .unwrap();
        assert_eq!(release.buttons, 0);
        assert!(release.stroke.is_none());
        let typed = state
            .update(
                0.,
                0.,
                Events {
                    wheel: 0.5,
                    ..Default::default()
                },
                Duration::ZERO,
            )
            .unwrap()
            .unwrap();
        assert_eq!(typed.stroke.unwrap().key, "a");
        assert_eq!(typed.wheel, 1);
        assert_eq!(state.return_point(), None);
        state
            .update(-100., 0., Events::default(), Duration::ZERO)
            .unwrap();
        assert_eq!(state.return_point(), Some([1903., 500.]));
    }

    #[test]
    fn pointer_only_never_sends_text_or_idle_traffic_and_caps_queues() {
        let mut state = Stream::new(Route {
            keyboard: false,
            ..route()
        })
        .unwrap();
        for _ in 0..500 {
            let e = Events {
                strokes: vec![stroke()],
                ..Default::default()
            };
            assert!(
                state
                    .update(0., 0., e, Duration::from_secs(10))
                    .unwrap()
                    .is_none()
            );
        }
        let e = Events {
            changes: vec![(1, true); 33],
            ..Default::default()
        };
        assert!(state.update(0., 0., e, Duration::ZERO).is_err());
        let e = Events {
            strokes: (0..129).map(|_| stroke()).collect(),
            ..Default::default()
        };
        assert!(state.update(0., 0., e, Duration::ZERO).is_err());
    }

    #[test]
    fn drag_uses_keepalives_then_releases_on_deliberate_return() {
        let mut state = Stream::new(Route {
            display: [-2560., -400., 2560., 1600., 2.],
            vertical: true,
            forward: false,
            x: 0,
            y: 65023,
            ..route()
        })
        .unwrap();
        let events = Events {
            changes: vec![(1, true)],
            ..Default::default()
        };
        state.update(0., 0., events, Duration::ZERO).unwrap();
        assert!(
            state
                .update(0., 0., Events::default(), Duration::from_millis(199))
                .unwrap()
                .is_none()
        );
        let keepalive = state
            .update(0., 0., Events::default(), Duration::from_millis(200))
            .unwrap()
            .unwrap();
        assert_eq!(keepalive.buttons, 1);
        state
            .update(0., 60., Events::default(), Duration::ZERO)
            .unwrap();
        assert_eq!(state.return_point(), None);
        let end = state
            .update(
                0.,
                100.,
                Events {
                    strokes: vec![stroke()],
                    ..Default::default()
                },
                Duration::ZERO,
            )
            .unwrap()
            .unwrap();
        assert_eq!(end.buttons, 0);
        assert!(end.stroke.is_none());
        assert_eq!(state.return_point(), Some([-2560., -368.]));
    }

    #[test]
    fn rejects_invalid_displays_and_clamps_large_motion() {
        assert!(
            Stream::new(Route {
                display: [0.; 5],
                ..route()
            })
            .is_err()
        );
        let mut state = Stream::new(route()).unwrap();
        let end = state
            .update(4000., -5000., Events::default(), Duration::ZERO)
            .unwrap()
            .unwrap();
        assert_eq!((end.x, end.y), (65535, 0));
        assert!(state.return_point().is_none());
    }
}
