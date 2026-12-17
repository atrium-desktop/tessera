//! Authored sound tokens. Palettes contain no playback or session state.
use std::sync::Arc;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Cue {
    Tick,
    Arrival,
    Saved,
    Slide,
    Low,
    Critical,
}

impl Cue {
    pub const ALL: [Self; 6] = [
        Self::Tick,
        Self::Arrival,
        Self::Saved,
        Self::Slide,
        Self::Low,
        Self::Critical,
    ];
}

pub enum Palette {
    Classic,
    Soft,
}

impl Palette {
    /// Render a mono cue once, before the frame loop. Integrating the linear
    /// pitch sweep keeps phase continuous. The envelope ends at zero.
    pub fn render(&self, cue: Cue, rate: usize) -> Arc<[i16]> {
        use Cue::*;
        let (start, end, ms) = match (self, cue) {
            (Self::Classic, Tick) => (880., 740., 55),
            (Self::Classic, Arrival) => (660., 990., 155),
            (Self::Classic, Saved) => (784., 1047., 90),
            (Self::Classic, Slide) => (494., 330., 110),
            (Self::Classic, Low) => (554., 440., 190),
            (Self::Classic, Critical) => (440., 277., 290),
            (Self::Soft, Tick) => (523., 494., 70),
            (Self::Soft, Arrival) => (392., 587., 195),
            (Self::Soft, Saved) => (494., 659., 120),
            (Self::Soft, Slide) => (370., 247., 135),
            (Self::Soft, Low) => (415., 330., 220),
            (Self::Soft, Critical) => (370., 220., 320),
        };
        let (attack, harmonic, peak) = match self {
            Self::Classic => (0.005, 0.15, 8000.),
            Self::Soft => (0.012, 0.04, 6000.),
        };
        let count = rate * ms / 1000;
        (0..count)
            .map(|i| {
                let t = i as f32 / rate as f32;
                let x = i as f32 / (count - 1).max(1) as f32;
                let phase = std::f32::consts::TAU * t * (start + 0.5 * (end - start) * x);
                let envelope = (t / attack).min(1.) * (1. - x).powi(2);
                ((phase.sin() + harmonic * (2. * phase).sin()) * envelope * peak) as i16
            })
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tokens_index_distinct_bounded_cues_with_silent_edges() {
        for (i, cue) in Cue::ALL.into_iter().enumerate() {
            assert_eq!(cue as usize, i);
            let a = Palette::Classic.render(cue, 48000);
            let b = Palette::Soft.render(cue, 48000);
            assert_ne!(a, b);
            for samples in [a, b] {
                assert!(samples.len() < 48000);
                assert_eq!(samples.first(), Some(&0));
                assert_eq!(samples.last(), Some(&0));
                assert!(samples.iter().any(|v| *v > 1000));
                assert!(samples.iter().all(|v| v.unsigned_abs() < 10000));
            }
        }
    }
}
