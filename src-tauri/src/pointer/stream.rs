// The minimized Mac's input panel is polled independently of WKWebView.
// Only normalized, authorized packets enter the existing encrypted transport.
use super::{Packet, input::Stroke};
use serde::Deserialize;
use std::{collections::VecDeque, time::Duration};

pub(super) fn frame_clock() -> tokio::time::Interval {
    let mut clock = tokio::time::interval(Duration::from_millis(8));
    clock.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
    clock
}

#[derive(Deserialize)]
pub struct Route {
    display: [f64; 5],
    vertical: bool,
    forward: bool,
    x: u16,
    y: u16,
    pub(super) keyboard: bool,
}

#[derive(Default)]
pub(super) struct Events {
    pub changes: Vec<u8>,
    pub wheel: f64,
    pub horizontal: f64,
    pub strokes: Vec<Stroke>,
    pub stopped: bool,
}

pub(super) struct Stream {
    route: Route,
    overshoot: f64,
    returning: bool,
    buttons: u8,
    changes: VecDeque<u8>,
    strokes: VecDeque<Stroke>,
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
            returning: false,
            buttons: 0,
            changes: VecDeque::new(),
            strokes: VecDeque::new(),
            wheel: 0.,
            horizontal: 0.,
        })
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

    pub fn update(
        &mut self,
        dx: f64,
        dy: f64,
        events: Events,
        elapsed: Duration,
    ) -> Result<Option<Packet>, String> {
        if self.changes.len() + events.changes.len() > 32
            || self.strokes.len() + events.strokes.len() > 128
        {
            return Err("输入积压，已停止控制。".into());
        }
        self.changes.extend(events.changes);
        if self.route.keyboard {
            self.strokes.extend(events.strokes);
        }
        self.wheel = (self.wheel + events.wheel).clamp(-8., 8.);
        self.horizontal = (self.horizontal + events.horizontal).clamp(-8., 8.);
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
        if axis != (if route.forward { 0 } else { u16::MAX })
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
            && wheel == 0
            && horizontal == 0
            && (self.buttons == 0 || elapsed < Duration::from_millis(200))
        {
            return Ok(None);
        }
        self.wheel -= f64::from(wheel);
        self.horizontal -= f64::from(horizontal);
        let stroke = if self.returning {
            self.buttons = 0;
            None
        } else if let Some(buttons) = self.changes.pop_front() {
            self.buttons = buttons;
            None
        } else {
            self.strokes.pop_front()
        };
        Ok(Some(Packet {
            x: route.x,
            y: route.y,
            buttons: self.buttons,
            wheel,
            horizontal,
            stroke,
        }))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn route() -> Route {
        Route {
            display: [0., 0., 1920., 1080., 1.],
            vertical: false,
            forward: true,
            x: 512,
            y: 30368,
            keyboard: true,
        }
    }

    fn stroke() -> Stroke {
        Stroke {
            key: "a".into(),
            physical: true,
            primary: false,
            ctrl: false,
            alt: false,
            shift: false,
        }
    }

    #[tokio::test]
    async fn frame_clock_drops_missed_ticks_after_a_slow_ack() {
        let mut clock = frame_clock();
        assert_eq!(clock.period(), Duration::from_millis(8));
        assert_eq!(
            clock.missed_tick_behavior(),
            tokio::time::MissedTickBehavior::Skip
        );
        let start = clock.tick().await;
        tokio::time::sleep(Duration::from_millis(50)).await;
        clock.tick().await;
        assert!(clock.tick().await.duration_since(start) >= Duration::from_millis(48));
    }

    #[test]
    fn minimized_panel_preserves_click_order_and_normalized_return_point() {
        let mut state = Stream::new(route()).unwrap();
        let events = Events {
            changes: vec![1, 0],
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
            changes: vec![1; 33],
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
            changes: vec![1],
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
