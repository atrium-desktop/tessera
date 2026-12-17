//! Pixel counters and opt-in GPU samples for compositor-owned presentation surfaces.

use super::FrameDamage;
use optics_gfx::Frame;
use optics_gfx::sys as gfx;
use std::{
    ffi::CStr,
    num::NonZeroU64,
    sync::atomic::{AtomicU64, Ordering},
};
use tessera_composite::presentation::FramePixels;

const LOG_TARGET: &str = "tessera::gpu_frame";
pub(super) const CPU_TARGET: &str = "tessera::cpu_frame";

/// Exclusive wall times on the native output recording path. Each boundary
/// closes the previous interval. Emit once after submission so observer I/O
/// does not run between Vulkan recording calls.
#[derive(Default)]
pub(super) struct CpuRecording {
    last_us: Option<u64>,
    intervals: [u64; 11],
}

impl CpuRecording {
    pub(super) fn start() -> Self {
        Self {
            last_us: log::log_enabled!(target: CPU_TARGET, log::Level::Trace)
                .then(|| tessera_wayland::monotonic_ns() / 1_000),
            ..Default::default()
        }
    }

    pub(super) fn end_stage(&mut self, stage: CpuStage) {
        if let Some(last) = self.last_us.as_mut() {
            let now = tessera_wayland::monotonic_ns() / 1_000;
            self.intervals[stage as usize] += now.saturating_sub(*last);
            *last = now;
        }
    }

    pub(super) fn report(&self, sample: Option<NonZeroU64>, assessment: u64) {
        if self.last_us.is_some()
            && let Some(frame) = sample
        {
            let [
                queries,
                scene,
                capture,
                filter,
                begin,
                desktop,
                chrome,
                overlays,
                finish,
                transform,
                markers,
            ] = self.intervals;
            let draw = desktop + chrome + overlays;
            log::trace!(target: CPU_TARGET, "frame={frame} assessment={assessment} queries_us={queries} scene_us={scene} capture_us={capture} filter_us={filter} begin_us={begin} draw_us={draw} draw_desktop_us={desktop} draw_chrome_us={chrome} draw_overlays_us={overlays} end_us={finish} transform_us={transform} markers_us={markers}");
        }
    }
}

pub(super) enum CpuStage {
    Queries,
    Scene,
    Capture,
    Filter,
    Begin,
    DrawDesktop,
    DrawChrome,
    DrawOverlays,
    End,
    Transform,
    Markers,
}

pub(super) fn damage_kind(damage: &FrameDamage) -> &'static str {
    match damage {
        FrameDamage::Full => "full",
        FrameDamage::None => "none",
        FrameDamage::Area(_) => "area",
    }
}

const SLOTS: usize = gfx::OPTICS_GFX_MAX_FRAMES_IN_FLIGHT as usize;
static NEXT_SAMPLE: AtomicU64 = AtomicU64::new(1);

#[derive(Clone, Copy)]
struct Sample {
    record_start_mono_us: u64,
    id: NonZeroU64,
    assessment: u64,
    image_index: u32,
    damage_px: u64,
    repaint_px: u64,
    repaint_rects: usize,
    repaint_bbox_px: u64,
    output_px: u64,
}

/// Query results belong to the previous submission in a slot. Keeping its
/// metadata with the surface also discards it when a target is replaced.
#[derive(Default)]
pub(super) struct GpuTiming {
    record_start_mono_us: u64,
    pending: [Option<Sample>; SLOTS],
}

