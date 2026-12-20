//! WFD 2.1 tables 34–41. Keep each codec descriptor independent: a mode
//! from one descriptor cannot borrow the level or profile of another.
use tessera_desktop::cast::{Priority, Timing, VideoPolicy};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum H264Profile {
    ConstrainedBaseline,
    High,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct VideoMode {
    pub profile: H264Profile,
    pub size: (u32, u32),
    pub fps: u32,
}

#[derive(Clone, Copy, Debug)]
struct Format {
    table: usize,
    index: u8,
    timing: Timing,
    profile: u8,
    level: u8,
    native: bool,
    feedback: ReceiverLimits,
}

/// M3 capabilities belong to one codec descriptor. M4 stays fixed-rate.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct ReceiverLimits {
    pub decoder_latency_ms: Option<u16>,
    /// None disallows deliberate skipping. Some(0) means no advertised limit.
    pub skip_interval_ms: Option<u16>,
    pub automatic_rate_change: bool,
}

impl std::fmt::Display for ReceiverLimits {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self.decoder_latency_ms {
            Some(ms) => write!(f, "decoder latency {ms} ms")?,
            None => write!(f, "decoder latency unknown")?,
        }
        match self.skip_interval_ms {
            None => write!(f, ", frame skipping unsupported")?,
            Some(0) => write!(f, ", frame skipping permitted without a specified limit")?,
            Some(ms) => write!(f, ", maximum frame gap {ms} ms")?,
        }
        write!(
            f,
            ", automatic refresh change {}",
            if self.automatic_rate_change {
                "supported"
            } else {
                "unsupported"
            }
        )
    }
}

impl ReceiverLimits {
    fn decode(latency: u16, control: u16) -> Self {
        Self {
            decoder_latency_ms: (latency != 0).then_some(latency * 5),
            skip_interval_ms: (control & 1 != 0).then_some(((control >> 1) & 7) * 500),
            automatic_rate_change: control & 16 != 0,
        }
    }
}

// Only progressive modes can be produced by this encoder.
const CEA: &[(u8, u32, u32, u32)] = &[
    (0, 640, 480, 60),
    (1, 720, 480, 60),
    (3, 720, 576, 50),
    (5, 1280, 720, 30),
    (6, 1280, 720, 60),
    (7, 1920, 1080, 30),
    (8, 1920, 1080, 60),
    (10, 1280, 720, 25),
    (11, 1280, 720, 50),
    (12, 1920, 1080, 25),
    (13, 1920, 1080, 50),
    (15, 1280, 720, 24),
    (16, 1920, 1080, 24),
];
const VESA: &[(u32, u32)] = &[
    (800, 600),
    (1024, 768),
    (1152, 864),
    (1280, 768),
    (1280, 800),
    (1360, 768),
    (1366, 768),
    (1280, 1024),
    (1400, 1050),
    (1440, 900),
    (1600, 900),
    (1600, 1200),
    (1680, 1024),
    (1680, 1050),
    (1920, 1200),
];
const HH: &[(u32, u32)] = &[
    (800, 480),
    (854, 480),
    (864, 480),
    (640, 360),
    (960, 540),
    (848, 480),
];

fn timing(table: usize, index: u8) -> Option<Timing> {
    let (width, height, fps) = if table == 0 {
        let &(_, w, h, f) = CEA.iter().find(|m| m.0 == index)?;
        (w, h, f)
    } else {
        let sizes = if table == 1 { VESA } else { HH };
        if table == 1 && index > 28 {
            return None;
        }
        let &(w, h) = sizes.get(usize::from(index / 2))?;
        (w, h, if index.is_multiple_of(2) { 30 } else { 60 })
    };
    Some(Timing { width, height, fps })
}

impl Format {
    fn wire(self) -> String {
        let mut masks = [0u32; 3];
        masks[self.table] = 1 << self.index;
        let [cea, vesa, hh] = masks;
        format!(
            "00 00 {:02x} {:02x} {cea:08x} {vesa:08x} {hh:08x} 00 0000 0000 00 none none",
            self.profile, self.level
        )
    }

    fn score(self, policy: VideoPolicy) -> (bool, u32, u32, bool, bool) {
        let Timing { width, height, fps } = self.timing;
        let pixels = width * height;
        let (primary, secondary) = match policy.priority {
            Priority::Quality => (pixels, fps),
            Priority::Motion => (fps, pixels),
            Priority::LowLatency => (fps, u32::MAX - pixels.abs_diff(1280 * 720)),
            Priority::Auto => {
                // Native is a hint only within the actual masks. Prefer
                // progressive 30 Hz CEA when the native bit contradicts them.
                let rank = if self.native {
                    5
                } else if self.table == 0 && fps == 30 {
                    4
                } else if self.table == 0 && fps >= 50 && height >= 720 {
                    3
                } else if fps == 30 {
                    2
                } else {
                    1
                };
                (rank, pixels)
            }
        };
        (
            Some(self.timing) == policy.timing,
            primary,
            secondary,
            self.table == 0,
            self.profile == 2,
        )
    }
}

