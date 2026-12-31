// AppKit uses points. Positions here are offsets from the panel centre with
// positive Y down, matching NSEvent's movement deltas. Scale at output only.
type Sample = ([f64; 2], bool);
const STILL: Sample = ([0., 0.], false);

pub(super) struct PanelMotion {
    center: [f64; 2],
    last: Option<[f64; 2]>,
    cutoff: f64,
    last_event: f64,
}

impl PanelMotion {
    pub fn new(size: [f64; 2]) -> Self {
        Self {
            center: size.map(|v| v * 0.5),
            last: None,
            cutoff: 0.,
            last_event: 0.,
        }
    }

    pub fn rebase(&mut self, uptime: f64) {
        self.last = None;
        self.cutoff = uptime;
        self.last_event = uptime;
    }

    pub fn offset(&self, x: f64, y: f64) -> [f64; 2] {
        [x - self.center[0], self.center[1] - y]
    }

    pub fn outside(&self, point: [f64; 2]) -> bool {
        point[0].abs() >= self.center[0] * 0.8 || point[1].abs() >= self.center[1] * 0.8
    }

    pub fn event(&mut self, at: f64, point: [f64; 2], delta: [f64; 2]) -> Sample {
        if !at.is_finite() || at <= self.cutoff || !delta.into_iter().all(f64::is_finite) {
            return STILL;
        }
        if !self.landed() && self.outside(point) {
            // An old edge readback must not postpone the warp timeout.
            return STILL;
        }
        self.last_event = at;
        // Only the first event can contain the warp in deltaX/Y. Use its
        // landing position instead. Later deltas work even with a pinned cursor.
        self.sample(point, if self.last.is_none() { point } else { delta })
    }

    // A non-activating panel may temporarily stop receiving MouseMoved.
    // Never compete with the normal event stream or a detached cursor.
    pub fn needs_poll(&self, uptime: f64) -> bool {
        uptime - self.last_event >= 0.016
    }

    pub fn poll(&mut self, uptime: f64, point: [f64; 2]) -> Sample {
        let last = self.last.unwrap_or([0., 0.]);
        // A rounded screen coordinate can differ from a window coordinate
        // by half a point, especially on odd-sized Retina displays.
        if (0..2).all(|axis| (last[axis] - point[axis]).abs() <= 0.5) {
            return STILL;
        }
        // A queued NSEvent from before this read is already accounted for.
        self.cutoff = uptime;
        self.sample(point, [point[0] - last[0], point[1] - last[1]])
    }

    fn sample(&mut self, point: [f64; 2], delta: [f64; 2]) -> Sample {
        if !point.into_iter().all(f64::is_finite) || (self.last.is_none() && self.outside(point)) {
            return STILL;
        }
        self.last = Some(point);
        (delta, self.outside(point))
    }

    pub fn stalled(&self, point: [f64; 2], elapsed: std::time::Duration) -> bool {
        !self.landed() && self.outside(point) && elapsed >= std::time::Duration::from_millis(64)
    }