impl GpuTiming {
    pub(super) fn begin(
        &mut self,
        frame: &Frame<'_>,
        target: &str,
        damage: &FrameDamage,
        repaint: &FrameDamage,
        assessment: u64,
        pixels: &mut FramePixels,
    ) -> Option<NonZeroU64> {
        let (width, height) = frame.surface_size();
        let output_px = u64::from(width) * u64::from(height);
        let damage_px = damage_pixels(damage, output_px);
        let repaint_px = damage_pixels(repaint, output_px);
        pixels.accumulate(FramePixels {
            damage: damage_px,
            repaint: repaint_px,
            target: output_px,
        });

        let gpu_trace = log::log_enabled!(target: LOG_TARGET, log::Level::Trace);
        if !gpu_trace
            && !log::log_enabled!(target: CPU_TARGET, log::Level::Trace)
            && !log::log_enabled!(target: "tessera::scanout", log::Level::Trace)
        {
            return None;
        }
        let record_start_mono_us = tessera_wayland::monotonic_ns() / 1_000;
        self.record_start_mono_us = record_start_mono_us;
        if !gpu_trace {
            return NonZeroU64::new(NEXT_SAMPLE.fetch_add(1, Ordering::Relaxed));
        }
        let pending = self.pending.get_mut(frame.index() as usize)?;
        if let Some(sample) = pending.take() {
            let sample_age_us = record_start_mono_us.saturating_sub(sample.record_start_mono_us);
            if let Err(error) = frame.collect_timestamps(|label, ms| {
                let stage = label.to_string_lossy();
                log::trace!(
                    target: LOG_TARGET,
                    "target={target} frame={} slot={} image_index={} assessment={} sample_age_us={sample_age_us} damage_px={} repaint_px={} repaint_rects={} repaint_bbox_px={} output_px={} stage={stage} gpu_ms={:.3} record_start_mono_us={}",
                    sample.id,
                    frame.index(),
                    sample.image_index,
                    sample.assessment,
                    sample.damage_px,
                    sample.repaint_px,
                    sample.repaint_rects,
                    sample.repaint_bbox_px,
                    sample.output_px,
                    ms,
                    sample.record_start_mono_us,
                );
            }) {
                log::warn!(target: LOG_TARGET, "target={target} frame={} timestamp collection failed: {error}", sample.id);
            }
        }
        frame.timestamp_uploads(c"upload-batches");
        let id = NonZeroU64::new(NEXT_SAMPLE.fetch_add(1, Ordering::Relaxed))?;
        let (repaint_rects, repaint_bbox_px) = damage_shape(repaint, output_px);
        *pending = Some(Sample {
            record_start_mono_us,
            id,
            assessment,
            image_index: frame.image_index(),
            damage_px,
            repaint_px,
            repaint_rects,
            repaint_bbox_px,
            output_px,
        });
        Some(id)
    }

    /// Emit CPU boundaries on submission, including the final frame before
    /// a slot is retired. The lightweight window trace needs no GPU queries.
    pub(super) fn submitted(&self, sample: Option<NonZeroU64>, elapsed_us: u32) {
        let Some(frame) = sample else { return };
        let target = if log::log_enabled!(target: LOG_TARGET, log::Level::Trace) {
            LOG_TARGET
        } else if log::log_enabled!(target: "tessera::scanout", log::Level::Trace)
            && (log::log_enabled!(target: "tessera::app_frame", log::Level::Trace)
                || log::log_enabled!(target: "tessera::flip_detail", log::Level::Trace))
        {
            "tessera::scanout"
        } else {
            return;
        };
        let now_us = tessera_wayland::monotonic_ns() / 1_000;
        log::trace!(target: target,
            "frame={frame} record_start_mono_us={} submit_return_mono_us={now_us} frame_submit_cpu_us={elapsed_us}",
            self.record_start_mono_us);
    }
}

fn rect_pixels(rect: tessera_primitives::Rect) -> u64 {
    u64::from(rect.size.w.max(0) as u32) * u64::from(rect.size.h.max(0) as u32)
}

fn damage_pixels(damage: &FrameDamage, output_px: u64) -> u64 {
    match damage {
        FrameDamage::Full => output_px,
        FrameDamage::None => 0,
        FrameDamage::Area(rects) => rects
            .iter()
            .copied()
            .map(rect_pixels)
            .fold(0, u64::saturating_add)
            .min(output_px),
    }
}

pub(super) fn damage_shape(damage: &FrameDamage, output_px: u64) -> (usize, u64) {
    match damage {
        FrameDamage::Full => (1, output_px),
        FrameDamage::None => (0, 0),
        FrameDamage::Area(rects) => (
            rects.len(),
            damage.area_union().map_or(0, rect_pixels).min(output_px),
        ),
    }
}

pub(super) fn begin(enabled: bool, frame: &Frame<'_>, stage: &'static CStr) {
    if enabled && log::log_enabled!(target: LOG_TARGET, log::Level::Trace) {
        frame.timestamp_begin(stage);
    }
}

pub(super) fn end(enabled: bool, frame: &Frame<'_>) {
    if enabled && log::log_enabled!(target: LOG_TARGET, log::Level::Trace) {
        frame.timestamp_end();
    }
}