fn hex(s: &str, width: usize) -> Option<u32> {
    if s.len() != width || !s.bytes().all(|b| b.is_ascii_hexdigit()) {
        return None;
    }
    u32::from_str_radix(s, 16).ok()
}

fn parse(value: &str, single: bool) -> Option<Vec<Format>> {
    if value.len() > super::parameters::MAX_VALUE_LEN {
        return None;
    }
    let mut descriptors = value.split(',');
    let mut first = descriptors.next()?.split_ascii_whitespace();
    let native = hex(first.next()?, 2)? as u8;
    hex(first.next()?, 2)?;
    let mut formats = Vec::new();
    for mut fields in std::iter::once(first).chain(descriptors.map(str::split_ascii_whitespace)) {
        let profile = hex(fields.next()?, 2)? as u8;
        let levels = hex(fields.next()?, 2)? as u8;
        let masks = [
            hex(fields.next()?, 8)?,
            hex(fields.next()?, 8)?,
            hex(fields.next()?, 8)?,
        ];
        let latency = hex(fields.next()?, 2)? as u16;
        hex(fields.next()?, 4)?;
        hex(fields.next()?, 4)?;
        let feedback = ReceiverLimits::decode(latency, hex(fields.next()?, 2)? as u16);
        for _ in 0..2 {
            let size = fields.next()?;
            if size != "none" {
                hex(size, 4)?;
            }
        }
        if fields.next().is_some() {
            return None;
        }
        if single
            && (!profile.is_power_of_two()
                || !levels.is_power_of_two()
                || masks.iter().map(|x| x.count_ones()).sum::<u32>() != 1)
        {
            return None;
        }
        let supported = levels & 0x1f;
        if supported == 0 || profile & 3 == 0 {
            continue;
        }
        let level = 1u8 << (7 - supported.leading_zeros());
        for (table, mask) in masks.into_iter().enumerate() {
            for index in 0u8..32 {
                if mask & (1 << index) == 0 {
                    continue;
                }
                let Some(t) = timing(table, index) else {
                    continue;
                };
                // WFD R1 assigns the high-rate modes above 720p to Level 4.2.
                // Some sinks also advertise 1080p30 at 3.2 (Redmi A75).
                let required = match (table, index) {
                    (0, 8 | 13) | (1, 13 | 15 | 17 | 19 | 21 | 23 | 25 | 27 | 28) => 16,
                    (0, 7) if masks == [0x17380, 0, 0] && profile == 2 && levels == 2 => 2,
                    (0, 7) | (1, 5 | 7 | 9 | 11 | 22) => 4,
                    (0, 6 | 11 | 12 | 16) | (1, 1 | 3..=27) => 2,
                    _ => 1,
                };
                if !single && level < required {
                    continue;
                }
                for bit in [1, 2] {
                    if profile & bit != 0 {
                        formats.push(Format {
                            table,
                            index,
                            timing: t,
                            profile: bit,
                            level,
                            feedback,
                            native: native == (index << 3) | table as u8,
                        });
                    }
                }
            }
        }
    }
    Some(formats)
}

pub(crate) fn selected(value: &str) -> Option<VideoMode> {
    if value.contains(',') {
        return None;
    }
    let f = *parse(value, true)?.first()?;
    Some(VideoMode {
        profile: if f.profile == 1 {
            H264Profile::ConstrainedBaseline
        } else {
            H264Profile::High
        },
        size: (f.timing.width, f.timing.height),
        fps: f.timing.fps,
    })
}

#[derive(Debug)]
pub struct Selection {
    pub wire: String,
    pub timings: Vec<Timing>,
    pub limits: ReceiverLimits,
}

