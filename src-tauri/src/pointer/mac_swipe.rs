// One decoder per crossing. Both the Quartz tap and the panel can report
// the same hand. Prefer the system gesture, including its cancellation.
use super::{
    gesture::{Gesture, Phase, Swipe, dock_frame},
    mac_contacts::Contacts,
};
use std::time::{Duration, Instant};

#[derive(Default)]
pub(super) struct Swipes {
    active: Option<(u8, f64)>,
    contacts: Contacts,
    fingers: usize,
    lifted: bool,
    last_event: Option<Instant>,
    finished: Option<Instant>,
}

pub(super) fn phase(primary: i64, alternate: i64) -> Phase {
    let flags = if primary & 15 != 0 {
        primary
    } else {
        alternate
    };
    match flags {
        f if f & 8 != 0 => Phase::Cancel,
        f if f & 4 != 0 => Phase::End,
        f if f & 1 != 0 => Phase::Begin,
        _ => Phase::Change,
    }
}

impl Swipes {
    pub(super) fn reset(&mut self) {
        *self = Self::default();
    }

    fn advance(&mut self) {
        // Match the receiver's Dock timeout if both lift and End were lost.
        if self
            .last_event
            .is_some_and(|at| at.elapsed() >= Duration::from_secs(3))
        {
            self.reset();
        }
        self.last_event = Some(Instant::now());
    }

    fn recent(&self) -> bool {
        // Only debounce unpaired tails. A new Begin/Change always wins.
        self.finished
            .is_some_and(|t| t.elapsed() < Duration::from_millis(150))
    }

    pub(super) fn cancel_contacts(&mut self) {
        if self.fingers > 0 {
            self.contacts.cancel();
        }
    }

    pub(super) fn touches(
        &mut self,
        points: &[(usize, f64, f64)],
        cancelled: bool,
    ) -> Option<Gesture> {
        self.advance();
        if points.is_empty() {
            // A Dock End can still arrive after lift with the motion omitted.
            self.lifted = true;
            self.fingers = 0;
        } else {
            if self.lifted {
                // Only a new hand retires the old one without an End.
                self.active = None;
                self.finished = None;
                self.lifted = false;
            }
            self.fingers = self.fingers.max(points.len());
        }
        if cancelled || self.active.is_some() {
            self.contacts.cancel();
        }
        let action = self.contacts.frame(points)?;
        if self.recent() {
            return None;
        }
        self.finished = Some(Instant::now());
        Some(Gesture::Swipe { action })
    }

    pub(super) fn appkit(
        &mut self,
        fingers: usize,
        dx: f64,
        dy: f64,
        cancelled: bool,
    ) -> Option<Gesture> {
        self.advance();
        // The discrete NSEvent may contain only the last fingers to lift.
        let fingers = self.fingers.max(fingers);
        if cancelled {
            self.cancel_contacts();
            self.active = None;
            self.finished = Some(Instant::now());
            return None;
        }
        if self.active.is_some() || self.recent() || !dx.is_finite() || !dy.is_finite() {
            return None;
        }
        let action = if dx.abs() > dy.abs() {
            match fingers {
                // Preserve AppKit's back/forward navigation without evidence of a desktop swipe.
                0 | 2 => {
                    return Some(if dx > 0. {
                        Gesture::Back
                    } else {
                        Gesture::Forward
                    });
                }
                // AppKit reports positive deltaX for a leftward swipe.
                3 | 4 => {
                    if dx > 0. {
                        Swipe::SpaceRight
                    } else {
                        Swipe::SpaceLeft
                    }
                }
                _ => return None,
            }
        } else if dy.abs() > dx.abs() && matches!(fingers, 0 | 3 | 4) {
            if dy > 0. {
                Swipe::Overview
            } else {
                Swipe::AppWindows
            }
        } else {
            return None;
        };
        self.cancel_contacts();
        self.finished = Some(Instant::now());
        Some(Gesture::Swipe { action })
    }

