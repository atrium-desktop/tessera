//! Layered, cross-machine performance verification suite (see
//! `docs/dev/standards/performance.md`).
//!
//! - **Layer 1 (CI hard gate, hardware-independent):** deterministic work
//!   invariants across all 6 canonical scenarios (`S1..S6`: `repaint_px /
//!   output_px`, disjoint rectangle preservation, zero idle/occluded redraws,
//!   and multi-window CPU occlusion culling correctness).
//! - **Layer 2 (cross-machine normalized benchmark):** ABBA-interleaved GPU
//!   offscreen timing (24 warm-up + 2×120 measured frames per GPU scenario)
//!   plus CPU damage-assessment microbenchmarks (`N=4` vs `N=64` scaling),
//!   reporting dimensionless cross-machine ratios (`speedup_ratio`,
//!   `jitter_ratio`, refresh-budget percentages, hardware tier) and writing a
//!   typed schema-v1 JSON report (`TESSERA_PERF_REPORT_JSON`).

use std::collections::HashMap;
use std::fmt::Write as _;
use std::path::Path;
use std::time::Instant;

use serde::{Deserialize, Serialize};
use tessera_primitives::{Point, Rect, Size, SurfaceGeometry};

use super::*;
use crate::presentation::{ClientDamageTracker, DesktopOcclusion, FrameDamage, SurfaceDamageFrame};

const OUTPUT_SIZE: (u32, u32) = (3072, 1920);
const OUTPUT_SCALE: f32 = 2.0;
const OUTPUT_PX: u64 = (OUTPUT_SIZE.0 as u64) * (OUTPUT_SIZE.1 as u64);

const WARMUP_FRAMES: usize = 24;
const SAMPLE_FRAMES: usize = 120;
const CPU_BENCH_ITERS: usize = 400;

const fn rect(x: i32, y: i32, w: i32, h: i32) -> Rect {
    Rect {
        origin: Point { x, y },
        size: Size { w, h },
    }
}

const DECLARED_FULL_OPAQUE: [Rect; 1] = [rect(0, 0, i32::MAX, i32::MAX)];
const S2_SMALL_PATCH: [Rect; 1] = [rect(120, 80, 64, 16)];
const S6_TOP_PATCH: [Rect; 1] = [rect(40, 40, 120, 80)];

// ---------------------------------------------------------------------------
// Single source of truth for canonical scenarios S1..S6
// ---------------------------------------------------------------------------

#[derive(Clone, Copy)]
enum PixelPool {
    Back4k,
    CoverBig,
    MidWin,
    DockBar,
}

#[derive(Clone, Copy)]
struct LayerSpec {
    id: usize,
    width: i32,
    height: i32,
    pos: Point,
    pool: PixelPool,
}