pub fn negotiate(value: &str, preferred: Option<&str>, policy: VideoPolicy) -> Option<Selection> {
    let formats = parse(value, false)?;
    let preferred = preferred
        .and_then(|s| parse(s, true))
        .and_then(|fs| fs.first().copied());
    let best = formats.iter().max_by_key(|f| {
        let explicit = preferred
            .is_some_and(|p| f.timing == p.timing && f.profile == p.profile && f.level == p.level);
        (
            policy.priority == Priority::Auto && policy.timing.is_none() && explicit,
            f.score(policy),
        )
    })?;
    let mut timings: Vec<_> = formats.iter().map(|f| f.timing).collect();
    timings.sort_unstable_by(|a, b| b.cmp(a));
    timings.dedup();
    Some(Selection {
        wire: best.wire(),
        limits: best.feedback,
        timings,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    const RS: &str = "40 00 02 08 0001DEFF 157C7FFF 00000FFF 00 0000 0000 00 none none,01 08 0001DEFF 157C7FFF 00000FFF 00 0000 0000 00 none none";

    #[test]
    fn feedback_stays_with_selected_codec_and_is_not_echoed_as_a_promise() {
        let caps = "00 00 01 08 00000020 00000000 00000000 00 0000 0000 01 none none,02 08 00000080 00000000 00000000 05 0000 0000 15 none none";
        let selected = negotiate(caps, None, VideoPolicy::default()).unwrap();
        assert_eq!(
            selected.limits,
            ReceiverLimits {
                decoder_latency_ms: Some(25),
                skip_interval_ms: Some(1000),
                automatic_rate_change: true,
            }
        );
        assert!(selected.wire.ends_with("00 0000 0000 00 none none"));
        assert_eq!(ReceiverLimits::decode(0, 1).skip_interval_ms, Some(0));
        assert_eq!(ReceiverLimits::decode(0, 0x0e).skip_interval_ms, None);
        assert_eq!(
            negotiate(RS, None, VideoPolicy::default()).unwrap().limits,
            ReceiverLimits::decode(0, 0)
        );
    }

    #[test]
    fn native_must_be_advertised_and_level_must_cover_motion() {
        let auto = negotiate(RS, None, VideoPolicy::default()).unwrap();
        assert!(auto.wire.starts_with("00 00 02 08 00000080 "));
        assert!(!auto.timings.iter().any(|t| t.width >= 1600 && t.fps == 60));
        let motion = negotiate(
            RS,
            None,
            VideoPolicy {
                priority: Priority::Motion,
                ..Default::default()
            },
        )
        .unwrap();
        assert!(motion.wire.starts_with("00 00 02 08 00000000 00000800 "));
        let latency = negotiate(
            RS,
            None,
            VideoPolicy {
                priority: Priority::LowLatency,
                ..Default::default()
            },
        )
        .unwrap();
        assert!(latency.wire.starts_with("00 00 02 08 00000040 "));
    }
    #[test]
    fn descriptors_do_not_cross_and_each_family_round_trips() {
        let caps = "00 00 02 08 00000000 00000000 00000200 00 0000 0000 00 none none,01 10 00000000 00200000 00000000 00 0000 0000 00 none none";
        for (w, h, profile) in [
            (1600, 900, H264Profile::ConstrainedBaseline),
            (960, 540, H264Profile::High),
        ] {
            let policy = VideoPolicy {
                timing: Some(Timing {
                    width: w,
                    height: h,
                    fps: 60,
                }),
                ..Default::default()
            };
            let sel = negotiate(caps, None, policy).unwrap();
            assert_eq!(
                selected(&sel.wire),
                Some(VideoMode {
                    size: (w, h),
                    fps: 60,
                    profile
                })
            );
        }
    }
    #[test]
    fn level_32_allows_1080p24_and_25_but_not_generic_1080p30() {
        let caps = "38 00 02 02 00011080 00000000 00000000 00 0000 0000 00 none none";
        let modes = negotiate(caps, None, VideoPolicy::default())
            .unwrap()
            .timings;
        assert_eq!(modes.iter().map(|t| t.fps).collect::<Vec<_>>(), [25, 24]);
    }

    #[test]
    fn stale_timing_and_malformed_tail() {
        let policy = VideoPolicy {
            timing: Some(Timing {
                width: 1920,
                height: 1080,
                fps: 60,
            }),
            ..Default::default()
        };
        assert!(
            negotiate(RS, None, policy)
                .unwrap()
                .wire
                .contains(" 00000080 ")
        );
        for bad in [
            format!("{RS} junk"),
            RS.replace("none none", "none"),
            RS.replace("none none", "none xyz"),
        ] {
            assert!(negotiate(&bad, None, policy).is_none());
        }
    }

    #[test]
    fn native_and_invalid_descriptors() {
        let caps = "30 00 02 10 000000c0 00000000 00000000 00 0000 0000 00 none none";
        assert_eq!(
            selected(&negotiate(caps, None, VideoPolicy::default()).unwrap().wire)
                .unwrap()
                .fps,
            60
        );
        for bad in [
            "none",
            "00 00 01 01 80000000 00000000 00000000",
            "00 00 02 01 +0000020 00000000 00000000",
            "00 00 01 01 00000020 00000000 00000000,01",
        ] {
            assert!(negotiate(bad, None, VideoPolicy::default()).is_none());
        }
    }
}
