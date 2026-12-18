//! Orthogonal telemetry facets and intent-first diagnostic profiles (ADR-0329).

use serde::{Deserialize, Serialize};

/// Bitmask constants identifying orthogonal observation domains.
pub struct Facet;

impl Facet {
    /// Scheduler wait/wake, retries, backoff streaks, and `timeout=0` detection.
    pub const PACING: u32 = 1 << 0;
    /// Direct-scanout/composited path selection, KMS commits, flips, and vblank gaps.
    pub const SCANOUT: u32 = 1 << 1;
    /// Wayland client commits, staged DMA-BUF acquire-fence hold times, and callbacks.
    pub const APP_FRAME: u32 = 1 << 2;

    /// Union of all defined facet bits.
    pub const ALL: u32 = Self::PACING | Self::SCANOUT | Self::APP_FRAME;
}

/// Intent-first diagnostic profiles for human-friendly CLI invocations.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum DiagnosticProfile {
    /// Default all-around stutter & freeze diagnosis (`pacing | scanout | app_frame`).
    Stutter,
    /// Fullscreen direct-scanout & KMS bypass diagnosis (`pacing | scanout | app_frame`).
    DirectScanout,
    /// Frame scheduler & vblank pacing diagnosis (`pacing | scanout`).
    Pacing,
    /// All active telemetry facets (`all`).
    Full,
}

impl DiagnosticProfile {
    /// Parse a CLI profile name.
    pub fn from_name(name: &str) -> Option<Self> {
        match name.trim().to_ascii_lowercase().as_str() {
            "stutter" | "freeze" | "default" => Some(Self::Stutter),
            "direct-scanout" | "scanout" | "fullscreen" => Some(Self::DirectScanout),
            "pacing" | "vblank" => Some(Self::Pacing),
            "full" | "all" => Some(Self::Full),
            _ => None,
        }
    }

    /// Canonical kebab-case profile name.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Stutter => "stutter",
            Self::DirectScanout => "direct-scanout",
            Self::Pacing => "pacing",
            Self::Full => "full",
        }
    }

    /// Bitmask of facets enabled by this profile.
    #[must_use]
    pub const fn facets(self) -> u32 {
        match self {
            Self::Stutter | Self::DirectScanout => {
                Facet::PACING | Facet::SCANOUT | Facet::APP_FRAME
            }
            Self::Pacing => Facet::PACING | Facet::SCANOUT,
            Self::Full => Facet::ALL,
        }
    }
}

/// Parse a comma-separated facet list (e.g. `pacing,scanout,app_frame`).
pub fn parse_facets_csv(raw: &str) -> Result<u32, String> {
    let mut mask = 0u32;
    for token in raw.split(',').map(str::trim).filter(|s| !s.is_empty()) {
        match token.to_ascii_lowercase().as_str() {
            "pacing" => mask |= Facet::PACING,
            "scanout" => mask |= Facet::SCANOUT,
            "app_frame" | "app-frame" | "app" => mask |= Facet::APP_FRAME,
            "all" => mask |= Facet::ALL,
            other => {
                return Err(format!(
                    "unknown facet '{other}' (expected pacing, scanout, app_frame, or all)"
                ));
            }
        }
    }
    if mask == 0 {
        return Err("at least one facet must be specified".into());
    }
    Ok(mask)
}

/// Format a facet bitmask into a human-readable comma-separated string.
#[must_use]
pub fn format_facets(mask: u32) -> String {
    let mut names = Vec::new();
    if mask & Facet::PACING != 0 {
        names.push("pacing");
    }
    if mask & Facet::SCANOUT != 0 {
        names.push("scanout");
    }
    if mask & Facet::APP_FRAME != 0 {
        names.push("app_frame");
    }
    if names.is_empty() {
        "none".into()
    } else {
        names.join(",")
    }
}