#[derive(Clone, Copy)]
enum UpdateSpec {
    /// Static frame: clear initial damage, bump no generation.
    Idle,
    /// Bump generation on listed frame indices with full-surface damage.
    FullFrames(&'static [usize]),
    /// Bump generation on one frame with a localized logical damage patch.
    Patch {
        index: usize,
        rects: &'static [Rect],
    },
}

#[derive(Clone, Copy)]
struct WorkGate {
    zero_work: bool,
    max_repaint_ratio: f64,
    min_repaint_px: u64,
    min_rects: usize,
    max_rects: Option<usize>,
    /// Optional upper bound on `repaint_px * 100 / bbox_px` (prevents bbox collapse).
    max_bbox_fill_pct: Option<u64>,
}

#[derive(Clone, Copy)]
struct CanonicalScenario {
    id: &'static str,
    name: &'static str,
    layers: &'static [LayerSpec],
    update: UpdateSpec,
    gate: WorkGate,
}

const CANONICAL_SCENARIOS: [CanonicalScenario; 6] = [
    CanonicalScenario {
        id: "S1",
        name: "idle_desktop",
        layers: &[LayerSpec {
            id: 1,
            width: 3072,
            height: 1920,
            pos: Point { x: 0, y: 0 },
            pool: PixelPool::Back4k,
        }],
        update: UpdateSpec::Idle,
        gate: WorkGate {
            zero_work: true,
            max_repaint_ratio: 0.0,
            min_repaint_px: 0,
            min_rects: 0,
            max_rects: Some(0),
            max_bbox_fill_pct: None,
        },
    },
    CanonicalScenario {
        id: "S2",
        name: "small_region_damage",
        layers: &[LayerSpec {
            id: 1,
            width: 3072,
            height: 1920,
            pos: Point { x: 0, y: 0 },
            pool: PixelPool::Back4k,
        }],
        update: UpdateSpec::Patch {
            index: 0,
            rects: &S2_SMALL_PATCH,
        },
        gate: WorkGate {
            zero_work: false,
            max_repaint_ratio: 0.02,
            min_repaint_px: 1,
            min_rects: 1,
            max_rects: Some(1),
            max_bbox_fill_pct: None,
        },
    },
    CanonicalScenario {
        id: "S3",
        name: "covered_video_4k",
        layers: &[
            LayerSpec {
                id: 1,
                width: 3072,
                height: 1920,
                pos: Point { x: 0, y: 0 },
                pool: PixelPool::Back4k,
            },
            LayerSpec {
                id: 2,
                width: 2934,
                height: 1794,
                pos: Point { x: 29, y: 26 },
                pool: PixelPool::CoverBig,
            },
        ],
        update: UpdateSpec::FullFrames(&[0]),
        gate: WorkGate {
            zero_work: false,
            max_repaint_ratio: 0.25,
            min_repaint_px: OUTPUT_PX - 2934 * 1794,
            min_rects: 2,
            max_rects: None,
            max_bbox_fill_pct: None,
        },
    },
    CanonicalScenario {
        id: "S4",
        name: "disjoint_window_and_dock",
        layers: &[
            LayerSpec {
                id: 1,
                width: 600,
                height: 400,
                pos: Point { x: 468, y: 200 },
                pool: PixelPool::MidWin,
            },
            LayerSpec {
                id: 2,
                width: 480,
                height: 96,
                pos: Point { x: 528, y: 890 },
                pool: PixelPool::DockBar,
            },
        ],
        update: UpdateSpec::FullFrames(&[0, 1]),
        gate: WorkGate {
            zero_work: false,
            max_repaint_ratio: 0.20,
            min_repaint_px: 1,
            min_rects: 2,
            max_rects: None,
            max_bbox_fill_pct: Some(45),
        },
    },
    CanonicalScenario {
        id: "S5",
        name: "deep_occlusion_stack",
        layers: &[
            LayerSpec {
                id: 1,
                width: 400,
                height: 300,
                pos: Point { x: 200, y: 200 },
                pool: PixelPool::MidWin,
            },
            LayerSpec {
                id: 2,
                width: 500,
                height: 400,
                pos: Point { x: 180, y: 180 },
                pool: PixelPool::MidWin,
            },
            LayerSpec {
                id: 3,
                width: 1200,
                height: 900,
                pos: Point { x: 100, y: 100 },
                pool: PixelPool::CoverBig,
            },
            LayerSpec {
                id: 4,
                width: 300,
                height: 200,
                pos: Point { x: 900, y: 500 },
                pool: PixelPool::DockBar,
            },
        ],
        update: UpdateSpec::FullFrames(&[0]),
        gate: WorkGate {
            zero_work: true,
            max_repaint_ratio: 0.0,
            min_repaint_px: 0,
            min_rects: 0,
            max_rects: Some(0),
            max_bbox_fill_pct: None,
        },
    },
    CanonicalScenario {
        id: "S6",
        name: "multi_layer_top_update",
        layers: &[
            LayerSpec {
                id: 1,
                width: 3072,
                height: 1920,
                pos: Point { x: 0, y: 0 },
                pool: PixelPool::Back4k,
            },
            LayerSpec {
                id: 2,
                width: 2934,
                height: 1794,
                pos: Point { x: 29, y: 26 },
                pool: PixelPool::CoverBig,
            },
            LayerSpec {
                id: 3,
                width: 600,
                height: 400,
                pos: Point { x: 468, y: 200 },
                pool: PixelPool::MidWin,
            },
        ],
        update: UpdateSpec::Patch {
            index: 2,
            rects: &S6_TOP_PATCH,
        },
        gate: WorkGate {
            zero_work: false,
            max_repaint_ratio: 0.05,
            min_repaint_px: 1,
            min_rects: 1,
            max_rects: Some(1),
            max_bbox_fill_pct: None,
        },
    },
];

struct PixelBuffers {
    back_4k: Vec<u8>,
    cover_big: Vec<u8>,
    mid_win: Vec<u8>,
    dock_bar: Vec<u8>,
}

impl PixelBuffers {
    fn empty() -> Self {
        Self {
            back_4k: Vec::new(),
            cover_big: Vec::new(),
            mid_win: Vec::new(),
            dock_bar: Vec::new(),
        }
    }

    fn allocated() -> Self {
        Self {
            back_4k: [110u8, 60, 50, 255].repeat(3072 * 1920),
            cover_big: [35u8, 170, 205, 255].repeat(2934 * 1794),
            mid_win: [60u8, 130, 220, 255].repeat(600 * 400),
            dock_bar: [40u8, 40, 48, 255].repeat(480 * 96),
        }
    }

