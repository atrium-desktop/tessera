//! Product motion profiles. Optics integrates every step. The caller owns
//! position, velocity, targets, clocks and frame scheduling (ADR-0342).

use optics_ui::motion::{Spring, SpringParams, approach};

/// A response and its stop rule, measured in the units of the animated value.
#[derive(Clone, Copy, Debug)]
pub struct Response {
    params: SpringParams,
    distance: f32,
    speed: f32,
}

impl Response {
    const fn new(params: SpringParams, distance: f32, speed: f32) -> Self {
        Self {
            params,
            distance,
            speed,
        }
    }

    const fn unit(stiffness: f32) -> Self {
        Self::new(SpringParams::critically_damped(stiffness), 0.002, 0.02)
    }

    const fn pixels(stiffness: f32) -> Self {
        Self::new(SpringParams::critically_damped(stiffness), 0.25, 1.0)
    }

    #[must_use]
    pub fn settled(self, spring: &Spring, target: f32) -> bool {
        spring.settled(target, self.distance, self.speed)
    }

    /// Preserve velocity across retargets. Land exactly so an idle component
    /// never carries residual velocity into the next interaction.
    pub fn advance(self, spring: &mut Spring, target: f32, dt: f32, reduced: bool) -> f32 {
        spring.advance_substep(target, self.params, dt, 1.0 / 60.0, reduced);
        if self.settled(spring, target) {
            spring.snap_to(target);
        }
        spring.value
    }
}

/// Centered floating surfaces use a shorter exit.
pub const REVEAL: Response = Response::unit(520.0);
pub const DISMISS: Response = Response::unit(780.0);
/// Edge sheets and banners travel the same distance on the same spring.
pub const SLIDE: Response = Response::unit(480.0);
/// A persistent edge affordance moves more gently than a transient sheet.
pub const AUTOHIDE: Response = Response::unit(320.0);
pub const EXPAND: Response = Response::pixels(580.0);
pub const SCROLL: Response = Response::pixels(720.0);
pub const GLIDE: Response = Response::pixels(960.0);
pub const SWITCH: Response = Response::unit(960.0);
/// Only direct manipulation and discrete indicators allow overshoot.
pub const MAGNIFY: Response = Response::new(SpringParams::new(900.0, 0.85), 0.15, 0.5);
pub const SEGMENT: Response = Response::new(SpringParams::new(380.0, 0.72), 0.01, 0.5);

/// Exponential followers track changing targets without momentum.
#[derive(Clone, Copy, Debug)]
pub struct Follow(f32);

impl Follow {
    #[must_use]
    pub fn advance(self, mut value: f32, target: f32, dt: f32, reduced: bool) -> f32 {
        // Match Optics' spring catch-up budget. Its scalar approach clamps
        // each individual step to 1/30 s, so a late frame needs at most three.
        let elapsed = dt.clamp(0.0, 0.1);
        let steps = ((elapsed * 30.0).ceil() as u32).clamp(1, 3);
        for _ in 0..steps {
            value = approach(value, target, self.0, elapsed / steps as f32, reduced);
        }
        value
    }

    #[must_use]
    pub fn unit(self, value: f32, target: f32, dt: f32, reduced: bool) -> f32 {
        let next = self.advance(value, target, dt, reduced);
        if (next - target).abs() <= 0.002 {
            target
        } else {
            next
        }
    }

    #[must_use]
    pub fn blend(self, dt: f32, reduced: bool) -> f32 {
        self.advance(0.0, 1.0, dt, reduced)
    }
}

pub const FADE: Follow = Follow(18.0);
pub const MORPH: Follow = Follow(18.0);
pub const TRACK: Follow = Follow(15.0);
pub const EMPHASIS: Follow = Follow(44.0);
pub const HINT: Follow = Follow(16.0);
pub const FEEDBACK: Follow = Follow(20.0);

/// Gesture-driven spatial transitions keep linear, reversible time.
const SPATIAL_ENTER_SECONDS: f32 = 0.22;
const SPATIAL_EXIT_SECONDS: f32 = 0.18;
pub const REFLOW_SECONDS: f32 = 0.18;

/// Resume from the last finger position at a fixed speed. Easing is applied
/// only to presentation, keeping linear time reversible on the next swipe.
#[must_use]
pub fn spatial(value: f32, opening: bool, dt: f32, reduced: bool) -> f32 {
    let (target, duration) = if opening {
        (1.0, SPATIAL_ENTER_SECONDS)
    } else {
        (0.0, SPATIAL_EXIT_SECONDS)
    };
    if reduced {
        return target;
    }
    let step = dt.max(0.0) / duration;
    if opening {
        (value + step).min(target)
    } else {
        (value - step).max(target)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    // Exercise each profile at its actual scale, including logical pixels.
    const CASES: [(Response, f32); 10] = [
        (REVEAL, 1.),
        (DISMISS, 1.),
        (SLIDE, 1.),
        (AUTOHIDE, 1.),
        (EXPAND, 240.),
        (SCROLL, 300.),
        (GLIDE, 48.),
        (SWITCH, 1.),
        (MAGNIFY, 28.),
        (SEGMENT, 3.),
    ];

    #[test]
    fn profiles_match_across_refresh_rates_and_land_exactly() {
        for (response, target) in CASES {
            let mut reference = Spring::new(0.);
            for _ in 0..10 {
                response.advance(&mut reference, target, 1. / 60., false);
            }
            for hz in [30, 60, 120, 144] {
                let mut spring = Spring::new(0.);
                for _ in 0..hz / 6 {
                    response.advance(&mut spring, target, 1. / hz as f32, false);
                }
                assert!((spring.value - reference.value).abs() < target * 0.0001);
                for _ in 0..hz {
                    response.advance(&mut spring, target, 1. / hz as f32, false);
                }
                assert_eq!(spring, Spring::new(target));
            }
        }
    }

    #[test]
    fn late_frames_catch_up_but_suspension_is_bounded() {
        for (response, target) in CASES {
            let mut regular = Spring::new(0.);
            for _ in 0..6 {
                response.advance(&mut regular, target, 1. / 60., false);
            }
            for dt in [0.1, 3.] {
                let mut late = Spring::new(0.);
                response.advance(&mut late, target, dt, false);
                assert!((late.value - regular.value).abs() < target * 0.0001);
            }
        }
        for follower in [MORPH, TRACK, FADE, EMPHASIS, HINT, FEEDBACK] {
            let mut regular = 0.;
            for _ in 0..6 {
                regular = follower.advance(regular, 1., 1. / 60., false);
            }
            assert!((regular - follower.blend(0.1, false)).abs() < 0.0001);
            assert_eq!(follower.blend(0.1, false), follower.blend(3., false));
            assert_eq!(follower.blend(0., true), 1.);
        }
    }

    #[test]
    fn reversing_preserves_velocity_and_reduced_motion_cancels_it() {
        let mut spring = Spring::new(0.);
        REVEAL.advance(&mut spring, 1., 0.05, false);
        let before = spring;
        DISMISS.advance(&mut spring, 0., 0., false);
        assert_eq!(before, spring);
        DISMISS.advance(&mut spring, 0., 0.1, false);
        assert!(spring.velocity < 0. && spring.value > 0.);
        for (response, target) in CASES {
            let mut moving = spring;
            response.advance(&mut moving, target, 0., true);
            assert_eq!(moving, Spring::new(target));
        }
        assert_eq!(spatial(0.4, false, 0., true), 0.);
        assert_eq!(spatial(0.4, true, 0., true), 1.);
    }
}