    pub fn landed(&self) -> bool {
        self.last.is_some()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn stalled_warp_expires_even_without_motion_events() {
        let mut motion = PanelMotion::new([700., 500.]);
        motion.rebase(1.);
        let edge = [349., 0.];
        for ms in 0..64 {
            assert!(!motion.stalled(edge, std::time::Duration::from_millis(ms)));
            assert_eq!(motion.poll(1. + ms as f64 / 1000., edge), STILL);
        }
        assert!(motion.stalled(edge, std::time::Duration::from_millis(64)));
    }

    #[test]
    fn stale_events_cannot_hide_a_stalled_warp_or_make_idle_retina_moves() {
        let mut motion = PanelMotion::new([701., 501.]);
        motion.rebase(1.);
        for i in 1..=8 {
            let at = 1. + i as f64 * 0.008;
            assert_eq!(motion.event(at, [349., 0.], [1., 0.]), STILL);
        }
        assert!(motion.needs_poll(1.065));
        assert!(motion.stalled([349., 0.], std::time::Duration::from_millis(65)));
        assert_eq!(motion.poll(1.07, [0.5, -0.5]), STILL);
        assert_eq!(motion.event(1.08, [1., 1.], [-348., 1.]), ([1., 1.], false));
        assert_eq!(motion.poll(1.14, [1.5, 0.5]), STILL);
    }

    #[test]
    fn motion_events_and_timer_share_one_anchor_through_repeated_warps() {
        let mut motion = PanelMotion::new([700., 500.]);
        for (i, delta) in [[290., 0.], [-290., 0.], [0., 210.], [0., -210.]]
            .into_iter()
            .enumerate()
        {
            let t = i as f64;
            motion.rebase(t);
            assert_eq!(motion.event(t + 0.01, [0., 0.], delta), STILL);
            assert_eq!(motion.event(t + 0.02, delta, delta), (delta, true));
            motion.rebase(t + 0.021);
            assert_eq!(motion.poll(t + 0.04, delta), STILL);
            assert_eq!(motion.poll(t + 0.05, [1., -1.]), ([1., -1.], false));
            assert_eq!(motion.poll(t + 0.06, [1., -1.]), STILL);
            assert_eq!(
                motion.event(t + 0.07, [0., 0.], [-1., 1.]),
                ([-1., 1.], false)
            );
        }
    }

    #[test]
    fn warp_and_queued_events_never_pull_the_pointer_back_across_the_edge() {
        let mut motion = PanelMotion::new([700., 500.]);
        motion.rebase(10.);
        assert_eq!(motion.offset(352., 253.), [2., -3.]);
        // A stale move and a post-warp event whose delta includes the warp.
        assert_eq!(motion.event(9.999, [290., 0.], [2., 0.]), STILL);
        assert_eq!(
            motion.event(10.01, [2., -3.], [-288., -3.]),
            ([2., -3.], false)
        );
        assert_eq!(
            motion.event(10.02, [290., 0.], [288., 3.]),
            ([288., 3.], true)
        );
        motion.rebase(10.021);
        assert_eq!(motion.event(10.020, [290., 0.], [288., 3.]), STILL);
        assert_eq!(motion.event(10.022, [0., 0.], [-290., 0.]), STILL);
        assert_eq!(motion.event(10.025, [1., 2.], [1., 2.]), ([1., 2.], false));
    }

    #[test]
    fn detached_mouse_uses_each_movement_even_though_the_cursor_stays_put() {
        let mut motion = PanelMotion::new([1440., 900.]);
        motion.rebase(0.);
        assert_eq!(motion.event(0.002, [0., 0.], [-710., 0.]), STILL);
        for i in 1..=1000 {
            let at = i as f64 / 100.;
            assert_eq!(
                motion.event(at, [0., 0.], [2.5, -0.5]),
                ([2.5, -0.5], false)
            );
            assert!(!motion.needs_poll(at + 0.005));
        }
    }

    #[test]
    fn timer_recovery_does_not_repeat_delayed_events_or_swallow_the_next_move() {
        let mut motion = PanelMotion::new([1440., 900.]);
        motion.rebase(1.);
        assert_eq!(motion.event(1.01, [3., 0.], [3., 0.]), ([3., 0.], false));
        assert!(!motion.needs_poll(1.025));
        assert!(motion.needs_poll(1.026));
        assert_eq!(motion.poll(1.026, [10., -3.]), ([7., -3.], false));
        assert_eq!(motion.event(1.025, [10., -3.], [7., -3.]), STILL);
        assert_eq!(motion.event(1.027, [11., -2.], [1., 1.]), ([1., 1.], false));
        assert_eq!(motion.poll(1.15, [11., -2.]), STILL);
    }

    #[test]
    fn larger_capture_area_only_rebases_near_the_real_edge() {
        let mut motion = PanelMotion::new([1440., 900.]);
        motion.rebase(0.);
        for x in 1..576 {
            assert_eq!(
                motion.event(x as f64, [x as f64, 0.], [1., 0.]),
                ([1., 0.], false)
            );
        }
        assert_eq!(motion.event(576., [576., 0.], [1., 0.]), ([1., 0.], true));
        assert_eq!(motion.event(577., [0., 0.], [f64::NAN, 1.]), STILL);
    }
}