    fn slice(&self, pool: PixelPool) -> &[u8] {
        match pool {
            PixelPool::Back4k => &self.back_4k,
            PixelPool::CoverBig => &self.cover_big,
            PixelPool::MidWin => &self.mid_win,
            PixelPool::DockBar => &self.dock_bar,
        }
    }
}

fn damage_metrics(damage: &FrameDamage, output_size: (u32, u32)) -> (u64, u64, usize) {
    let full = u64::from(output_size.0) * u64::from(output_size.1);
    match damage {
        FrameDamage::None => (0, 0, 0),
        FrameDamage::Full => (full, full, 1),
        FrameDamage::Area(rects) => {
            let area: u64 = rects
                .iter()
                .map(|r| u64::from(r.size.w.max(0) as u32) * u64::from(r.size.h.max(0) as u32))
                .sum();
            let (mut min_x, mut min_y, mut max_x, mut max_y) =
                (i32::MAX, i32::MAX, i32::MIN, i32::MIN);
            for r in rects {
                min_x = min_x.min(r.origin.x);
                min_y = min_y.min(r.origin.y);
                max_x = max_x.max(r.origin.x + r.size.w);
                max_y = max_y.max(r.origin.y + r.size.h);
            }
            let bbox = if rects.is_empty() {
                0
            } else {
                u64::from((max_x - min_x).max(0) as u32) * u64::from((max_y - min_y).max(0) as u32)
            };
            (area, bbox, rects.len())
        }
    }
}

fn assess(
    tracker: &mut ClientDamageTracker,
    order: &[usize],
    frames: &[SurfacePixels<'_>],
) -> FrameDamage {
    let stack = DesktopOcclusion::from_stack(order, frames, &[]);
    tracker
        .assess_scene(
            frames.iter().map(|f| f as &dyn SurfaceDamageFrame),
            &[],
            &stack,
        )
        .total
        .into_frame_damage(OUTPUT_SCALE, OUTPUT_SIZE)
}

fn opaque_surface<'a>(
    id: usize,
    w: i32,
    h: i32,
    pos: Point,
    pixels: &'a [u8],
    damage: &'a [Rect],
    full: bool,
    opaque: &'a [Rect],
) -> SurfacePixels<'a> {
    let mut s = shm_frame(
        w,
        h,
        SurfaceGeometry {
            position: pos,
            buffer_scale: 2,
            ..Default::default()
        },
        damage,
        full,
    );
    s.id = id;
    s.pixels = tessera_primitives::SurfaceBytes::Cpu(pixels);
    s.opaque_region = Some(opaque);
    s
}

/// Instantiate a canonical scenario, establish its baseline frame, apply its
/// steady-state update, verify its Layer 1 work gate, and return `(order,
/// frames, steady_damage)`.
fn evaluate_canonical_scenario<'a>(
    scenario: &CanonicalScenario,
    buffers: &'a PixelBuffers,
) -> (Vec<usize>, Vec<SurfacePixels<'a>>, FrameDamage) {
    let order: Vec<usize> = scenario.layers.iter().map(|l| l.id).collect();
    let mut frames: Vec<SurfacePixels<'a>> = scenario
        .layers
        .iter()
        .map(|l| {
            opaque_surface(
                l.id,
                l.width,
                l.height,
                l.pos,
                buffers.slice(l.pool),
                &[],
                true,
                &DECLARED_FULL_OPAQUE,
            )
        })
        .collect();

    let mut tracker = ClientDamageTracker::default();
    let _ = assess(&mut tracker, &order, &frames);

    match scenario.update {
        UpdateSpec::Idle => {
            for f in &mut frames {
                f.damage_full = false;
            }
        }
        UpdateSpec::FullFrames(indices) => {
            for &idx in indices {
                frames[idx].generation += 1;
            }
        }
        UpdateSpec::Patch { index, rects } => {
            frames[index].generation += 1;
            frames[index].damage_full = false;
            frames[index].damage = rects;
        }
    }

    let dmg = assess(&mut tracker, &order, &frames);
    assert_work_gate(scenario, &dmg);
    (order, frames, dmg)
}

fn assert_work_gate(scenario: &CanonicalScenario, dmg: &FrameDamage) {
    let gate = scenario.gate;
    if gate.zero_work {
        assert_eq!(
            *dmg,
            FrameDamage::None,
            "{} {} must emit strictly zero damage",
            scenario.id,
            scenario.name
        );
        return;
    }
    let (px, bbox_px, rects) = damage_metrics(dmg, OUTPUT_SIZE);
    let ratio = px as f64 / OUTPUT_PX as f64;
    assert!(
        px >= gate.min_repaint_px && px < OUTPUT_PX,
        "{} {} repaint {px} outside [{}, {OUTPUT_PX})",
        scenario.id,
        scenario.name,
        gate.min_repaint_px
    );
    assert!(
        ratio <= gate.max_repaint_ratio,
        "{} {} repaint ratio {ratio:.4} exceeded gate {:.4}",
        scenario.id,
        scenario.name,
        gate.max_repaint_ratio
    );
    assert!(
        rects >= gate.min_rects,
        "{} {} expected >= {} rects, got {rects}",
        scenario.id,
        scenario.name,
        gate.min_rects
    );
    if let Some(max_rects) = gate.max_rects {
        assert!(
            rects <= max_rects,
            "{} {} expected <= {max_rects} rects, got {rects}",
            scenario.id,
            scenario.name
        );
    }
    if let Some(max_fill) = gate.max_bbox_fill_pct {
        assert!(
            px * 100 <= bbox_px * max_fill,
            "{} {} collapsed toward bbox: px={px}, bbox={bbox_px}",
            scenario.id,
            scenario.name
        );
    }
}

