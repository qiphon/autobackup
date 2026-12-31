// Gesture packets carry bounded actions, never platform event records or arbitrary key codes.
use enigo::{Direction, Key, Keyboard, Mouse};
use serde::{Deserialize, Serialize};
use std::time::{Duration, Instant};

#[derive(Clone, Copy, Debug, Deserialize, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub(super) enum Phase {
    Begin,
    Change,
    End,
    Cancel,
}

#[derive(Clone, Copy, Debug, Deserialize, PartialEq, Serialize)]
#[serde(tag = "kind", rename_all = "camelCase")]
pub(super) enum Gesture {
    Zoom {
        phase: Phase,
        delta: f64,
    },
    Dock {
        phase: Phase,
        motion: u8,
        progress: f64,
        velocity: f64,
    },
    Swipe {
        action: Swipe,
    },
    SmartZoom,
    Back,
    Forward,
    Cancel,
    #[serde(other)]
    Unknown,
}

// Discrete swipes carry only a known desktop action. The receiver decides
// how it is performed and requires its own local grant.
#[derive(Clone, Copy, Debug, Deserialize, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub(super) enum Swipe {
    PreviousApp,
    NextApp,
    SpaceLeft,
    SpaceRight,
    Overview,
    AppWindows,
    Desktop,
    Launcher,
    #[serde(other)]
    Unknown,
}

impl Swipe {
    pub(super) fn perform(self, device: &mut impl Keyboard, mac: bool) {
        use Key::*;
        match self {
            Self::PreviousApp | Self::NextApp => {
                let switch = if mac { Meta } else { Alt };
                let modifiers = [switch, Shift];
                chord(
                    device,
                    &modifiers[..if self == Self::PreviousApp { 2 } else { 1 }],
                    Tab,
                );
            }
            Self::SpaceLeft | Self::SpaceRight => {
                let modifiers = [Control, Meta];
                let arrow = if self == Self::SpaceLeft {
                    LeftArrow
                } else {
                    RightArrow
                };
                chord(device, &modifiers[..if mac { 1 } else { 2 }], arrow);
            }
            Self::Overview if mac => chord(device, &[Control], UpArrow),
            Self::AppWindows if mac => chord(device, &[Control], DownArrow),
            Self::Desktop if mac => chord(device, &[], F11),
            #[cfg(target_os = "macos")]
            Self::Launcher => chord(device, &[], Launchpad),
            Self::Overview => chord(device, &[Meta], Tab),
            // Use the physical VK_D for the Windows shell, including with an IME active.
            #[cfg(windows)]
            Self::AppWindows | Self::Desktop => chord(device, &[Meta], D),
            #[cfg(not(windows))]
            Self::AppWindows | Self::Desktop => chord(device, &[Meta], Unicode('d')),
            #[cfg(not(target_os = "macos"))]
            Self::Launcher => chord(device, &[], Meta),
            Self::Unknown => {}
        }
    }

    pub(super) fn dock(motion: u8, progress: f64) -> Option<Self> {
        if progress.abs() <= 0.1 {
            return None;
        }
        Some(match (motion, progress < 0.) {
            (1, true) => Self::SpaceLeft,
            (1, false) => Self::SpaceRight,
            (2, true) => Self::Overview,
            (2, false) => Self::AppWindows,
            (3, true) => Self::Launcher,
            (3, false) => Self::Desktop,
            _ => return None,
        })
    }
}

// Keep the existing wire convention (up is negative), regardless of the
// sender's macOS version. Do not invert horizontal desktops or pinch.
#[cfg(any(target_os = "macos", test))]
pub(super) fn dock_frame(
    phase: Phase,
    motion: u8,
    progress: f64,
    velocity: f64,
    up_positive: bool,
) -> Gesture {
    let direction = if motion == 2 && up_positive { -1. } else { 1. };
    Gesture::Dock {
        phase,
        motion,
        progress: progress * direction,
        velocity: velocity * direction,
    }
}

impl Gesture {
    pub(super) fn dock_action(self) -> Option<Swipe> {
        match self.bounded()? {
            Self::Dock {
                phase: Phase::End,
                motion,
                progress,
                ..
            } => Swipe::dock(motion, progress),
            _ => None,
        }
    }

