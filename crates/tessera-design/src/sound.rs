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
    WifiConnected,
    WifiDisconnected,
    BluetoothConnected,
    BluetoothDisconnected,
    PowerConnected,
    PowerDisconnected,
}

impl Cue {
    pub const ALL: [Self; 12] = [
        Self::Tick,
        Self::Arrival,
        Self::Saved,
        Self::Slide,
        Self::Low,
        Self::Critical,
        Self::WifiConnected,
        Self::WifiDisconnected,
        Self::BluetoothConnected,
        Self::BluetoothDisconnected,
        Self::PowerConnected,
        Self::PowerDisconnected,
    ];
}

pub enum Palette {
    Classic,
    Soft,
}

// Onset (ms), pitch (Hz), ringing time (ms), relative strength.
// The G major pentatonic pitches leave room for overlapping decays.
struct Note(usize, f32, usize, f32);

impl Cue {
    fn score(self) -> &'static [Note] {
        use Cue::*;
        match self {
            Tick => &[Note(0, 784., 62, 0.62)],
            Arrival => &[
                Note(0, 659., 245, 0.77),
                Note(105, 988., 385, 0.84),
                Note(109, 784., 310, 0.32),
            ],
            Saved => &[Note(0, 784., 85, 0.63), Note(42, 1175., 125, 0.70)],
            Slide => &[Note(0, 494., 105, 0.49), Note(38, 392., 120, 0.40)],
            Low => &[Note(0, 494., 215, 0.86), Note(128, 392., 285, 0.88)],
            Critical => &[
                Note(0, 494., 130, 0.93),
                Note(145, 494., 130, 0.93),
                Note(290, 294., 335, 1.0),
            ],
            // One open fifth for the station link.
            WifiConnected => &[Note(0, 392., 180, 0.68), Note(90, 587., 235, 0.79)],
            WifiDisconnected => &[Note(0, 587., 175, 0.67), Note(90, 392., 215, 0.72)],
            // A quicker three-note arpeggio for peripheral links.
            BluetoothConnected => &[
                Note(0, 494., 115, 0.62),
                Note(54, 587., 125, 0.59),
                Note(108, 784., 190, 0.72),
            ],
            BluetoothDisconnected => &[
                Note(0, 784., 115, 0.62),
                Note(54, 587., 125, 0.59),
                Note(108, 494., 175, 0.70),
            ],
            // Crisp rising fourth/octave confirmation for external power; soft falling pair on unplug.
            PowerConnected => &[Note(0, 587., 145, 0.66), Note(78, 880., 230, 0.78)],
            PowerDisconnected => &[Note(0, 587., 140, 0.56), Note(82, 440., 195, 0.60)],
        }
    }
}

impl Palette {
    /// Render once before the frame loop. A rounded attack and faster
    /// overtone decay give each strike a clear onset and a warm tail.
    pub fn render(&self, cue: Cue, rate: usize) -> Arc<[i16]> {
        let (pitch, attack, brightness, peak) = match self {
            Self::Classic => (1., 0.005, 0.19, 7200.),
            Self::Soft => (0.75, 0.012, 0.07, 5500.),
        };
        let frames = |ms: usize| ms * rate / 1000;
        let score = cue.score();
        let duration = score.iter().map(|n| n.0 + n.2).max().unwrap_or_default();
        let mut mix = vec![0f32; frames(duration)];
        for &Note(start, hz, ms, strength) in score {
            let count = frames(ms);
            for (i, sample) in mix[frames(start)..].iter_mut().take(count).enumerate() {
                let t = i as f32 / rate as f32;
                let rise = (t / attack).min(1.);
                let tail = 1. - i as f32 / (count - 1).max(1) as f32;
                let envelope = rise * rise * (3. - 2. * rise) * tail.powi(2);
                let phase = std::f32::consts::TAU * t * hz * pitch;
                let partials = (2. * phase).sin() + 0.4 * (3. * phase).sin();
                *sample += strength * envelope * (phase.sin() + brightness * tail * partials);
            }
        }
        mix.into_iter().map(|v| (v * peak) as i16).collect()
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
