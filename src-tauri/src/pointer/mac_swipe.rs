// One decoder per crossing. Both the Quartz tap and the panel can report
// the same hand. Prefer the system gesture, including its cancellation.
use super::{
    gesture::{Gesture, Phase, dock_frame},
    mac_contacts::Contacts,
};
use std::time::{Duration, Instant};

#[derive(Default)]
pub(super) struct Swipes {
    active: Option<(u8, f64)>,
    contacts: Contacts,
    touching: bool,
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
    fn recent(&self) -> bool {
        // Only debounce unpaired tails. A new Begin/Change always wins.
        self.finished
            .is_some_and(|t| t.elapsed() < Duration::from_millis(150))
    }

    pub(super) fn cancel_contacts(&mut self) {
        if self.touching {
            self.contacts.cancel();
        }
    }

    pub(super) fn touches(
        &mut self,
        points: &[(usize, f64, f64)],
        cancelled: bool,
    ) -> Option<Gesture> {
        self.touching = !points.is_empty();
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

    pub(super) fn dock(
        &mut self,
        phase: Phase,
        motion: u8,
        mut progress: f64,
        velocity: f64,
        modern: bool,
    ) -> Option<Gesture> {
        self.cancel_contacts();
        let previous = self.active.take().filter(|_| phase != Phase::Begin);
        let terminal = matches!(phase, Phase::End | Phase::Cancel);
        if terminal && previous.is_none() && self.recent() {
            return None;
        }
        if terminal {
            self.finished = Some(Instant::now());
        }
        if terminal && motion != 0 && previous.is_some_and(|p| p.0.min(3) != motion.min(3)) {
            // Never reuse progress across conflicting axes.
            return Some(Gesture::Cancel);
        }
        let motion = previous.map(|p| p.0).unwrap_or(motion);
        if !(1..=4).contains(&motion) || !progress.is_finite() || !velocity.is_finite() {
            return previous.map(|_| Gesture::Cancel);
        }
        if !terminal {
            self.active = Some((motion, progress));
        } else if phase == Phase::End
            && progress == 0.
            && let Some((_, last)) = previous
        {
            // Save the most recent absolute sample, even a reversal to zero.
            progress = last;
        }
        Some(dock_frame(phase, motion, progress, velocity, modern))
    }
}

#[cfg(test)]
mod tests {
    use super::super::gesture::Swipe;
    use super::*;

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
