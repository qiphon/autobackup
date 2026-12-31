//! Only aggregate counters cross the session boundary. No per-frame logging.
use crate::log_event::MouseTiming;
use std::{
    sync::Mutex,
    time::{Duration, Instant},
};

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Source {
    Native,
    Panel,
}

const FRAME: Duration = Duration::from_millis(16);

#[derive(Default)]
struct Session {
    last_motion: Option<(Instant, Source)>,
    totals: MouseTiming,
}

pub(super) struct Timing(Mutex<Option<Session>>);

impl Default for Timing {
    fn default() -> Self {
        Self(Mutex::new(Some(Session::default())))
    }
}

impl Timing {
    fn update(&self, f: impl FnOnce(&mut Session)) {
        if let Ok(mut slot) = self.0.lock()
            && let Some(session) = slot.as_mut()
        {
            f(session);
        }
    }

    pub(super) fn motion(&self, at: Instant, kind: Source) {
        self.update(|session| {
            let totals = &mut session.totals;
            match kind {
                Source::Native => totals.native += 1,
                Source::Panel => totals.panel += 1,
            }
            if let Some((last, previous)) = session.last_motion {
                if at <= last {
                    return;
                }
                // A pause between bursts is not evidence of a missed frame.
                let gap = at - last;
                if gap <= Duration::from_millis(100) {
                    if previous == kind {
                        match kind {
                            Source::Native => totals.native_gap.observe(gap),
                            Source::Panel => totals.panel_gap.observe(gap),
                        }
                    }
                    totals.intervals += 1;
                    totals.slow_intervals += u64::from(gap > FRAME);
                }
            }
            session.last_motion = Some((at, kind));
        });
    }

    pub(super) fn delivery(&self, timestamp_ns: u64, now_ns: u64) {
        if timestamp_ns == 0 || timestamp_ns > now_ns {
            return;
        }
        let elapsed = Duration::from_nanos(now_ns - timestamp_ns);
        self.update(|session| {
            let totals = &mut session.totals;
            totals.deliveries += 1;
            totals.slow_delivery += u64::from(elapsed > FRAME);
            totals.longest_delivery = totals.longest_delivery.max(elapsed);
        });
    }

    pub(super) fn entry(&self, active: Option<bool>) {
        self.update(|s| s.totals.entered_active = active);
    }

    pub(super) fn mouse_tap(&self, enabled: bool) {
        self.update(|s| s.totals.mouse_tap = Some(enabled));
    }

    pub(super) fn panel_poll(&self) {
        self.update(|s| s.totals.panel_polls += 1);
    }

    pub(super) fn pinned(&self, success: bool) {
        self.update(|s| s.totals.pinned = Some(success));
    }

    pub(super) fn activation(&self, active: bool) {
        self.update(|session| {
            session.totals.foreground |= active;
            session.totals.background |= !active;
        });
    }

    pub(super) fn qos_failed(&self) {
        self.update(|session| session.totals.qos_failures += 1);
    }

    pub(super) fn tap_timeout(&self) {
        self.update(|session| session.totals.tap_timeouts += 1);
    }

    pub(super) fn tap_disabled(&self) {
        self.update(|session| session.totals.tap_disabled += 1);
    }

    pub(super) fn queued(&self, elapsed: Duration, merged_motion: u64) {
        self.update(|session| {
            let totals = &mut session.totals;
            totals.send_queue.observe(elapsed);
            totals.dequeued += 1;
            totals.slow_queue += u64::from(elapsed > FRAME);
            totals.longest_queue = totals.longest_queue.max(elapsed);
            totals.merged_motion += merged_motion;
        });
    }

    pub(super) fn reply(&self, elapsed: Duration) {
        self.update(|session| {
            let totals = &mut session.totals;
            totals.round_trip.observe(elapsed);
            totals.requests += 1;
            totals.slow_requests += u64::from(elapsed > FRAME);
            totals.total += elapsed;
            totals.longest = totals.longest.max(elapsed);
        });
    }