/// Layer 1 CI hard gate: hardware-independent work invariants across all
/// six standard composition scenarios (`S1..S6`). Zero wall-clock dependency;
/// identical on every CPU/GPU.
#[test]
fn work_invariants_across_standard_composition_scenarios() {
    let empty = PixelBuffers::empty();
    for scenario in &CANONICAL_SCENARIOS {
        let _ = evaluate_canonical_scenario(scenario, &empty);
    }
}

fn build_overlapping_stack<'a>(
    count: usize,
    declared: &'a [Rect],
) -> (Vec<usize>, Vec<SurfacePixels<'a>>) {
    let empty_pixels: &[u8] = &[];
    let mut frames = Vec::with_capacity(count);
    let mut order = Vec::with_capacity(count);
    for i in 0..count {
        let id = i + 1;
        order.push(id);
        frames.push(opaque_surface(
            id,
            400,
            300,
            Point {
                x: ((i * 23) % 1000) as i32,
                y: ((i * 19) % 600) as i32,
            },
            empty_pixels,
            &[],
            true,
            declared,
        ));
    }
    (order, frames)
}

/// Layer 1 CPU algorithmic scaling gate: verify damage tracking preserves
/// exact occlusion culling and bounded rectangle counts when scaling from 4
/// to 64 partially overlapping windows (both top-window and mid-stack updates).
#[test]
fn damage_tracker_cpu_complexity_scaling_gate() {
    let top_patch = [Rect::new(10, 10, 32, 32)];
    let mid_patch = [Rect::new(0, 0, 160, 120)];

    for count in [4usize, 64usize] {
        let (order, mut frames) = build_overlapping_stack(count, &DECLARED_FULL_OPAQUE);
        let mut tracker = ClientDamageTracker::default();
        let _ = assess(&mut tracker, &order, &frames);

        // Topmost localized patch must stay a single unoccluded rectangle.
        let last = frames.last_mut().unwrap();
        last.generation += 1;
        last.damage_full = false;
        last.damage = &top_patch;
        let dmg = assess(&mut tracker, &order, &frames);
        let (px, _, rects) = damage_metrics(&dmg, OUTPUT_SIZE);
        assert_eq!(rects, 1);
        assert_eq!(px, 64 * 64); // 32x32 logical @ scale 2.0

        // Simultaneously updating a mid-stack window must stay bounded in rects and area.
        let mid_idx = count / 2;
        frames[mid_idx].generation += 1;
        frames[mid_idx].damage_full = false;
        frames[mid_idx].damage = &mid_patch;
        let mid_dmg = assess(&mut tracker, &order, &frames);
        let (mid_px, _, mid_rects) = damage_metrics(&mid_dmg, OUTPUT_SIZE);
        assert!(mid_px <= (320 * 240) as u64 + 8192);
        assert!(
            mid_rects <= 16,
            "mid-stack occlusion exploded into {mid_rects} rects at N={count}"
        );
    }
}

// ---------------------------------------------------------------------------
// Typed Schema v1 Report & Cross-Machine Statistics
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Serialize, Deserialize)]
struct SummaryStats {
    p50: f64,
    p95: f64,
    p99: f64,
    max: f64,
    mean: f64,
}

fn summarize_samples(samples: &[f64]) -> SummaryStats {
    let mut sorted = samples.to_vec();
    sorted.sort_by(|a, b| a.total_cmp(b));
    let n = sorted.len();
    let pct = |num: usize, den: usize| -> f64 {
        let idx = (n * num).div_ceil(den).saturating_sub(1).min(n - 1);
        sorted[idx]
    };
    let mean = sorted.iter().sum::<f64>() / (n as f64);
    SummaryStats {
        p50: pct(50, 100),
        p95: pct(95, 100),
        p99: pct(99, 100),
        max: *sorted.last().unwrap(),
        mean,
    }
}

