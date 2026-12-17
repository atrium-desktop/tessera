//! Minimalist cool-white perimeter glow controller for active Workspace Agent
//! Interaction Domains (ADR-0315).
//!
//! Owns animation phase, fade-in/fade-out envelope, action pulse decay, exact
//! four-strip damage geometry, and the lazily created
//! [`tessera_material::WorkspaceGlowFilter`]. When no Agent Interaction Domain
//! is active and the fade has settled, the controller costs zero GPU work,
//! zero VRAM, and zero hardware-plane blockers.

use std::collections::BTreeMap;
use std::time::{Duration, Instant};

use tessera_primitives::{Point, Rect, Size};

/// Fade-in duration when an Agent Interaction Domain becomes active.
const FADE_IN: Duration = Duration::from_millis(220);
/// Fade-out duration after all Agent Interaction Domains become inactive.
const FADE_OUT: Duration = Duration::from_millis(300);
/// Decay window for the transient pulse boost on Agent activity.
const PULSE_DECAY: Duration = Duration::from_millis(450);
/// Nominal logical inward thickness of the perimeter glow strip (logical px).
const LOGICAL_BAND_PX: f32 = 28.0;
/// Nominal logical corner radius for the rounded perimeter SDF (logical px).
const LOGICAL_CORNER_RADIUS: f32 = 16.0;
/// Minimum/maximum physical strip thickness (physical px).
const MIN_BAND_PX: u32 = 16;
const MAX_BAND_PX: u32 = 72;

/// Compositor-owned runtime state for the Workspace Edge Glow shader pass.
///
/// Holds one lazily created [`tessera_material::WorkspaceGlowFilter`] per
/// render target key (connector name for per-output DRM targets, or a union
/// key for single-surface/nested presentation) so concurrent multi-output
/// frames never contend on the same `OPTICS_GFX_MAX_FRAMES_IN_FLIGHT` slot.
pub(super) struct WorkspaceGlowState {
    filters: BTreeMap<String, tessera_material::WorkspaceGlowFilter>,
    filter_failed: bool,
    origin: Instant,
    last_tick: Option<Instant>,
    intensity: f32,
    pulse: f32,
    last_damage_sequence: u64,
    was_visible: bool,
}

impl WorkspaceGlowState {
    pub(super) fn new(now: Instant) -> Self {
        Self {
            filters: BTreeMap::new(),
            filter_failed: false,
            origin: now,
            last_tick: None,
            intensity: 0.0,
            pulse: 0.0,
            last_damage_sequence: 0,
            was_visible: false,
        }
    }

    /// Advance the fade envelope and action pulse for this frame.
    ///
    /// Returns `true` when the perimeter strips need repainting this frame
    /// (because the glow is animating, transitioning, or just finished fading
    /// out so the final retirement frame clears the strips).
    pub(super) fn advance(
        &mut self,
        now: Instant,
        agent_active: bool,
        damage_sequence: u64,
        reduced_motion: bool,
    ) -> bool {
        let dt = self
            .last_tick
            .map(|prev| now.saturating_duration_since(prev).as_secs_f32())
            .unwrap_or(0.0)
            .min(0.1);
        self.last_tick = Some(now);

        if agent_active && damage_sequence != self.last_damage_sequence {
            self.last_damage_sequence = damage_sequence;
            if !reduced_motion {
                self.pulse = 1.0;
            }
        } else if !agent_active {
            self.last_damage_sequence = damage_sequence;
        }

        let prev_intensity = self.intensity;
        let prev_pulse = self.pulse;
        let target = if agent_active { 1.0 } else { 0.0 };

        if reduced_motion {
            self.intensity = target;
            self.pulse = 0.0;
        } else {
            if self.intensity < target {
                self.intensity = (self.intensity + dt / FADE_IN.as_secs_f32()).min(target);
            } else if self.intensity > target {
                self.intensity = (self.intensity - dt / FADE_OUT.as_secs_f32()).max(target);
            }
            if self.pulse > 0.0 {
                self.pulse = (self.pulse - dt / PULSE_DECAY.as_secs_f32()).max(0.0);
            }
        }

        let visible_now = self.is_visible();
        let transitioned = visible_now != self.was_visible
            || (self.intensity - prev_intensity).abs() > f32::EPSILON
            || (self.pulse - prev_pulse).abs() > f32::EPSILON;
        self.was_visible = visible_now;

        if !visible_now {
            self.last_tick = None;
        }

        transitioned || (visible_now && !reduced_motion)
    }

