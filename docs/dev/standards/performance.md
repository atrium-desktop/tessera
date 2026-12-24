# Performance Standards & Cross-Machine Benchmarking

This document defines Tessera's performance verification model, standard
benchmark scenarios, and hardware-independent acceptance criteria.

Absolute frame times (milliseconds) vary by 10x or more across GPUs, thermal
states, power profiles, and software renderers (such as Mesa Lavapipe in CI).
Gating CI on raw milliseconds causes constant false failures; ignoring
performance altogether lets full-screen redraws and quadratic damage blowups
slip in silently. Tessera solves this with a **three-layer model** implemented
directly in [perf_suite.rs](../../../crates/tessera-composite/src/tests/perf_suite.rs).

---

## 1. Three-Layer Performance Model

| Layer | What it measures | CI Pass/Fail Gate? | Cross-Machine Comparable? |
| :--- | :--- | :--- | :--- |
| **Layer 1: Deterministic Work Invariants** | Repaint area ratio (`repaint_px / output_px`), disjoint rect preservation, zero idle/occluded redraws, CPU damage scaling (`N=4` vs `N=64`) | **Yes (Hard Gate)** | **100% identical** on every CPU/GPU |
| **Layer 2: Self-Normalized GPU Matrix** | ABBA-interleaved GPU timing (`full` vs `partial`) reporting `speedup_ratio`, `jitter_ratio` (`p99 / p50`), refresh budget percentages, and achieved tier | **Work gates only** (timings diagnostic) | **Yes** via dimensionless ratios |
| **Layer 3: Longitudinal Trend** | Historical tracking of schema-v1 `perf-report.json` on a single pinned reference machine with fixed power policy | External trend alert | Same hardware only |

---

## 2. Standard Composition Scenario Matrix

All scenarios evaluate against a canonical high-DPI reference output
(`3072×1920 @ 2.0x`, `5,898,240 px`).

| ID | Scenario | Workload | Layer 1 Hard Work Gate |
| :--- | :--- | :--- | :--- |
| `S1` | `idle_desktop` | Static scene with no buffer updates | `FrameDamage::None`, `repaint_px == 0` |
| `S2` | `small_region_damage` | Localized `64×16` logical update (cursor/glyph) | `repaint_ratio <= 2%`, `rect_count == 1` |
| `S3` | `covered_video_4k` | Full-output 4K video occluded by opaque foreground window | `exposed_px <= repaint_px <= 25%`, `rect_count >= 2` |
| `S4` | `disjoint_window_and_dock` | Simultaneous centered window + bottom dock updates | `rect_count >= 2`, `repaint_px <= 45%` of union bbox |
| `S5` | `deep_occlusion_stack` | 4-layer stack where only a fully covered background window updates | `FrameDamage::None`, `repaint_px == 0` |
| `S6` | `multi_layer_top_update` | 3-layer stack with localized update on topmost window | `repaint_ratio <= 5%` |

---

## 3. Cross-Machine Normalized Metrics & Hardware Tiers

Wall-clock timing in Layer 2 is collected with **ABBA interleaving**
(`full → partial → partial → full`, after warm-up frames) to cancel thermal
drift and clock ramp-up. Each scenario reports four hardware-normalizing
indicators:

1. **`repaint_ratio = repaint_px / output_px`** — theoretical pixel work reduction.
2. **`speedup_ratio = full_p50_ms / partial_p50_ms`** — observed same-machine GPU speedup from partial damage and occlusion culling. Cancels raw GPU speed differences.
3. **`jitter_ratio = partial_p99_ms / partial_p50_ms`** — tail stability. Healthy steady-state compositors stay close to `1.0x–2.0x` regardless of hardware speed.
4. **`budget_{60,120,240}hz_p99_pct`** — percentage of a single refresh interval consumed by compositor `p99`.

### Hardware Reference Tiers

A machine's achieved tier requires `partial_p99_ms <= 50%` of the target
refresh period, reserving at least 50% headroom for application rendering,
driver synchronization, and KMS latch deadlines:

| Tier | Target Refresh | Compositor `p99` Ceiling (50% budget) | Typical Hardware |
| :--- | :--- | :--- | :--- |
| `tier_240hz` | 240 Hz (`4.167 ms`) | `<= 2.083 ms` | Discrete GPU / modern high-end iGPU |
| `tier_120hz` | 120 Hz (`8.333 ms`) | `<= 4.167 ms` | Modern integrated GPU (Arrow Lake / RDNA3+) |
| `tier_60hz` | 60 Hz (`16.667 ms`) | `<= 8.333 ms` | Mainstream / low-power laptop iGPU |
| `below_60hz_or_software` | Software / constrained | `> 8.333 ms` | CI Lavapipe software Vulkan (Layer 1 gates still enforced) |

---

## 4. Running and Comparing Suites

```bash
# Layer 1: deterministic work invariants (runs automatically in workspace tests)
cargo nextest run --locked -p tessera-composite --lib perf_suite::

# Layer 2: full 6-scenario matrix + CPU scaling microbenchmark + schema-v1 JSON report
TESSERA_PERF_REPORT_JSON=target/perf-base.json \
  cargo nextest run --locked -p tessera-composite --run-ignored only --no-capture \
  -E 'test(perf_suite::measure_standard_composition_matrix)'

# Stateless baseline comparison in pure Rust (fails on any Layer 1 repaint_px regression)
TESSERA_PERF_REPORT_JSON=target/perf-head.json \
TESSERA_PERF_BASELINE=target/perf-base.json \
  cargo nextest run --locked -p tessera-composite --run-ignored only --no-capture \
  -E 'test(perf_suite::measure_standard_composition_matrix)'
```

Each `perf-report.json` (`"schema": 1`) records build/host metadata
(`build_profile`, `arch`, `os`, `cpu_count`, warm-up/sample counts),
`cpu_microbenchmarks` (`damage_assess` at `N=4` vs `N=64` and its scaling
ratio), and all six canonical scenarios (`S1..S6`). It is self-contained and
can be archived directly in CI or fed into external trend trackers without
maintaining a bespoke database, Python runner, or HTML dashboard inside the
repository.

### Host GPU Baseline Requirement

Layer 1 work invariants (`repaint_px`, `rect_count`) are deterministic under
any host load, but Layer 2/3 wall-clock GPU timings and VT/DRM pacing require
an idle GPU and VRAM baseline. Before collecting benchmark timings, stop or
pause heavy background GPU workloads (games, hardware video decode, offline
rendering, local compute or AI inference) and verify low baseline utilization
(`intel_gpu_top`, `amdgpu_top`, or `nvidia-smi`). Note that switching to a
spare VT transfers DRM master only and does **not** free VRAM or halt
`/dev/dri/renderD*` queues on the original VT (see
[Vertical Quality Assurance Architecture](../internals/quality-assurance.md#critical-caveat-vt-switching-does-not-free-vt1-gpu-resources)).
