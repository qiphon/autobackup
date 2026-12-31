//! Only aggregate counters cross the session boundary. No per-frame logging.
use crate::log_event::MouseTiming;
use std::{
    sync::Mutex,
    time::{Duration, Instant},
};

pub(super) enum Source {
    Native,
    Panel,
}

const FRAME: Duration = Duration::from_millis(16);

#[derive(Default)]
struct Session {
    last_motion: Option<Instant>,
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
            if let Some(last) = session.last_motion {
                if at <= last {
                    return;
                }
                // A pause between bursts is not evidence of a missed frame.
                let gap = at - last;
                if gap <= Duration::from_millis(100) {
                    totals.intervals += 1;
                    totals.slow_intervals += u64::from(gap > FRAME);
                }
            }
            session.last_motion = Some(at);
        });
    }

    pub(super) fn reply(&self, elapsed: Duration) {
        self.update(|session| {
            let totals = &mut session.totals;
            totals.requests += 1;
            totals.slow_requests += u64::from(elapsed > FRAME);
            totals.total += elapsed;
            totals.longest = totals.longest.max(elapsed);
        });
    }

    pub(super) fn warp(&self) {
        self.update(|session| session.totals.warps += 1);
    }

    fn finish(&self) -> Option<MouseTiming> {
        Some(self.0.lock().ok()?.take()?.totals)
    }

    #[cfg(target_os = "macos")]
    pub(super) fn report(&self, app: &tauri::AppHandle) {
        if let Some(totals) = self.finish() {
            let app = app.clone();
            tauri::async_runtime::spawn_blocking(move || {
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
