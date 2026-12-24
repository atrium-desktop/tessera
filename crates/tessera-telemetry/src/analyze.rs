//! Native Rust diagnostic analyzers over binary [`FlightSnapshot`] captures
//! (ADR-0329).
//!
//! Turns raw binary events into immediate, actionable root-cause findings
//! without fragile regex log parsing.

use crate::event::{EventKind, FramePathCode};
use crate::facets::{DiagnosticProfile, format_facets};
use crate::recorder::FlightSnapshot;
use serde::{Deserialize, Serialize};
use std::fmt::Write as _;

/// Diagnostic severity level.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Severity {
    Ok,
    Warning,
    Critical,
}

impl Severity {
    #[must_use]
    pub const fn label(self) -> &'static str {
        match self {
            Self::Ok => "OK",
            Self::Warning => "WARN",
            Self::Critical => "CRITICAL",
        }
    }
}

/// One structured diagnostic finding attributed by a native analyzer.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Finding {
    pub code: String,
    pub severity: Severity,
    pub title: String,
    pub detail: String,
}

/// Aggregated diagnosis report produced from a [`FlightSnapshot`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DiagnosisReport {
    pub profile: DiagnosticProfile,
    pub facets: String,
    pub duration_ms: u64,
    pub event_count: usize,
    pub dropped_events: u64,
    pub triggered: bool,
    pub overall: Severity,
    pub frames_submitted: u64,
    pub direct_scanout_frames: u64,
    pub composited_frames: u64,
    /// Includes all paths, even unknown codes from newer producers.
    #[serde(default)]
    pub submitted_by_path: std::collections::BTreeMap<String, u64>,
    /// Input observations, independent of submit success or decode method.
    #[serde(default)]
    pub dmabuf_inputs: std::collections::BTreeMap<String, u64>,
    pub vblank_gaps: u64,
    pub max_vblank_gap_vblanks: u32,
    pub max_vblank_gap_ms: u64,
    pub retry_events: u64,
    pub untracked_busy_retries: u64,
    pub max_retry_streak: u32,
    pub zero_timeout_wakes: u64,
    pub max_acquire_hold_ms: u64,
    pub findings: Vec<Finding>,
}

impl DiagnosisReport {
    /// Render a concise, human-readable terminal report.
    #[must_use]
    pub fn format_human(&self) -> String {
        let mut out = String::new();
        let _ = writeln!(
            out,
            "Tessera Diagnosis [{}] — profile: {} ({}) | {:.2}s | {} events{}",
            self.overall.label(),
            self.profile.as_str(),
            self.facets,
            self.duration_ms as f64 / 1000.0,
            self.event_count,
            if self.dropped_events > 0 {
                format!(" ({} dropped)", self.dropped_events)
            } else {
                String::new()
            }
        );
        let _ = writeln!(
            out,
            "  frames: {} total (direct_scanout: {}, composited: {}) | vblank gaps: {} (max {} vblanks / {} ms)",
            self.frames_submitted,
            self.direct_scanout_frames,
            self.composited_frames,
            self.vblank_gaps,
            self.max_vblank_gap_vblanks,
            self.max_vblank_gap_ms
        );
        for (path, count) in &self.submitted_by_path {
            if path != "direct_scanout" && path != "composited" {
                let _ = writeln!(out, "  {path} submissions: {count}");
            }
        }
        for (input, count) in &self.dmabuf_inputs {
            let _ = writeln!(out, "  DMA-BUF input {input} observations={count}");
        }
        let _ = writeln!(
            out,
            "  retries: {} total (untracked EBUSY: {}, max streak: {}) | zero-timeout wakes: {} | max acquire hold: {} ms",
            self.retry_events,
            self.untracked_busy_retries,
            self.max_retry_streak,
            self.zero_timeout_wakes,
            self.max_acquire_hold_ms
        );
        if self.findings.is_empty() {
            let _ = writeln!(
                out,
                "  verdict: No compositor, scanout, or pacing anomalies detected."
            );
        } else {
            let _ = writeln!(out, "  findings:");
            for f in &self.findings {
                let _ = writeln!(
                    out,
                    "    - [{}] {}: {}",
                    f.severity.label(),
                    f.title,
                    f.detail
                );
            }
        }
        out
    }
}