    pub(super) fn streaming(&self) {
        self.update(|s| s.totals.streaming = true);
    }

    pub(super) fn warp(&self) {
        self.update(|session| session.totals.warps += 1);
    }

    pub(super) fn finish(&self) -> Option<MouseTiming> {
        Some(self.0.lock().ok()?.take()?.totals)
    }

    #[cfg(target_os = "macos")]
    pub(super) fn report(&self, app: &tauri::AppHandle) {
        if let Some(mut totals) = self.finish() {
            let app = app.clone();
            tauri::async_runtime::spawn_blocking(move || {
                // Keep TCC queries off the input and application threads.
                totals.permissions = Some(super::quartz::permissions());
                if let Ok(dir) = crate::system_log::directory(&app) {
                    totals.record(&dir);
                }
            });
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn counts_motion_sources_and_skips_idle_or_out_of_order_samples() {
        let timing = Timing::default();
        let start = Instant::now();
        for ms in [0, 8, 25, 5000, 4999, 5016] {
            timing.motion(start + Duration::from_millis(ms), Source::Native);
        }
        timing.motion(start + Duration::from_millis(5037), Source::Panel);
        timing.warp();
        let stats = timing.finish().unwrap();
        assert_eq!((stats.native, stats.panel, stats.warps), (6, 1, 1));
        assert_eq!((stats.intervals, stats.slow_intervals), (4, 2));
    }

    #[test]
    fn entry_records_external_focus_even_if_panel_later_activates() {
        let timing = Timing::default();
        timing.entry(Some(false));
        timing.activation(true);
        timing.mouse_tap(false);
        timing.panel_poll();
        timing.pinned(true);
        let stats = timing.finish().unwrap();
        assert_eq!(stats.entered_active, Some(false));
        assert!(stats.foreground && !stats.background);
        assert_eq!(stats.mouse_tap, Some(false));
        assert_eq!(stats.panel_polls, 1);
        assert_eq!(stats.pinned, Some(true));
    }

    #[test]
    fn quartz_delivery_ignores_invalid_timestamps_and_includes_long_stalls() {
        let timing = Timing::default();
        for ns in [0, 400_000_001, 384_000_000, 1_000_000] {
            timing.delivery(ns, 400_000_000);
        }
        let totals = timing.finish().unwrap();
        assert_eq!((totals.deliveries, totals.slow_delivery), (2, 1));
        assert_eq!(totals.longest_delivery, Duration::from_millis(399));
    }

    #[test]
    fn tap_interruptions_and_queue_waits_are_independent_of_motion_and_replies() {
        let timing = Timing::default();
        timing.activation(false);
        timing.activation(true);
        timing.qos_failed();
        timing.tap_timeout();
        timing.tap_timeout();
        timing.tap_disabled();
        for (ms, merged) in [(16, 0), (90, 8), (17, 2)] {
            timing.queued(Duration::from_millis(ms), merged);
        }
        let stats = timing.finish().unwrap();
        assert!(stats.foreground && stats.background);
        assert_eq!(stats.qos_failures, 1);
        assert_eq!((stats.tap_timeouts, stats.tap_disabled), (2, 1));
        assert_eq!((stats.dequeued, stats.slow_queue), (3, 2));
        assert_eq!(stats.longest_queue, Duration::from_millis(90));
        assert_eq!(stats.merged_motion, 10);
        assert_eq!((stats.intervals, stats.requests), (0, 0));
    }

    #[test]
    fn long_requests_are_included_and_the_session_reports_only_once() {
        let timing = Timing::default();
        for ms in [2, 16, 17, 450] {
            timing.reply(Duration::from_millis(ms));
        }
        let stats = timing.finish().unwrap();
        assert_eq!((stats.requests, stats.slow_requests), (4, 2));
        assert_eq!(stats.total.as_millis(), 485);
        assert_eq!(stats.longest.as_millis(), 450);
        timing.reply(Duration::from_millis(2));
        assert!(timing.finish().is_none());
    }
}