    /// Whether the glow is currently visible (or mid-fade) and therefore must
    /// keep presentation on Primary (`OutputSceneBlockers::workspace_glow_active`).
    #[inline]
    pub(super) fn is_visible(&self) -> bool {
        self.intensity > 0.001
    }

    /// Whether the compositor should schedule another animation frame for the
    /// perimeter shimmer or fade. Under `reduced_motion`, returns `false` once
    /// settled so quiescent frames stay at zero wakeups.
    #[inline]
    pub(super) fn needs_animation_tick(&self, reduced_motion: bool) -> bool {
        if reduced_motion {
            false
        } else {
            self.is_visible()
        }
    }

    /// Physical band thickness scaled for the output DPI.
    pub(super) fn band_px(scale: f32) -> u32 {
        let clamped_scale = if scale.is_finite() && scale > 0.0 {
            scale
        } else {
            1.0
        };
        ((LOGICAL_BAND_PX * clamped_scale).round() as u32).clamp(MIN_BAND_PX, MAX_BAND_PX)
    }

    /// Four disjoint physical border strip rectangles (top, bottom, left, right)
    /// covering the exact footprint of the perimeter glow shader for `bounds`.
    pub(super) fn damage_rects_for_rect(bounds: Rect, band_px: u32) -> Vec<Rect> {
        if bounds.size.w <= 0 || bounds.size.h <= 0 {
            return Vec::new();
        }
        let max_band = (bounds.size.w.min(bounds.size.h) / 2).max(1);
        let b = (band_px as i32).clamp(1, max_band);
        let ox = bounds.origin.x;
        let oy = bounds.origin.y;
        let w = bounds.size.w;
        let h = bounds.size.h;
        let mut rects = Vec::with_capacity(4);
        // Top strip
        rects.push(Rect {
            origin: Point { x: ox, y: oy },
            size: Size { w, h: b },
        });
        // Bottom strip
        rects.push(Rect {
            origin: Point {
                x: ox,
                y: oy + h - b,
            },
            size: Size { w, h: b },
        });
        let inner_h = h - 2 * b;
        if inner_h > 0 {
            // Left strip (between top and bottom)
            rects.push(Rect {
                origin: Point { x: ox, y: oy + b },
                size: Size { w: b, h: inner_h },
            });
            // Right strip (between top and bottom)
            rects.push(Rect {
                origin: Point {
                    x: ox + w - b,
                    y: oy + b,
                },
                size: Size { w: b, h: inner_h },
            });
        }
        rects
    }

    /// Four disjoint physical border strip rectangles for a single origin-zero
    /// output of `output_w x output_h`.
    pub(super) fn damage_rects(output_w: u32, output_h: u32, band_px: u32) -> Vec<Rect> {
        Self::damage_rects_for_rect(Rect::new(0, 0, output_w as i32, output_h as i32), band_px)
    }

