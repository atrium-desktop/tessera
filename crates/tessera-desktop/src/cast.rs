//! Video preferences and the most recent receiver capabilities. No wire bitmaps here.
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Timing {
    pub width: u32,
    pub height: u32,
    pub fps: u32,
}

impl std::fmt::Display for Timing {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}×{} · {} fps", self.width, self.height, self.fps)
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Priority {
    #[default]
    Auto,
    Quality,
    Motion,
    LowLatency,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct VideoPolicy {
    pub priority: Priority,
    pub timing: Option<Timing>,
    /// None enables automatic peak selection.
    pub peak_mbps: Option<u8>,
}

impl VideoPolicy {
    pub fn validate(&self) -> Result<(), &'static str> {
        if self.peak_mbps.is_some_and(|n| !(1..=20).contains(&n)) {
            return Err("cast peak must be 1..=20 Mbit/s");
        }
        if let Some(t) = self.timing
            && (!(640..=1920).contains(&t.width)
                || !(360..=1200).contains(&t.height)
                || !matches!(t.fps, 24 | 25 | 30 | 50 | 60))
        {
            return Err("invalid cast timing");
        }
        Ok(())
    }
}

#[derive(Clone, Default, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct CastPreferences {
    pub default: VideoPolicy,
    pub devices: BTreeMap<String, VideoPolicy>,
}

impl CastPreferences {
    pub fn policy(&self, id: &str) -> VideoPolicy {
        self.devices.get(id).copied().unwrap_or(self.default)
    }

    pub fn validate(&self) -> Result<(), &'static str> {
        self.default.validate()?;
        if self.devices.len() > 64 {
            return Err("too many cast device overrides");
        }
        for (id, policy) in &self.devices {
            if id.is_empty() || id.len() > 256 || id.chars().any(char::is_control) {
                return Err("invalid cast device identifier");
            }
            policy.validate()?;
        }
        Ok(())
    }
}

/// Session-scoped evidence. Revalidate against each new handshake.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ReceiverModes {
    pub id: String,
    pub name: String,
    pub timings: Vec<Timing>,
    pub selected: Timing,
    pub peak_mbps: u8,
}
