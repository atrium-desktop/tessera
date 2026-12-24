//! Translate Wayland pointer frames into wheel steps and continuous motion.
use wayland_client::{
    WEnum,
    protocol::wl_pointer::{Axis, AxisSource, Event},
};

/// One axis event, expressed as content displacement for Optics.
#[derive(Debug, PartialEq)]
pub enum Scroll {
    Steps(f32, f32),
    Pixels(f32, f32),
}

/// Axis metadata belongs to a protocol frame, which can span multiple polls.
#[derive(Default)]
pub struct ScrollFrame {
    source: Option<AxisSource>,
    horizontal: Option<f32>,
    vertical: Option<f32>,
}

impl ScrollFrame {
    fn pending(&mut self, axis: Axis) -> Option<&mut Option<f32>> {
        match axis {
            Axis::HorizontalScroll => Some(&mut self.horizontal),
            Axis::VerticalScroll => Some(&mut self.vertical),
            _ => None,
        }
    }

    /// Each wheel hint describes the next distance on the same axis.
    pub fn handle(&mut self, event: Event) -> Option<Scroll> {
        match event {
            Event::Frame => *self = Self::default(),
            Event::AxisSource {
                axis_source: WEnum::Value(source),
            } => self.source = Some(source),
            Event::AxisDiscrete {
                axis: WEnum::Value(axis),
                discrete,
            } => {
                *self.pending(axis)? = Some(discrete as f32);
            }
            Event::AxisValue120 {
                axis: WEnum::Value(axis),
                value120,
            } => {
                *self.pending(axis)? = Some(value120 as f32 / 120.);
            }
            Event::Axis {
                axis: WEnum::Value(axis),
                value,
                ..
            } => {
                let steps = self.pending(axis)?.take();
                let delta = |v: f32| {
                    if axis == Axis::HorizontalScroll {
                        (-v, 0.)
                    } else {
                        (0., -v)
                    }
                };
                if matches!(
                    self.source,
                    Some(AxisSource::Finger | AxisSource::Continuous)
                ) {
                    let (x, y) = delta(value as f32);
                    return Some(Scroll::Pixels(x, y));
                }
                // Wayland wheel sources conventionally report ten units per notch.
                let (x, y) = delta(steps.unwrap_or(value as f32 / 10.));
                return Some(Scroll::Steps(x, y));
            }
            _ => {}
        }
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use Axis::{HorizontalScroll as H, VerticalScroll as V};
    use WEnum::Value;

    fn distance(axis: Axis, value: f64) -> Event {
        Event::Axis {
            time: 0,
            axis: Value(axis),
            value,
        }
    }

    #[test]
    fn wheel_hints_are_consumed_once_per_axis() {
        let mut frame = ScrollFrame::default();
        frame.handle(Event::AxisDiscrete {
            axis: Value(V),
            discrete: -2,
        });
        frame.handle(Event::AxisValue120 {
            axis: Value(H),
            value120: 30,
        });
        assert_eq!(frame.handle(distance(V, -7.)), Some(Scroll::Steps(0., 2.)));
        assert_eq!(
            frame.handle(distance(H, 9.)),
            Some(Scroll::Steps(-0.25, 0.))
        );
        assert_eq!(frame.handle(distance(H, 10.)), Some(Scroll::Steps(-1., 0.)));
    }

    #[test]
    fn continuous_distance_and_pending_hints_end_at_frame_boundary() {
        let mut frame = ScrollFrame::default();
        frame.handle(Event::AxisSource {
            axis_source: Value(AxisSource::Finger),
        });
        frame.handle(Event::AxisDiscrete {
            axis: Value(V),
            discrete: 2,
        });
        assert_eq!(
            frame.handle(distance(H, 3.5)),
            Some(Scroll::Pixels(-3.5, 0.))
        );
        frame.handle(Event::Frame);
        assert_eq!(frame.handle(distance(V, 10.)), Some(Scroll::Steps(0., -1.)));
    }
}
