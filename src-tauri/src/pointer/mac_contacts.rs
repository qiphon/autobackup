// NSTouch frames contain all active contacts in arbitrary order, in normalized
// trackpad coordinates with the origin at the bottom left. Keep identities local.
use super::gesture::Swipe;

type Touch = (usize, f64, f64);

#[derive(Default)]
pub(super) struct Contacts {
    origin: Vec<Touch>,
    candidate: Option<Swipe>,
    lifting: bool,
}

impl Contacts {
    pub(super) fn cancel(&mut self) {
        self.lifting = true;
        self.origin.clear();
        self.candidate = None;
    }

    pub(super) fn frame(&mut self, touches: &[Touch]) -> Option<Swipe> {
        let n = touches.len();
        if n == 0 {
            self.origin.clear();
            self.lifting = false;
            return self.candidate.take();
        }
        if n > 4
            || touches.iter().enumerate().any(|(i, &(id, x, y))| {
                !(0.0..=1.0).contains(&x)
                    || !(0.0..=1.0).contains(&y)
                    || touches[..i].iter().any(|t| t.0 == id)
            })
        {
            self.cancel();
            return None;
        }

        // Freeze the final full frame on first lift. Until the last lift the
        // remaining contacts may disappear, but none may join or return.
        let previous = self.origin.len();
        self.origin.retain(|t| touches.iter().any(|p| p.0 == t.0));
        if self.origin.len() != n.min(previous) || (self.lifting && n > previous) {
            self.cancel();
        } else if self.lifting || n < previous {
            self.lifting = true;
        } else if n > previous {
            self.origin.clear();
            self.origin.extend_from_slice(touches);
            self.candidate = None;
        } else if n >= 3 {
            self.candidate = self.direction(touches);
        }
        None
    }

    fn direction(&self, touches: &[Touch]) -> Option<Swipe> {
        let mut deltas = [(0., 0.); 4];
        let (mut dx, mut dy) = (0., 0.);
        for (i, &(id, x, y)) in touches.iter().enumerate() {
            let &(_, start_x, start_y) = self.origin.iter().find(|t| t.0 == id)?;
            deltas[i] = (x - start_x, y - start_y);
            dx += x - start_x;
            dy += y - start_y;
        }
        dx /= touches.len() as f64;
        dy /= touches.len() as f64;
        let major = dx.abs().max(dy.abs());
        if major < 0.12 || major < 1.4 * dx.abs().min(dy.abs()) {
            return None;
        }
        // A swipe translates the hand. Reject pinch/rotation and stationary
        // fingers by comparing each displacement to the hand's displacement.
        if deltas[..touches.len()]
            .iter()
            .any(|&(x, y)| (x - dx).hypot(y - dy) > 0.055)
        {
            return None;
        }
        Some(if dx.abs() > dy.abs() {
            if dx < 0. {
                Swipe::SpaceRight
            } else {
                Swipe::SpaceLeft
            }
        } else if dy > 0. {
            Swipe::Overview
        } else {
            Swipe::AppWindows
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn hand(n: usize, dx: f64, dy: f64) -> Vec<(usize, f64, f64)> {
        (0..n)
            .map(|id| (id, 0.3 + 0.1 * id as f64 + dx, 0.5 + dy))
            .collect()
    }

    #[test]
    fn mac_coordinates_and_reordered_staggered_placement_and_lift() {
        let mut pad = Contacts::default();
        for n in [3, 4] {
            for (x, y, action) in [
                (0.02, 0.20, Swipe::Overview),
                (0., -0.25, Swipe::AppWindows),
                (-0.2, -0.01, Swipe::SpaceRight),
                (0.2, 0., Swipe::SpaceLeft),
            ] {
                for count in 1..=n {
                    assert_eq!(pad.frame(&hand(count, 0., 0.)), None);
                }
                let mut moved = hand(n, x, y);
                moved[0].1 += 0.015;
                moved.reverse();
                for count in (1..=n).rev() {
                    assert_eq!(pad.frame(&moved[..count]), None);
                }
                assert_eq!(pad.frame(&[]), Some(action));
                assert_eq!(pad.frame(&[]), None);
            }
        }
    }

    #[test]
    fn no_scroll_short_diagonal_or_retracted_swipes() {
        for (n, x, y) in [(2, 0.2, 0.), (5, 0., 0.25), (3, 0., 0.04), (4, 0.2, 0.2)] {
            let mut pad = Contacts::default();
            pad.frame(&hand(n, 0., 0.));
            pad.frame(&hand(n, 0., 0.25));
            pad.frame(&hand(n, x, y));
            assert_eq!(pad.frame(&[]), None);
        }
    }

    #[test]
    fn rejects_pinch_rotation_and_a_stationary_finger_even_during_translation() {
        for (dx, dy) in [(0.11, 0.), (0., 0.12), (0.2, 0.)] {
            let mut pad = Contacts::default();
            let mut moved = hand(3, 0.2, 0.);
            moved[0].1 -= dx;
            moved[0].2 -= dy;
            moved[2].1 += dx;
            moved[2].2 += dy;
            pad.frame(&hand(3, 0., 0.));
            pad.frame(&moved);
            assert_eq!(pad.frame(&[]), None);
        }
    }

    #[test]
    fn cancellation_extra_or_replaced_contacts_suppress_until_every_finger_lifts() {
        for case in 0..7 {
            let mut pad = Contacts::default();
            let mut bad = hand(4, 0.2, 0.);
            pad.frame(&hand(4, 0., 0.));
            pad.frame(&bad);
            match case {
                0 => pad.cancel(),
                1 => bad.push((9, 0.5, 0.4)),
                2 => bad[2].0 = 7,
                3 => bad[2].0 = 1,
                4 => bad[0].2 = f64::NAN,
                5 => {
                    pad.frame(&bad[..3]);
                }
                _ => {
                    bad.pop();
                    bad[0].0 = 7;
                }
            }
            assert_eq!(pad.frame(&bad), None);
            pad.frame(&hand(3, 0., 0.));
            pad.frame(&hand(3, 0., 0.2));
            assert_eq!(pad.frame(&[]), None);
            pad.frame(&hand(3, 0., 0.));
            pad.frame(&hand(3, 0., 0.2));
            assert_eq!(pad.frame(&[]), Some(Swipe::Overview));
        }
    }
}