    /// Dispatch the perimeter glow compute shader for `target_key` on `frame` if
    /// visible. Each physical output connector uses its own filter instance so
    /// multi-output frames never collide on frame-in-flight slab slots.
    #[allow(clippy::too_many_arguments)]
    pub(super) fn prepare<'a>(
        &'a mut self,
        target_key: &str,
        device: &optics_gfx::Device,
        frame: &optics_gfx::Frame<'_>,
        output_w: u32,
        output_h: u32,
        scale: f32,
        now: Instant,
        reduced_motion: bool,
    ) -> Option<tessera_material::WorkspaceGlowOutput<'a>> {
        if !self.is_visible() || output_w == 0 || output_h == 0 || self.filter_failed {
            return None;
        }
        if !self.filters.contains_key(target_key) {
            match tessera_material::WorkspaceGlowFilter::new(device) {
                Ok(filter) => {
                    self.filters.insert(target_key.to_owned(), filter);
                }
                Err(error) => {
                    log::warn!("compositor: workspace glow filter unavailable: {error}");
                    self.filter_failed = true;
                    return None;
                }
            }
        }
        let filter = self.filters.get_mut(target_key)?;
        let band_px = Self::band_px(scale);
        let corner_radius = LOGICAL_CORNER_RADIUS * scale.max(1.0);
        let time_s = now.saturating_duration_since(self.origin).as_secs_f32();
        match filter.apply(
            frame,
            &tessera_material::WorkspaceGlowParams {
                output_width: output_w,
                output_height: output_h,
                band_px,
                corner_radius,
                time_s,
                intensity: self.intensity,
                pulse: self.pulse,
                reduced_motion,
            },
        ) {
            Ok(output) => Some(output),
            Err(error) => {
                log::warn!("compositor: workspace glow dispatch failed: {error}");
                None
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn four_damage_strips_are_disjoint_and_leave_interior_untouched() {
        let rects = WorkspaceGlowState::damage_rects(1920, 1080, 32);
        assert_eq!(rects.len(), 4);
        // Top, bottom, left, right
        assert_eq!(rects[0], Rect::new(0, 0, 1920, 32));
        assert_eq!(rects[1], Rect::new(0, 1048, 1920, 32));
        assert_eq!(rects[2], Rect::new(0, 32, 32, 1016));
        assert_eq!(rects[3], Rect::new(1888, 32, 32, 1016));
        // Pairwise disjoint
        for i in 0..rects.len() {
            for j in (i + 1)..rects.len() {
                let a = rects[i];
                let b = rects[j];
                let overlaps = a.origin.x < b.origin.x + b.size.w
                    && b.origin.x < a.origin.x + a.size.w
                    && a.origin.y < b.origin.y + b.size.h
                    && b.origin.y < a.origin.y + a.size.h;
                assert!(!overlaps, "strips {i} and {j} must not overlap");
            }
        }
    }

    #[test]
    fn fade_in_out_and_reduced_motion_quiescence() {
        let t0 = Instant::now();
        let mut glow = WorkspaceGlowState::new(t0);
        assert!(!glow.is_visible());

        // Under reduced motion, activates immediately and requires no periodic tick.
        assert!(glow.advance(t0 + Duration::from_millis(16), true, 1, true));
        assert!(glow.is_visible());
        assert!(!glow.needs_animation_tick(true));
        // Subsequent steady frame needs no repaint.
        assert!(!glow.advance(t0 + Duration::from_millis(32), true, 1, true));

        // Deactivation triggers one retirement repaint and returns to invisible.
        assert!(glow.advance(t0 + Duration::from_millis(48), false, 1, true));
        assert!(!glow.is_visible());
        assert!(!glow.advance(t0 + Duration::from_millis(64), false, 1, true));
    }

    #[test]
    fn dual_monitor_damage_covers_inner_seam_edges_of_each_output() {
        let left_output = Rect::new(0, 0, 1920, 1080);
        let right_output = Rect::new(1920, 0, 1920, 1080);
        let mut rects = WorkspaceGlowState::damage_rects_for_rect(left_output, 32);
        rects.extend(WorkspaceGlowState::damage_rects_for_rect(right_output, 32));
        assert_eq!(rects.len(), 8);
        // Right edge of left monitor and left edge of right monitor are both present.
        assert!(rects.contains(&Rect::new(1888, 32, 32, 1016)));
        assert!(rects.contains(&Rect::new(1920, 32, 32, 1016)));
    }
}