    // This grant is deliberately narrower than keyboard access. In
    // particular, pinch, app switching, and arbitrary key strokes are excluded.
    pub(super) fn desktop_swipe(self) -> bool {
        matches!(
            self,
            Self::Dock { motion: 1 | 2, .. }
                | Self::Swipe {
                    action: Swipe::SpaceLeft
                        | Swipe::SpaceRight
                        | Swipe::Overview
                        | Swipe::AppWindows
                        | Swipe::Desktop
                }
        )
    }

    pub(super) fn bounded(self) -> Option<Self> {
        Some(match self {
            Self::Zoom { phase, delta } if delta.is_finite() => Self::Zoom {
                phase,
                delta: delta.clamp(-1., 1.),
            },
            Self::Dock {
                phase,
                motion: motion @ 1..=4,
                progress,
                velocity,
            } if progress.is_finite() && velocity.is_finite() => Self::Dock {
                phase,
                motion: motion.min(3),
                progress: progress.clamp(-1., 1.),
                velocity: velocity.clamp(-100., 100.),
            },
            Self::Zoom { .. }
            | Self::Dock { .. }
            | Self::Swipe {
                action: Swipe::Unknown,
            }
            | Self::Unknown => return None,
            other => other,
        })
    }

    // Zoom reports increments, whereas Dock reports absolute progress.
    #[cfg(any(target_os = "macos", test))]
    pub(super) fn merge(&mut self, next: Self) -> bool {
        match (*self, next) {
            (
                Self::Zoom {
                    phase: Phase::Change,
                    delta: a,
                },
                Self::Zoom {
                    phase: Phase::Change,
                    delta: b,
                },
            ) => {
                *self = Self::Zoom {
                    phase: Phase::Change,
                    delta: (a + b).clamp(-1., 1.),
                };
            }
            (
                Self::Dock {
                    phase: Phase::Change,
                    motion: a,
                    ..
                },
                Self::Dock {
                    phase: Phase::Change,
                    motion: b,
                    ..
                },
            ) if a == b => *self = next,
            _ => return false,
        }
        true
    }

    fn phase(self) -> Option<Phase> {
        match self {
            Self::Zoom { phase, .. } | Self::Dock { phase, .. } => Some(phase),
            _ => None,
        }
    }

    fn boundary(self, phase: Phase) -> Self {
        match self {
            Self::Zoom { .. } => Self::Zoom { phase, delta: 0. },
            Self::Dock { motion, .. } => Self::Dock {
                phase,
                motion,
                progress: 0.,
                velocity: 0.,
            },
            _ => self,
        }
    }
}

#[derive(Default)]
pub(super) struct Playback {
    active: Option<(Gesture, Instant)>,
    // Windows may receive an older stream with no explicit Dock action.
    // Remember consent from the first sample until that swipe finishes.
    dock_permitted: bool,
    dock_closed: bool,
    #[cfg(not(target_os = "macos"))]
    zoom: f64,
}

impl Playback {
    /// Resolve an old or current Windows desktop swipe without letting an
    /// untrusted action override its axis or the last movement of this hand.
    pub(super) fn windows_dock_end(
        &self,
        frame: Gesture,
        declared: Option<Swipe>,
    ) -> Option<(Swipe, bool)> {
        let Gesture::Dock {
            phase: Phase::End,
            motion: axis @ (1 | 2),
            mut progress,
            ..
        } = frame.bounded()?
        else {
            return None;
        };
        let permitted = match self.active {
            Some((
                Gesture::Dock {
                    motion,
                    progress: last,
                    ..
                },
                _,
            )) if axis == motion => {
                if self.deadline()? <= Instant::now() {
                    return None;
                }
                if progress == 0. {
                    progress = last;
                }
                self.dock_permitted
            }
            // A self-contained terminal packet can be the first sample. A
            // bare legacy tail cannot revive a canceled or completed stream.
            None if declared.is_some() || !self.dock_closed => true,
            _ => return None,
        };
        let action = Swipe::dock(axis, progress)?;
        declared
            .is_none_or(|sent| sent == action)
            .then_some((action, permitted))
    }

    pub(super) fn close_dock(&mut self) {
        self.dock_closed = true;
        self.cancel();
    }

    pub fn deadline(&self) -> Option<Instant> {
        self.active.map(|(gesture, at)| {
            // A user can pause mid-swipe while choosing a desktop.
            at + if matches!(gesture, Gesture::Dock { .. }) {
                Duration::from_secs(3)
            } else {
                Duration::from_millis(900)
            }
        })
    }

