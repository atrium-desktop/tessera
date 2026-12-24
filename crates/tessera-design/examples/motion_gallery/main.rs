//! Emit a standalone, offline comparison of sampled production motion profiles.
//! cargo run -p tessera-design --example motion_gallery > target/motion.html

use optics_ui::motion::{Spring, smoothstep};
use tessera_design::motion::*;

const HZ: usize = 120;
const TICKS: usize = HZ / 2;

#[derive(Clone, Copy)]
enum Curve {
    Spring(Response, f32),
    Follow(Follow),
    Spatial,
}

fn sample(curve: Curve, exit: bool, interrupt: bool, reduced: bool) -> Vec<f32> {
    let scale = match curve {
        Curve::Spring(_, extent) => extent,
        _ => 1.,
    };
    let mut state = Spring::new(if exit { scale } else { 0. });
    let dt = 1. / HZ as f32;
    (0..=TICKS)
        .map(|tick| {
            let opening = !exit ^ (interrupt && tick > HZ / 10);
            let target = if opening { scale } else { 0. };
            if tick > 0 {
                match curve {
                    Curve::Spring(response, _) => {
                        response.advance(&mut state, target, dt, reduced);
                    }
                    Curve::Follow(follower) => {
                        state.value = follower.unit(state.value, target, dt, reduced)
                    }
                    Curve::Spatial => state.value = spatial(state.value, opening, dt, reduced),
                }
            }
            match curve {
                Curve::Spatial => smoothstep(state.value),
                _ => state.value / scale,
            }
        })
        .collect()
}

fn main() {
    let profiles = [
        ("Reveal", Curve::Spring(REVEAL, 1.)),
        ("Dismiss", Curve::Spring(DISMISS, 1.)),
        ("Slide", Curve::Spring(SLIDE, 1.)),
        ("Autohide", Curve::Spring(AUTOHIDE, 1.)),
        ("Expand", Curve::Spring(EXPAND, 200.)),
        ("Scroll", Curve::Spring(SCROLL, 120.)),
        ("Glide", Curve::Spring(GLIDE, 48.)),
        ("Switch", Curve::Spring(SWITCH, 1.)),
        ("Magnify", Curve::Spring(MAGNIFY, 28.)),
        ("Segment", Curve::Spring(SEGMENT, 3.)),
        ("Fade", Curve::Follow(FADE)),
        ("Morph", Curve::Follow(MORPH)),
        ("Track", Curve::Follow(TRACK)),
        ("Emphasis", Curve::Follow(EMPHASIS)),
        ("Hint", Curve::Follow(HINT)),
        ("Feedback", Curve::Follow(FEEDBACK)),
        ("Spatial", Curve::Spatial),
    ];
    let mut data = Vec::new();
    for (name, curve) in profiles {
        let tracks = [(false, false), (true, false), (false, true), (true, true)]
            .map(|(interrupt, reduced)| sample(curve, name == "Dismiss", interrupt, reduced));
        data.push(format!("{name:?}:{tracks:?}"));
    }
    print!(
        "{}",
        include_str!("index.html").replace("/*SAMPLES*/", &data.join(","))
    );
}