fn classify_tier(p99_ms: f64) -> &'static str {
    // Tier requires p99 <= 50% of the refresh period (leaving >=50% headroom for client & KMS).
    if p99_ms <= (1000.0 / 240.0) * 0.5 {
        "tier_240hz"
    } else if p99_ms <= (1000.0 / 120.0) * 0.5 {
        "tier_120hz"
    } else if p99_ms <= (1000.0 / 60.0) * 0.5 {
        "tier_60hz"
    } else {
        "below_60hz_or_software"
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct PerfEnvironment {
    build_profile: String,
    arch: String,
    os: String,
    cpu_count: usize,
    warmup_frames: usize,
    sample_frames_per_half: usize,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct PerfOutput {
    width: u32,
    height: u32,
    scale: f32,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct CpuBenchReport {
    damage_assess_4_p50_us: f64,
    damage_assess_4_p99_us: f64,
    damage_assess_64_p50_us: f64,
    damage_assess_64_p99_us: f64,
    scaling_ratio_64_over_4: f64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct WorkMetrics {
    output_px: u64,
    repaint_px: u64,
    repaint_ratio: f64,
    rect_count: usize,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct NormalizedMetrics {
    #[serde(skip_serializing_if = "Option::is_none")]
    speedup_ratio: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    jitter_ratio: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    budget_60hz_p99_pct: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    budget_120hz_p99_pct: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    budget_240hz_p99_pct: Option<f64>,
    achieved_tier: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct ScenarioReport {
    id: String,
    name: String,
    kind: String,
    work: WorkMetrics,
    #[serde(skip_serializing_if = "Option::is_none")]
    full_ms: Option<SummaryStats>,
    #[serde(skip_serializing_if = "Option::is_none")]
    partial_ms: Option<SummaryStats>,
    normalized: NormalizedMetrics,
    #[serde(skip)]
    abba_csv: Option<[(&'static str, u64, f64); 4]>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct PerfReport {
    schema: u32,
    environment: PerfEnvironment,
    output: PerfOutput,
    cpu_microbenchmarks: CpuBenchReport,
    scenarios: Vec<ScenarioReport>,
}

fn current_build_profile() -> &'static str {
    if cfg!(debug_assertions) {
        "debug"
    } else {
        "release"
    }
}

fn build_perf_report(scenarios: Vec<ScenarioReport>, cpu: CpuBenchReport) -> PerfReport {
    PerfReport {
        schema: 1,
        environment: PerfEnvironment {
            build_profile: current_build_profile().to_owned(),
            arch: std::env::consts::ARCH.to_owned(),
            os: std::env::consts::OS.to_owned(),
            cpu_count: std::thread::available_parallelism()
                .map(|n| n.get())
                .unwrap_or(1),
            warmup_frames: WARMUP_FRAMES,
            sample_frames_per_half: SAMPLE_FRAMES,
        },
        output: PerfOutput {
            width: OUTPUT_SIZE.0,
            height: OUTPUT_SIZE.1,
            scale: OUTPUT_SCALE,
        },
        cpu_microbenchmarks: cpu,
        scenarios,
    }
}

fn zero_work_report(scenario: &CanonicalScenario) -> ScenarioReport {
    ScenarioReport {
        id: scenario.id.to_owned(),
        name: scenario.name.to_owned(),
        kind: "zero_work_invariant".to_owned(),
        work: WorkMetrics {
            output_px: OUTPUT_PX,
            repaint_px: 0,
            repaint_ratio: 0.0,
            rect_count: 0,
        },
        full_ms: None,
        partial_ms: None,
        normalized: NormalizedMetrics {
            speedup_ratio: None,
            jitter_ratio: None,
            budget_60hz_p99_pct: None,
            budget_120hz_p99_pct: None,
            budget_240hz_p99_pct: None,
            achieved_tier: "zero_work".to_owned(),
        },
        abba_csv: None,
    }
}

fn run_abba_scenario(
    device: &optics_gfx::Device,
    scenario: &CanonicalScenario,
    order: &[usize],
    frames: &[SurfacePixels<'_>],
    partial_damage: &FrameDamage,
) -> ScenarioReport {
    let mut target = OffscreenTarget::new(device, OUTPUT_SIZE, OUTPUT_SCALE, false);
    let full_damage = FrameDamage::from_rects(vec![Rect::new(
        0,
        0,
        OUTPUT_SIZE.0 as i32,
        OUTPUT_SIZE.1 as i32,
    )]);

    let mut full_samples = Vec::with_capacity(SAMPLE_FRAMES * 2);
    let mut partial_samples = Vec::with_capacity(SAMPLE_FRAMES * 2);
    let mut abba_csv = [("", 0u64, 0.0f64); 4];
    let mut observed_partial_px = 0u64;
    let mut observed_partial_rects = 0usize;

    for (slot, (label, damage)) in [
        ("full", &full_damage),
        ("covered", partial_damage),
        ("covered", partial_damage),
        ("full", &full_damage),
    ]
    .into_iter()
    .enumerate()
    {
        for _ in 0..WARMUP_FRAMES {
            target.draw_ordered(device, order, frames, damage);
        }
        device.wait_idle().expect("complete GPU benchmark work");

        let mut block_pixels = 0u64;
        let mut block_times = Vec::with_capacity(SAMPLE_FRAMES);
        for _ in 0..SAMPLE_FRAMES {
            let start = Instant::now();
            let scope = target.draw_ordered(device, order, frames, damage);
            device.wait_idle().expect("complete GPU benchmark work");
            let ms = start.elapsed().as_secs_f64() * 1000.0;
            block_times.push(ms);
            let (px, _, rects) = damage_metrics(&scope, OUTPUT_SIZE);
            block_pixels += px;
            if label != "full" {
                observed_partial_px = px;
                observed_partial_rects = rects;
            }
        }
        let area = block_pixels / (SAMPLE_FRAMES as u64);
        let mean = block_times.iter().sum::<f64>() / (SAMPLE_FRAMES as f64);
        abba_csv[slot] = (label, area, mean);
        if label == "full" {
            assert_eq!(
                area, OUTPUT_PX,
                "{}: full pass must repaint entire output",
                scenario.name
            );
            full_samples.extend(block_times);
        } else {
            let ratio = area as f64 / OUTPUT_PX as f64;
            assert!(
                area > 0 && ratio <= scenario.gate.max_repaint_ratio,
                "{}: partial repaint ratio {ratio:.4} exceeds gate {:.4}",
                scenario.name,
                scenario.gate.max_repaint_ratio
            );
            partial_samples.extend(block_times);
        }
    }

    let full = summarize_samples(&full_samples);
    let partial = summarize_samples(&partial_samples);
    let repaint_ratio = observed_partial_px as f64 / OUTPUT_PX as f64;
    let speedup_ratio = if partial.p50 > 0.0 {
        full.p50 / partial.p50
    } else {
        1.0
    };
    let jitter_ratio = if partial.p50 > 0.0 {
        partial.p99 / partial.p50
    } else {
        1.0
    };
    let achieved_tier = classify_tier(partial.p99).to_owned();
    ScenarioReport {
        id: scenario.id.to_owned(),
        name: scenario.name.to_owned(),
        kind: "gpu_abba".to_owned(),
        work: WorkMetrics {
            output_px: OUTPUT_PX,
            repaint_px: observed_partial_px,
            repaint_ratio,
            rect_count: observed_partial_rects,
        },
        normalized: NormalizedMetrics {
            speedup_ratio: Some(speedup_ratio),
            jitter_ratio: Some(jitter_ratio),
            budget_60hz_p99_pct: Some(partial.p99 / (1000.0 / 60.0) * 100.0),
            budget_120hz_p99_pct: Some(partial.p99 / (1000.0 / 120.0) * 100.0),
            budget_240hz_p99_pct: Some(partial.p99 / (1000.0 / 240.0) * 100.0),
            achieved_tier,
        },
        full_ms: Some(full),
        partial_ms: Some(partial),
        abba_csv: Some(abba_csv),
    }
}

fn measure_cpu_damage_scaling() -> CpuBenchReport {
    let patch = [Rect::new(16, 16, 64, 48)];

    let run_n = |count: usize| -> SummaryStats {
        let (order, mut frames) = build_overlapping_stack(count, &DECLARED_FULL_OPAQUE);
        let mut tracker = ClientDamageTracker::default();
        let _ = assess(&mut tracker, &order, &frames);
        let mid = count / 2;

        for _ in 0..32 {
            frames[mid].generation += 1;
            frames[mid].damage_full = false;
            frames[mid].damage = &patch;
            let _ = std::hint::black_box(assess(&mut tracker, &order, &frames));
        }
        let mut samples_us = Vec::with_capacity(CPU_BENCH_ITERS);
        for _ in 0..CPU_BENCH_ITERS {
            frames[mid].generation += 1;
            frames[mid].damage_full = false;
            frames[mid].damage = &patch;
            let start = Instant::now();
            let dmg = assess(&mut tracker, &order, &frames);
            let us = start.elapsed().as_secs_f64() * 1_000_000.0;
            std::hint::black_box(dmg);
            samples_us.push(us);
        }
        summarize_samples(&samples_us)
    };

    let s4 = run_n(4);
    let s64 = run_n(64);
    let scaling = if s4.p50 > 0.0 { s64.p50 / s4.p50 } else { 1.0 };
    CpuBenchReport {
        damage_assess_4_p50_us: s4.p50,
        damage_assess_4_p99_us: s4.p99,
        damage_assess_64_p50_us: s64.p50,
        damage_assess_64_p99_us: s64.p99,
        scaling_ratio_64_over_4: scaling,
    }
}

/// Layer 2 standard benchmark matrix: verifies all 6 canonical scenarios
/// (`S1..S6`), runs ABBA-interleaved GPU timings + CPU damage scaling
/// microbenchmarks, and writes `perf-report.json` + `offscreen.csv`.
#[test]
#[ignore = "standard GPU benchmark matrix"]
fn measure_standard_composition_matrix() {
    let device = optics_gfx::Device::new(true, &[], &[], 2).unwrap();
    let buffers = PixelBuffers::allocated();

    let mut scenarios = Vec::with_capacity(CANONICAL_SCENARIOS.len());
    for scenario in &CANONICAL_SCENARIOS {
        let (order, frames, dmg) = evaluate_canonical_scenario(scenario, &buffers);
        if scenario.gate.zero_work {
            scenarios.push(zero_work_report(scenario));
        } else {
            scenarios.push(run_abba_scenario(&device, scenario, &order, &frames, &dmg));
        }
    }

    let cpu = measure_cpu_damage_scaling();

    eprintln!(
        "\n{:<3} {:<26} {:>8} {:>9} {:>9} {:>9} {:>8} {:>8} {:>12}",
        "ID", "Scenario", "Area%", "Full p50", "Part p50", "Part p99", "Speedup", "Jitter", "Tier"
    );
    for r in &scenarios {
        if let (Some(full), Some(partial)) = (&r.full_ms, &r.partial_ms) {
            eprintln!(
                "{:<3} {:<26} {:>7.2}% {:>7.3}ms {:>7.3}ms {:>7.3}ms {:>7.2}x {:>7.2}x {:>12}",
                r.id,
                r.name,
                r.work.repaint_ratio * 100.0,
                full.p50,
                partial.p50,
                partial.p99,
                r.normalized.speedup_ratio.unwrap_or(1.0),
                r.normalized.jitter_ratio.unwrap_or(1.0),
                r.normalized.achieved_tier,
            );
        } else {
            eprintln!(
                "{:<3} {:<26} {:>7.2}% {:>9} {:>9} {:>9} {:>8} {:>8} {:>12}",
                r.id, r.name, 0.0, "-", "-", "-", "-", "-", r.normalized.achieved_tier,
            );
        }
    }
    eprintln!(
        "CPU damage_assess: N=4 p50={:.2}us (p99={:.2}us) | N=64 p50={:.2}us (p99={:.2}us) | 64/4 scaling={:.2}x",
        cpu.damage_assess_4_p50_us,
        cpu.damage_assess_4_p99_us,
        cpu.damage_assess_64_p50_us,
        cpu.damage_assess_64_p99_us,
        cpu.scaling_ratio_64_over_4,
    );

    if let Some(path) = std::env::var_os("TESSERA_OFFSCREEN_CSV") {
        let covered = scenarios
            .iter()
            .find(|r| r.name == "covered_video_4k")
            .unwrap();
        let mut csv = String::from("scope,pixels_per_frame,ms_per_frame\n");
        for (label, area, ms) in covered.abba_csv.unwrap() {
            writeln!(csv, "{label},{area},{ms:.6}").unwrap();
        }
        write_report_file(Path::new(&path), csv.as_bytes());
    }

    let report = build_perf_report(scenarios, cpu);

    if let Some(path) = std::env::var_os("TESSERA_PERF_REPORT_JSON") {
        let mut json = serde_json::to_string_pretty(&report).unwrap();
        json.push('\n');
        write_report_file(Path::new(&path), json.as_bytes());
    }

    if let Some(baseline_path) = std::env::var_os("TESSERA_PERF_BASELINE") {
        let raw = std::fs::read_to_string(&baseline_path).unwrap_or_else(|err| {
            panic!(
                "failed to read TESSERA_PERF_BASELINE {}: {err}",
                Path::new(&baseline_path).display()
            )
        });
        compare_with_baseline_json(&raw, &report).unwrap_or_else(|err| panic!("{err}"));
    }
}

fn write_report_file(path: &Path, content: &[u8]) {
    if let Some(parent) = path.parent()
        && !parent.as_os_str().is_empty()
    {
        std::fs::create_dir_all(parent)
            .unwrap_or_else(|err| panic!("failed to create directory {}: {err}", parent.display()));
    }
    std::fs::write(path, content)
        .unwrap_or_else(|err| panic!("failed to write {}: {err}", path.display()));
}

/// Compare the current performance report against a saved schema-v1
/// `perf-report.json`. Prints a cross-machine diff table (GPU scenarios and
/// CPU scaling) and returns `Err` on schema mismatch, zero overlapping
/// scenarios, or any Layer 1 work (`repaint_px`) regression.
fn compare_with_baseline_json(baseline_json: &str, current: &PerfReport) -> Result<(), String> {
    let baseline: PerfReport = serde_json::from_str(baseline_json)
        .map_err(|err| format!("failed to parse baseline JSON: {err}"))?;
    if baseline.schema != 1 {
        return Err(format!("baseline report schema {} != 1", baseline.schema));
    }
    let current_profile = current_build_profile();
    if baseline.environment.build_profile != current_profile {
        eprintln!(
            "WARNING: comparing different build profiles (baseline={}, current={current_profile})",
            baseline.environment.build_profile
        );
    }

    let base_by_name: HashMap<&str, &ScenarioReport> = baseline
        .scenarios
        .iter()
        .map(|s| (s.name.as_str(), s))
        .collect();

    let mut matched = 0usize;
    let mut regressions = Vec::new();
    eprintln!("\nBaseline comparison (baseline -> current):");
    eprintln!(
        "{:<26} {:>15} {:>15} {:>19} {:>24}",
        "Scenario", "Area", "Speedup", "Part p50", "Tier"
    );
    for row in &current.scenarios {
        let Some(old) = base_by_name.get(row.name.as_str()) else {
            continue;
        };
        matched += 1;
        if row.work.repaint_px > old.work.repaint_px {
            regressions.push(format!(
                "{}: repaint_px regressed {} -> {}",
                row.name, old.work.repaint_px, row.work.repaint_px
            ));
        }
        let area_s = format!(
            "{:.2}%->{:.2}%",
            old.work.repaint_ratio * 100.0,
            row.work.repaint_ratio * 100.0
        );
        let spd_s = match (old.normalized.speedup_ratio, row.normalized.speedup_ratio) {
            (Some(a), Some(b)) => format!("{a:.2}x->{b:.2}x"),
            _ => "-".to_owned(),
        };
        let p50_s = match (&old.partial_ms, &row.partial_ms) {
            (Some(a), Some(b)) => format!("{:.3}->{:.3}ms", a.p50, b.p50),
            _ => "-".to_owned(),
        };
        let tier_s = format!(
            "{}->{}",
            old.normalized.achieved_tier, row.normalized.achieved_tier
        );
        eprintln!(
            "{:<26} {:>15} {:>15} {:>19} {:>24}",
            row.name, area_s, spd_s, p50_s, tier_s
        );
    }
    let old_cpu = &baseline.cpu_microbenchmarks;
    let cur_cpu = &current.cpu_microbenchmarks;
    eprintln!(
        "CPU damage_assess (baseline -> current): N=4 {:.2}->{:.2}us | N=64 {:.2}->{:.2}us | 64/4 scaling {:.2}x->{:.2}x",
        old_cpu.damage_assess_4_p50_us,
        cur_cpu.damage_assess_4_p50_us,
        old_cpu.damage_assess_64_p50_us,
        cur_cpu.damage_assess_64_p50_us,
        old_cpu.scaling_ratio_64_over_4,
        cur_cpu.scaling_ratio_64_over_4,
    );
    if matched == 0 {
        return Err("baseline report shares no scenarios with current run".to_owned());
    }
    if !regressions.is_empty() {
        return Err(format!(
            "Layer 1 work regression: {}",
            regressions.join("; ")
        ));
    }
    Ok(())
}

#[test]
fn baseline_comparison_enforces_layer1_work_gate_and_parses_schema_v1() {
    let cpu = CpuBenchReport {
        damage_assess_4_p50_us: 0.7,
        damage_assess_4_p99_us: 0.8,
        damage_assess_64_p50_us: 9.5,
        damage_assess_64_p99_us: 10.1,
        scaling_ratio_64_over_4: 13.5,
    };
    let make = |repaint_px: u64| {
        build_perf_report(
            vec![
                zero_work_report(&CANONICAL_SCENARIOS[0]),
                ScenarioReport {
                    id: "S3".to_owned(),
                    name: "covered_video_4k".to_owned(),
                    kind: "gpu_abba".to_owned(),
                    work: WorkMetrics {
                        output_px: OUTPUT_PX,
                        repaint_px,
                        repaint_ratio: repaint_px as f64 / OUTPUT_PX as f64,
                        rect_count: 4,
                    },
                    full_ms: Some(SummaryStats {
                        p50: 2.0,
                        p95: 2.2,
                        p99: 2.3,
                        max: 2.4,
                        mean: 2.0,
                    }),
                    partial_ms: Some(SummaryStats {
                        p50: 0.5,
                        p95: 0.6,
                        p99: 0.7,
                        max: 0.8,
                        mean: 0.5,
                    }),
                    normalized: NormalizedMetrics {
                        speedup_ratio: Some(4.0),
                        jitter_ratio: Some(1.4),
                        budget_60hz_p99_pct: Some(4.2),
                        budget_120hz_p99_pct: Some(8.4),
                        budget_240hz_p99_pct: Some(16.8),
                        achieved_tier: "tier_240hz".to_owned(),
                    },
                    abba_csv: None,
                },
            ],
            cpu.clone(),
        )
    };
    let base_report = make(650_000);
    // Compact single-line JSON (not just pretty-printed) must parse identically.
    let compact_json = serde_json::to_string(&base_report).unwrap();
    assert!(compare_with_baseline_json(&compact_json, &make(650_000)).is_ok());
    assert!(compare_with_baseline_json(&compact_json, &make(600_000)).is_ok());
    let err = compare_with_baseline_json(&compact_json, &make(700_000)).unwrap_err();
    assert!(err.contains("Layer 1 work regression"), "{err}");

    // Negative controls: corrupt JSON, unsupported schema, and empty overlap must fail closed.
    assert!(
        compare_with_baseline_json("{not valid json", &base_report)
            .unwrap_err()
            .contains("failed to parse")
    );
    let mut wrong_schema = base_report.clone();
    wrong_schema.schema = 2;
    let wrong_schema_json = serde_json::to_string(&wrong_schema).unwrap();
    assert!(
        compare_with_baseline_json(&wrong_schema_json, &base_report)
            .unwrap_err()
            .contains("schema 2 != 1")
    );
    let empty_report = build_perf_report(Vec::new(), cpu);
    assert!(
        compare_with_baseline_json(&compact_json, &empty_report)
            .unwrap_err()
            .contains("shares no scenarios")
    );
}