/// Analyze a binary [`FlightSnapshot`] and return structured root-cause findings.
#[must_use]
pub fn diagnose_snapshot(profile: DiagnosticProfile, snapshot: &FlightSnapshot) -> DiagnosisReport {
    let duration_ms = snapshot
        .snapshot_mono_us
        .saturating_sub(snapshot.started_mono_us)
        / 1_000;

    let mut submitted_by_path = std::collections::BTreeMap::new();
    let mut dmabuf_inputs = std::collections::BTreeMap::new();
    let mut path_transitions = 0u64;
    let mut last_primary_path: Option<FramePathCode> = None;

    let mut vblank_gaps = 0u64;
    let mut max_vblank_gap_vblanks = 0u32;
    let mut max_vblank_gap_us = 0u64;
    let mut longest_gap_commit_us = 0u64;

    let mut retry_events = 0u64;
    let mut untracked_busy_retries = 0u64;
    let mut max_retry_streak = 0u32;
    let mut zero_timeout_wakes = 0u64;

    let mut max_acquire_hold_ns = 0u64;
    let mut high_acquire_holds = 0u64;

    for ev in &snapshot.events {
        match ev.kind {
            EventKind::WaitWake => {
                if ev.a == 0 {
                    zero_timeout_wakes = zero_timeout_wakes.saturating_add(1);
                }
            }
            EventKind::Retry => {
                retry_events = retry_events.saturating_add(1);
                let backend_pending = (ev.flags & 1) != 0;
                if !backend_pending {
                    untracked_busy_retries = untracked_busy_retries.saturating_add(1);
                }
                max_retry_streak = max_retry_streak.max(ev.d);
            }
            EventKind::FrameSubmitted => {
                let path = FramePathCode::from_u32(ev.d);
                *submitted_by_path
                    .entry(path.as_str().to_owned())
                    .or_insert(0u64) += 1;
                match path {
                    FramePathCode::DirectScanout => {
                        if last_primary_path == Some(FramePathCode::Composited) {
                            path_transitions = path_transitions.saturating_add(1);
                        }
                        last_primary_path = Some(path);
                    }
                    FramePathCode::Composited => {
                        if last_primary_path == Some(FramePathCode::DirectScanout) {
                            path_transitions = path_transitions.saturating_add(1);
                        }
                        last_primary_path = Some(path);
                    }
                    _ => {}
                }
            }
            EventKind::VblankGap => {
                vblank_gaps = vblank_gaps.saturating_add(1);
                max_vblank_gap_vblanks = max_vblank_gap_vblanks.max(ev.d);
                if ev.a > max_vblank_gap_us {
                    max_vblank_gap_us = ev.a;
                    longest_gap_commit_us = ev.c;
                }
            }
            EventKind::DmabufInput => {
                let role = if ev.flags & 1 != 0 { "root" } else { "child" };
                let bytes = ev.d.to_le_bytes();
                let format = if bytes.iter().all(u8::is_ascii_graphic) {
                    String::from_utf8_lossy(&bytes).into_owned()
                } else {
                    format!("{:#010x}", ev.d)
                };
                let key = format!(
                    "window={} slot={} {role} {format} modifier={:#x}",
                    ev.a, ev.c, ev.b
                );
                *dmabuf_inputs.entry(key).or_insert(0u64) += 1;
            }
            EventKind::AppPromote => {
                max_acquire_hold_ns = max_acquire_hold_ns.max(ev.a);
                if ev.a >= 16_000_000 {
                    high_acquire_holds = high_acquire_holds.saturating_add(1);
                }
            }
        }
    }

    let frames_submitted = submitted_by_path.values().sum();
    let count = |path: FramePathCode| {
        submitted_by_path
            .get(path.as_str())
            .copied()
            .unwrap_or_default()
    };
    let direct_scanout_frames = count(FramePathCode::DirectScanout);
    let composited_frames = count(FramePathCode::Composited);
    let max_vblank_gap_ms = max_vblank_gap_us / 1_000;
    let max_acquire_hold_ms = max_acquire_hold_ns / 1_000_000;
    let mut findings = Vec::new();

    // 1. Realtime retry spin / untracked EBUSY storm detector
    if zero_timeout_wakes >= 100 && retry_events >= 50 {
        findings.push(Finding {
            code: "compositor.retry_spin".into(),
            severity: Severity::Critical,
            title: "Realtime retry busy-loop detected".into(),
            detail: format!(
                "{zero_timeout_wakes} zero-timeout wakes alongside {retry_events} retries \
                 (untracked EBUSY: {untracked_busy_retries}, max streak: {max_retry_streak}); \
                 the realtime frame thread spun instead of yielding to the kernel."
            ),
        });
    } else if max_retry_streak >= 4 {
        findings.push(Finding {
            code: "drm.persistent_ebusy".into(),
            severity: Severity::Warning,
            title: "Persistent untracked DRM EBUSY rejections".into(),
            detail: format!(
                "{untracked_busy_retries} untracked retries with max streak {max_retry_streak} \
                 (exponential backoff engaged to protect the frame thread)."
            ),
        });
    } else if untracked_busy_retries > 0 && vblank_gaps == 0 {
        findings.push(Finding {
            code: "drm.post_flip_ebusy_recovered".into(),
            severity: Severity::Ok,
            title: "Transient post-flip DRM EBUSY recovered cleanly".into(),
            detail: format!(
                "{untracked_busy_retries} transient post-flip EBUSY retries (max streak \
                 {max_retry_streak}) yielded and landed inside the same vblank with 0 dropped frames."
            ),
        });
    }

    // 2. Multi-vblank gap detector
    // A flip interval includes time when the client had no new frame.
    // Peak sequence distance and peak duration can come from different flips.
    if vblank_gaps > 0 {
        let (code, severity, title) = if max_vblank_gap_vblanks >= 6 || max_vblank_gap_ms >= 50 {
            (
                "scanout.severe_vblank_gap",
                Severity::Critical,
                "Long interval between page flips",
            )
        } else {
            (
                "scanout.minor_vblank_gap",
                Severity::Warning,
                "Multiple refresh cycles between page flips",
            )
        };
        let latency = if longest_gap_commit_us == 0 {
            "unavailable".to_owned()
        } else {
            format!("{longest_gap_commit_us} us")
        };
        findings.push(Finding {
            code: code.into(),
            severity,
            title: title.into(),
            detail: format!(
                "{vblank_gaps} multi-vblank interval(s). Maximum span {max_vblank_gap_vblanks} \
                 refresh cycles. Longest interval {max_vblank_gap_ms} ms (commit to flip {latency}). \
                 Client cadence or idle time can also cause gaps."
            ),
        });
    }

    // 3. Client GPU / acquire-fence hold detector
    if max_acquire_hold_ms >= 50 {
        findings.push(Finding {
            code: "client.acquire_fence_stall".into(),
            severity: Severity::Critical,
            title: "Client GPU acquire fence stalled presentation".into(),
            detail: format!(
                "Staged client DMA-BUF waited up to {max_acquire_hold_ms} ms for GPU completion \
                 ({high_acquire_holds} commits >= 16 ms)."
            ),
        });
    } else if max_acquire_hold_ms >= 16 {
        findings.push(Finding {
            code: "client.acquire_fence_slow".into(),
            severity: Severity::Warning,
            title: "Elevated client GPU acquire-fence latency".into(),
            detail: format!(
                "Staged client DMA-BUF waited up to {max_acquire_hold_ms} ms \
                 ({high_acquire_holds} commits >= 16 ms)."
            ),
        });
    }

    // 4. Direct-scanout fallback churn detector
    if path_transitions >= 6 {
        findings.push(Finding {
            code: "scanout.fallback_churn".into(),
            severity: Severity::Warning,
            title: "Direct-scanout / composited path churn".into(),
            detail: format!(
                "{path_transitions} transitions between direct_scanout ({direct_scanout_frames} \
                 frames) and composited ({composited_frames} frames)."
            ),
        });
    }

    let overall = findings
        .iter()
        .map(|f| f.severity)
        .max()
        .unwrap_or(Severity::Ok);

    DiagnosisReport {
        profile,
        facets: format_facets(snapshot.facets),
        duration_ms,
        event_count: snapshot.events.len(),
        dropped_events: snapshot.dropped_events,
        triggered: snapshot.triggered,
        overall,
        frames_submitted,
        direct_scanout_frames,
        composited_frames,
        submitted_by_path,
        dmabuf_inputs,
        vblank_gaps,
        max_vblank_gap_vblanks,
        max_vblank_gap_ms,
        retry_events,
        untracked_busy_retries,
        max_retry_streak,
        zero_timeout_wakes,
        max_acquire_hold_ms,
        findings,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::event::FlightEvent;
    use crate::facets::Facet;
    use crate::recorder::{
        EXPIRED_GRACE_US, FlightTrigger, expire_if_due, is_enabled, record, snapshot_lease,
        start_lease, stop_lease,
    };
    use std::sync::Mutex;

    #[test]
    fn reports_all_submissions_separately_from_input_observations() {
        let mut events: Vec<_> = (0..8)
            .map(|code| FlightEvent::frame_submitted(10, 0, 0, FramePathCode::from_u32(code)))
            .collect();
        events.push(FlightEvent::dmabuf_input(
            9,
            23,
            0,
            1,
            u32::from_le_bytes(*b"NV12"),
            false,
        ));
        let report = diagnose_snapshot(
            DiagnosticProfile::Full,
            &FlightSnapshot {
                lease_id: 1,
                facets: Facet::SCANOUT | Facet::APP_FRAME,
                started_mono_us: 0,
                snapshot_mono_us: 20,
                active: false,
                triggered: false,
                triggered_mono_us: None,
                dropped_events: 0,
                events,
            },
        );
        assert_eq!(report.frames_submitted, 8);
        assert_eq!(report.submitted_by_path.len(), 8);
        assert_eq!(report.submitted_by_path.values().sum::<u64>(), 8);
        assert!(
            report
                .format_human()
                .contains("window=23 slot=1 child NV12 modifier=0x0")
        );
    }

    static RECORDER_TEST_LOCK: Mutex<()> = Mutex::new(());

    #[test]
    fn zero_overhead_gate_grace_window_and_fail_closed_reap() {
        let _guard = RECORDER_TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        stop_lease(0);
        assert!(!is_enabled(Facet::PACING));

        // Empty or unknown facets must be rejected without allocating a lease.
        assert!(start_lease(0, 500, None, 1_000_000).is_none());
        assert!(start_lease(1 << 31, 500, None, 1_000_000).is_none());
        assert!(!is_enabled(Facet::ALL));

        let lease =
            start_lease(Facet::PACING | Facet::SCANOUT, 500, None, 1_000_000).expect("valid lease");
        assert!(is_enabled(Facet::PACING));
        assert!(is_enabled(Facet::SCANOUT));
        assert!(!is_enabled(Facet::APP_FRAME));

        record(FlightEvent::retry(1_050_000, 1_000, 1, false, true));
        record(FlightEvent::frame_submitted(
            1_051_000,
            250,
            8_333,
            FramePathCode::DirectScanout,
        ));

        let snap = snapshot_lease(lease.lease_id, false, false, 1_100_000).expect("active lease");
        assert!(snap.active);
        assert_eq!(snap.snapshot_mono_us, 1_100_000);
        assert_eq!(snap.events.len(), 2);

        // At lease deadline: hot-path probes disarm immediately, while the
        // frozen snapshot remains readable during EXPIRED_GRACE_US.
        expire_if_due(1_500_000);
        assert!(!is_enabled(Facet::PACING));
        let meta = snapshot_lease(lease.lease_id, false, true, 1_500_100)
            .expect("frozen metadata during grace window");
        assert!(!meta.active);
        assert_eq!(meta.snapshot_mono_us, 1_500_000);
        assert!(meta.events.is_empty());

        let final_snap = snapshot_lease(lease.lease_id, true, false, 1_500_200)
            .expect("frozen events during grace window");
        assert!(!final_snap.active);
        assert_eq!(final_snap.snapshot_mono_us, meta.snapshot_mono_us);
        assert_eq!(final_snap.events.len(), 2);
        // Reaped after final read.
        assert!(snapshot_lease(lease.lease_id, true, false, 1_500_300).is_none());

        // Fail-closed automatic reap if client never reads within grace window.
        let lease2 = start_lease(Facet::PACING, 500, None, 2_000_000).expect("valid lease");
        expire_if_due(2_500_000);
        assert!(!is_enabled(Facet::PACING));
        expire_if_due(2_500_000 + EXPIRED_GRACE_US);
        assert!(
            snapshot_lease(lease2.lease_id, true, false, 2_500_000 + EXPIRED_GRACE_US).is_none()
        );
    }

    #[test]
    fn trigger_arms_post_window_and_analyzer_diagnoses_clean_recovery() {
        let _guard = RECORDER_TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        stop_lease(0);
        let lease = start_lease(
            DiagnosticProfile::Stutter.facets(),
            10_000,
            Some(FlightTrigger::AnyStutter),
            10_000_000,
        )
        .expect("valid lease");

        // Trigger AnyStutter via retry streak >= 3 at t = 10_010_000 (shortens
        // deadline from 20_000_000 to 11_010_000).
        record(FlightEvent::retry(10_010_000, 1_000, 3, false, true));
        for i in 1..5u64 {
            record(FlightEvent::retry(
                10_010_000 + i * 10_000,
                1_000,
                1,
                false,
                true,
            ));
            record(FlightEvent::frame_submitted(
                10_011_000 + i * 10_000,
                220,
                8_333,
                FramePathCode::DirectScanout,
            ));
        }

        // Metadata poll before post-trigger deadline: still active, triggered = true, no event clone.
        let poll = snapshot_lease(lease.lease_id, false, true, 10_500_000).expect("polling");
        assert!(poll.active);
        assert!(poll.triggered);
        assert_eq!(poll.triggered_mono_us, Some(10_010_000));
        assert!(poll.events.is_empty());

        // Past shortened post-trigger deadline (11_010_000 < 20_000_000): disarmed, still readable.
        expire_if_due(11_050_000);
        assert!(!is_enabled(Facet::PACING));
        let snap = snapshot_lease(lease.lease_id, true, false, 11_050_000).expect("snapshot");
        assert!(!snap.active);
        assert!(snap.triggered);
        assert_eq!(snap.events.len(), 9);

        let report = diagnose_snapshot(DiagnosticProfile::Stutter, &snap);
        assert_eq!(report.duration_ms, 1_010);
        assert_eq!(report.overall, Severity::Ok);
        assert_eq!(report.untracked_busy_retries, 5);
        assert_eq!(report.vblank_gaps, 0);
        assert!(
            report
                .findings
                .iter()
                .any(|f| f.code == "drm.post_flip_ebusy_recovered")
        );
    }

    #[test]
    fn analyzer_flags_realtime_retry_spin_and_severe_vblank_gap() {
        let mut events = Vec::new();
        for i in 0..120u64 {
            events.push(FlightEvent::wait_wake(1_000_000 + i * 20, 0, 2));
            events.push(FlightEvent::retry(1_000_010 + i * 20, 0, 120, false, false));
        }
        events.push(FlightEvent::vblank_gap(1_100_000, 33_333, 378201, 0, 4));
        events.push(FlightEvent::vblank_gap(
            1_450_000, 450_000, 378255, 8_400, 54,
        ));

        let snap = FlightSnapshot {
            lease_id: 1,
            facets: DiagnosticProfile::Stutter.facets(),
            started_mono_us: 1_000_000,
            snapshot_mono_us: 1_500_000,
            active: false,
            triggered: true,
            triggered_mono_us: Some(1_450_000),
            dropped_events: 0,
            events,
        };
        let report = diagnose_snapshot(DiagnosticProfile::Stutter, &snap);
        assert_eq!(report.overall, Severity::Critical);
        assert!(
            report
                .findings
                .iter()
                .any(|f| f.code == "compositor.retry_spin")
        );
        let gap = report
            .findings
            .iter()
            .find(|f| f.code == "scanout.severe_vblank_gap")
            .unwrap();
        assert!(gap.detail.contains("54 refresh cycles"));
        assert!(gap.detail.contains("450 ms (commit to flip 8400 us)"));
        let mut cadence = snap;
        cadence.events = vec![FlightEvent::vblank_gap(1_100_000, 33_333, 378201, 0, 4)];
        let report = diagnose_snapshot(DiagnosticProfile::DirectScanout, &cadence);
        let gap = report
            .findings
            .iter()
            .find(|f| f.code == "scanout.minor_vblank_gap")
            .unwrap();
        assert!(gap.detail.contains("commit to flip unavailable"));
        assert!(!gap.title.contains("dropped"));
    }
}
