use super::{Rgb, ThemePalette};
use palette::{FromColor, Oklch, Srgb, convert::FromColorUnclamped};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Variant {
    Dark,
    Light,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Accent {
    pub solid: Rgb,
    pub hover: Rgb,
    pub pressed: Rgb,
    pub on_solid: Rgb,
    pub foreground: Rgb,
    pub focus: Rgb,
    pub subtle: Rgb,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Semantic {
    pub background: Rgb,
    pub surface: Rgb,
    pub text: Rgb,
    pub secondary: Rgb,
    pub border: Rgb,
    pub control: Rgb,
    pub hover: Rgb,
    pub pressed: Rgb,
    pub recessed: Rgb,
    pub accent: Accent,
    pub success: Rgb,
    pub warning: Rgb,
    pub danger: Rgb,
}

impl Rgb {
    const BLACK: Self = Self {
        red: 0,
        green: 0,
        blue: 0,
    };
    const WHITE: Self = Self {
        red: 255,
        green: 255,
        blue: 255,
    };

    fn polar(self) -> Oklch {
        Oklch::from_color(Srgb::new(self.red, self.green, self.blue).into_format::<f32>())
    }

    // Compress chroma at constant perceptual lightness and hue before
    // quantization. Channel clipping alone changes hue near the gamut edge.
    fn tone(mut polar: Oklch, l: f32) -> Self {
        polar.l = l.clamp(0., 1.);
        let mut lo = 0.;
        let mut hi = polar.chroma;
        for _ in 0..10 {
            let c = Srgb::from_color_unclamped(polar);
            if [c.red, c.green, c.blue]
                .iter()
                .all(|v| (0.0..=1.0).contains(v))
            {
                lo = polar.chroma;
                if lo == hi {
                    break;
                }
            } else {
                hi = polar.chroma;
            }
            polar.chroma = (lo + hi) * 0.5;
        }
        polar.chroma = lo;
        let c = Srgb::from_color(polar).into_format::<u8>();
        Self {
            red: c.red,
            green: c.green,
            blue: c.blue,
        }
    }

    /// Interpolate opaque surface paints in linear light.
    fn mix(self, other: Self, t: f32) -> Self {
        use palette::Mix;
        let linear = |c: Self| Srgb::new(c.red, c.green, c.blue).into_linear::<f32>();
        let c = Srgb::<f32>::from_linear(linear(self).mix(linear(other), t)).into_format::<u8>();
        Self {
            red: c.red,
            green: c.green,
            blue: c.blue,
        }
    }

    fn readable(self, bg: Self, ink: Self, ratio: f64) -> Self {
        if self.contrast_ratio(bg) >= ratio {
            return self;
        }
        let p = self.polar();
        let mut lo = p.l;
        let mut hi = if ink == Self::WHITE { 1. } else { 0. };
        let mut best = ink;
        for _ in 0..10 {
            let mid = (lo + hi) * 0.5;
            let candidate = Self::tone(p, mid);
            if candidate.contrast_ratio(bg) >= ratio {
                best = candidate;
                hi = mid;
            } else {
                lo = mid;
            }
        }
        best
    }
}

impl ThemePalette {
    /// Resolve once per input change. The override replaces the seed before
    /// any tones are computed. Results contain no premultiplied channels.
    pub fn resolve(self, variant: Variant, accent: Option<Rgb>, high: bool) -> Semantic {
        let light = variant == Variant::Light;
        let ink = if light { Rgb::BLACK } else { Rgb::WHITE };
        let edge = if high { 4.5 } else { 3. };
        let text = if high { 7. } else { 4.5 };
        let seed = accent.unwrap_or(self.accent);
        let neutral = self.surface.polar();
        let step = if light { -0.035 } else { 0.04 };
        let plane = |n: f32| Rgb::tone(neutral, neutral.l + n * step);
        let (control, hover, pressed, recessed) = (plane(1.), plane(2.), plane(3.), plane(-1.));
        let worst = |a: Rgb, b: Rgb| {
            if a.contrast_ratio(ink) < b.contrast_ratio(ink) {
                a
            } else {
                b
            }
        };
        let base = worst(self.background, self.surface);
        // Limit state tints so the darkest/lightest available ink can still pass.
        let bounded = |mut paint: Rgb| {
            if paint.contrast_ratio(ink) < text {
                paint = base;
            }
            paint
        };
        // The selection must never become a more demanding background than
        // the neutral states. Changing the accent cannot recolor status ink.
        let text_plane = [control, hover, pressed, recessed]
            .into_iter()
            .map(bounded)
            .fold(base, worst);
        let target = if light { 0.25 } else { 0.1 };
        let subtle = {
            let candidate = self.surface.mix(seed, target);
            if candidate.contrast_ratio(ink) >= text_plane.contrast_ratio(ink) {
                candidate
            } else {
                let mut lo = 0.0_f32;
                let mut hi = target;
                let mut best = self.surface;
                for _ in 0..8 {
                    let mid = (lo + hi) * 0.5;
                    let tint = self.surface.mix(seed, mid);
                    if tint.contrast_ratio(ink) >= text_plane.contrast_ratio(ink) {
                        best = tint;
                        lo = mid;
                    } else {
                        hi = mid;
                    }
                }
                best
            }
        };
        let legible = |c: Rgb| c.readable(text_plane, ink, text);
        let on_solid = if light { Rgb::WHITE } else { Rgb::BLACK };
        let solid = seed.readable(base, ink, edge).readable(on_solid, ink, text);
        let p = solid.polar();
        let direction = if light { -1. } else { 1. };
        let state = |amount: f32| {
            for delta in [amount, -amount, amount * 0.5, -amount * 0.5] {
                let c = Rgb::tone(p, p.l + delta * direction);
                if c != solid
                    && c.contrast_ratio(on_solid) >= text
                    && c.contrast_ratio(base) >= edge
                {
                    return c;
                }
            }
            solid
        };
        Semantic {
            background: self.background,
            surface: self.surface,
            text: legible(self.foreground),
            secondary: legible(
                self.foreground
                    .mix(self.surface, if high { 0.1 } else { 0.45 }),
            ),
            border: self.surface.readable(text_plane, ink, edge),
            control: bounded(control),
            hover: bounded(hover),
            pressed: bounded(pressed),
            recessed: bounded(recessed),
            success: legible(self.success),
            warning: legible(self.warning),
            danger: legible(self.danger),
            accent: Accent {
                solid,
                hover: state(0.045),
                pressed: state(0.09),
                on_solid,
                foreground: legible(seed),
                focus: seed.readable(text_plane, ink, edge),
                subtle,
            },
        }
    }
}