    pub fn cancel(&mut self) {
        self.dock_closed |= matches!(self.active, Some((Gesture::Dock { .. }, _)));
        #[cfg(target_os = "macos")]
        if let Some((gesture, _)) = self.active {
            super::quartz::post(gesture.boundary(Phase::Cancel));
        }
        #[cfg(not(target_os = "macos"))]
        {
            self.zoom = 0.;
        }
        self.active = None;
    }

    pub fn apply(
        &mut self,
        device: &mut (impl Mouse + Keyboard),
        gesture: Gesture,
        keyboard: bool,
    ) {
        let Some(mut gesture) = gesture.bounded() else {
            return;
        };
        if gesture == Gesture::Cancel {
            self.cancel();
            return;
        }
        if let Some(phase) = gesture.phase() {
            let begin = gesture.boundary(Phase::Begin);
            if phase == Phase::Begin
                || self
                    .active
                    .is_none_or(|(g, _)| g.boundary(Phase::Begin) != begin)
            {
                if matches!(phase, Phase::End | Phase::Cancel) {
                    return;
                }
                self.cancel();
                #[cfg(target_os = "macos")]
                if phase == Phase::Change {
                    super::quartz::post(begin);
                }
            }
            // A terminal control record may omit the offset. Use only the
            // preceding sample of this swipe (including a reversal to zero).
            if let Gesture::Dock {
                phase: Phase::End,
                progress,
                ..
            } = &mut gesture
                && *progress == 0.
                && let Some((Gesture::Dock { progress: last, .. }, _)) = self.active
            {
                *progress = last;
            }
            if matches!(gesture, Gesture::Dock { .. }) {
                self.dock_permitted = keyboard && (self.active.is_none() || self.dock_permitted);
                self.dock_closed = matches!(phase, Phase::End | Phase::Cancel);
            }
            self.active =
                matches!(phase, Phase::Begin | Phase::Change).then(|| (gesture, Instant::now()));
            #[cfg(target_os = "macos")]
            if super::quartz::post(gesture) {
                return;
            }
        }
        // Optional shortcuts require both keyboard sharing and a keyboard grant.
        // A missing shortcut/unsupported gesture must not terminate pointer control.
        match gesture {
            Gesture::SmartZoom if keyboard => {
                chord(
                    device,
                    &[if cfg!(target_os = "macos") {
                        Key::Meta
                    } else {
                        Key::Control
                    }],
                    Key::Unicode('0'),
                );
            }
            Gesture::Back | Gesture::Forward => {
                let back = gesture == Gesture::Back;
                #[cfg(target_os = "macos")]
                if keyboard {
                    chord(
                        device,
                        &[Key::Meta],
                        Key::Unicode(if back { '[' } else { ']' }),
                    );
                }
                #[cfg(not(target_os = "macos"))]
                let _ = device.button(
                    if back {
                        enigo::Button::Back
                    } else {
                        enigo::Button::Forward
                    },
                    Direction::Click,
                );
            }
            #[cfg(not(target_os = "macos"))]
            Gesture::Zoom { phase, delta } if keyboard && phase != Phase::Cancel => {
                self.zoom += delta;
                let steps = (self.zoom / 0.15).trunc() as i32;
                self.zoom -= f64::from(steps) * 0.15;
                if steps != 0 && device.key(Key::Control, Direction::Press).is_ok() {
                    let _ = device.scroll(-steps, enigo::Axis::Vertical);
                    let _ = device.key(Key::Control, Direction::Release);
                }
            }
            Gesture::Dock {
                phase: Phase::End,
                motion,
                progress,
                ..
            } if keyboard => {
                if let Some(action) = Swipe::dock(motion, progress) {
                    action.perform(device, cfg!(target_os = "macos"));
                }
            }
            Gesture::Swipe { action } if keyboard => {
                action.perform(device, cfg!(target_os = "macos"))
            }
            _ => {}
        }
    }
}

fn chord(device: &mut impl Keyboard, modifiers: &[Key], key: Key) {
    let mut held = 0;
    for &modifier in modifiers {
        if device.key(modifier, Direction::Press).is_err() {
            break;
        }
        held += 1;
    }
    if held == modifiers.len() {
        let _ = device.key(key, Direction::Click);
    }
    for &modifier in modifiers[..held].iter().rev() {
        let _ = device.key(modifier, Direction::Release);
    }
}