    pub(super) fn dock(
        &mut self,
        phase: Phase,
        motion: u8,
        mut progress: f64,
        velocity: f64,
        modern: bool,
    ) -> Option<Gesture> {
        self.advance();
        let previous = self.active.take().filter(|_| phase != Phase::Begin);
        let terminal = matches!(phase, Phase::End | Phase::Cancel);
        if terminal && previous.is_none() && self.recent() {
            return None;
        }
        // Incomplete control markers have no claim on the contact stream.
        let axis = previous.map(|p| p.0).unwrap_or(motion);
        if !(1..=4).contains(&axis) || !progress.is_finite() || !velocity.is_finite() {
            return previous.map(|_| Gesture::Cancel);
        }
        if previous.is_none() && phase == Phase::End && progress == 0. {
            return None;
        }
        self.cancel_contacts();
        if terminal {
            self.finished = Some(Instant::now());
        }
        if terminal && motion != 0 && previous.is_some_and(|p| p.0.min(3) != motion.min(3)) {
            // Never reuse progress across conflicting axes.
            return Some(Gesture::Cancel);
        }
        if !terminal {
            self.active = Some((axis, progress));
            if previous.is_none() {
                self.lifted = false;
            }
        } else if phase == Phase::End
            && progress == 0.
            && let Some((_, last)) = previous
        {
            // Save the most recent absolute sample, even a reversal to zero.
            progress = last;
        }
        Some(dock_frame(phase, axis, progress, velocity, modern))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn moved_hand(s: &mut Swipes) {
        s.touches(&[(1, 0.2, 0.2), (2, 0.3, 0.2), (3, 0.4, 0.2)], false);
        s.touches(&[(1, 0.2, 0.6), (2, 0.3, 0.6), (3, 0.4, 0.6)], false);
    }

    const UP: Gesture = Gesture::Swipe {
        action: Swipe::Overview,
    };

    #[test]
    fn lost_dock_end_does_not_capture_the_next_hand() {
        let mut s = Swipes::default();
        s.dock(Phase::Begin, 1, 0.5, 0., false);
        assert_eq!(s.touches(&[], false), None);
        moved_hand(&mut s);
        assert_eq!(s.touches(&[], false), Some(UP));
        s.dock(Phase::Begin, 2, -0.4, 0., false);
        s.reset();
        moved_hand(&mut s);
        assert_eq!(s.touches(&[], false), Some(UP));
        s.dock(Phase::Change, 1, 0.5, 0., false);
        s.last_event = Some(Instant::now() - Duration::from_secs(4));
        moved_hand(&mut s);
        assert_eq!(s.touches(&[], false), Some(UP));
    }

    #[test]
    fn incomplete_markers_do_not_steal_contacts_but_late_dock_end_can_finish() {
        let mut s = Swipes::default();
        moved_hand(&mut s);
        for phase in [Phase::Begin, Phase::Change, Phase::End] {
            assert_eq!(s.dock(phase, 0, 0., 0., false), None);
        }
        assert_eq!(s.dock(Phase::End, 2, 0., 0., false), None);
        assert_eq!(s.dock(Phase::End, 2, f64::NAN, 0., false), None);
        assert_eq!(s.appkit(3, 0., 0., false), None);
        assert_eq!(s.touches(&[], false), Some(UP));
        s.dock(Phase::Begin, 2, -0.5, 0., false);
        assert_eq!(s.touches(&[], false), None);
        let end = s.dock(Phase::End, 0, 0., 0., false).unwrap();
        assert_eq!(end.dock_action(), Some(Swipe::Overview));
    }

    #[test]
    fn appkit_swipes_recognize_desktops_without_hijacking_two_finger_navigation() {
        for count in [3, 4] {
            for (x, y, action) in [
                (1., 0., Swipe::SpaceRight),
                (-1., 0., Swipe::SpaceLeft),
                (0., 1., Swipe::Overview),
                (0., -1., Swipe::AppWindows),
            ] {
                let mut s = Swipes::default();
                assert_eq!(
                    s.appkit(count, x, y, false),
                    Some(Gesture::Swipe { action })
                );
            }
        }
        for count in [0, 2] {
            let mut s = Swipes::default();
            assert_eq!(s.appkit(count, 1., 0., false), Some(Gesture::Back));
            assert_eq!(s.appkit(count, -1., 0., false), Some(Gesture::Forward));
        }
        let mut s = Swipes::default();
        assert_eq!(s.appkit(2, 0., 1., false), None);
        assert_eq!(s.appkit(5, 0., 1., false), None);
        assert_eq!(s.appkit(3, 0., 0., false), None);
        assert_eq!(s.appkit(4, f64::NAN, 0., false), None);
        moved_hand(&mut s);
        assert_eq!(s.appkit(0, 0., 1., false), Some(UP));
        assert_eq!(s.touches(&[], false), None);
        s.touches(&[(1, 0.3, 0.2), (2, 0.4, 0.2), (3, 0.5, 0.2)], false);
        s.touches(&[(1, 0.1, 0.2), (2, 0.2, 0.2), (3, 0.3, 0.2)], false);
        s.touches(&[(1, 0.1, 0.2), (2, 0.2, 0.2)], false);
        assert_eq!(
            s.appkit(0, 1., 0., false),
            Some(Gesture::Swipe {
                action: Swipe::SpaceRight
            })
        );
        assert_eq!(s.touches(&[], false), None);
    }

    #[test]
    fn appkit_and_dock_commit_once_in_either_order_and_honor_cancellation() {
        for direction in [-1., 1.] {
            let mut s = Swipes::default();
            assert!(s.appkit(3, 0., direction, false).is_some());
            assert_eq!(s.dock(Phase::End, 2, -direction, 0., false), None);
            for _ in 0..2 {
                s.dock(Phase::Begin, 2, 0., 0., false);
                assert_eq!(s.appkit(4, 0., direction, false), None);
                let end = s.dock(Phase::End, 2, -direction, 0., false).unwrap();
                assert!(end.dock_action().is_some());
                assert_eq!(s.appkit(3, 0., direction, false), None);
            }
        }
        let mut s = Swipes::default();
        moved_hand(&mut s);
        assert_eq!(s.appkit(3, 0., 1., true), None);
        assert_eq!(s.touches(&[], false), None);
        assert_eq!(s.dock(Phase::End, 2, -0.5, 0., false), None);
        s.dock(Phase::Begin, 2, -0.5, 0., false);
        s.dock(Phase::Cancel, 2, -0.5, 0., false);
        assert_eq!(s.appkit(3, 0., 1., false), None);
        s.dock(Phase::Begin, 2, -0.5, 0., false);
        assert_eq!(s.appkit(3, 0., 1., true), None);
        assert_eq!(s.dock(Phase::End, 2, -0.5, 0., false), None);
    }

    #[test]
    fn decode_phase_and_inherit_only_current_motion() {
        assert_eq!(phase(0, 1), Phase::Begin);
        assert_eq!(phase(0, 0), Phase::Change);
        assert_eq!(phase(2, 4), Phase::Change);
        assert_eq!(phase(0, 4), Phase::End);
        assert_eq!(phase(12, 0), Phase::Cancel);
        let mut s = Swipes::default();
        s.dock(Phase::Change, 2, 0.7, 0., true);
        let end = s.dock(Phase::End, 0, 0., 0., true).unwrap();
        assert_eq!(end.dock_action(), Some(Swipe::Overview));
        assert_eq!(s.dock(Phase::End, 2, 0.7, 0., true), None);
        s.dock(Phase::Begin, 1, 0.5, 0., false);
        s.dock(Phase::Change, 0, 0., 0., false);
        assert_eq!(
            s.dock(Phase::End, 0, 0., 0., false).unwrap().dock_action(),
            None
        );
    }

    #[test]
    fn system_dock_wins_over_contacts_even_on_cancel() {
        for terminal in [Phase::End, Phase::Cancel] {
            let mut s = Swipes::default();
            s.touches(&[(1, 0.2, 0.2), (2, 0.3, 0.2), (3, 0.4, 0.2)], false);
            s.touches(&[(1, 0.2, 0.6), (2, 0.3, 0.6), (3, 0.4, 0.6)], false);
            s.dock(Phase::Begin, 2, 0., 0., false);
            let result = s.dock(terminal, 0, -0.5, 0., false).unwrap();
            assert_eq!(
                result.dock_action(),
                (terminal == Phase::End).then_some(Swipe::Overview)
            );
            assert_eq!(s.touches(&[], false), None);
        }
    }

    #[test]
    fn touch_only_swipe_is_not_repeated_by_late_system_end() {
        let mut s = Swipes::default();
        s.touches(&[(1, 0.2, 0.2), (2, 0.3, 0.2), (3, 0.4, 0.2)], false);
        s.touches(&[(1, 0.2, 0.6), (2, 0.3, 0.6), (3, 0.4, 0.6)], false);
        assert_eq!(
            s.touches(&[], false),
            Some(Gesture::Swipe {
                action: Swipe::Overview
            })
        );
        assert_eq!(s.dock(Phase::End, 2, -0.5, 0., false), None);
    }
}
