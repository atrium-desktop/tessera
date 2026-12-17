import json
import unittest

from overview_pacing import measure, render_pacing


def sample(frame, seq, stamp, interval, output="eDP-1", crtc=1, progress=0.5):
    return [
        f"tessera::cpu_frame: frame={frame} host_entry_mono_us=1 output={output} overview={progress}",
        f"tessera::scanout: crtc={crtc} flip_sequence={seq} flip_time_us={stamp} frame={frame} "
        f"interval_us=Some({interval}) connector={output} clock=monotonic",
    ]


class OverviewPacingTests(unittest.TestCase):
    def test_completion_bands_use_unrounded_first_boundary_and_both_outcomes(self):
        trace = sample(1, 1, 1000, 0)
        for frame, seq, stamp, interval, returned, ready in [
            (2, 2, 9000, 8000, 8750, 8200),       # 250, KMS last
            (3, 4, 25000, 16000, 16000, 16750),  # 250, fence last
            (4, 6, 41001, 16001, 32750, 32750),  # 250.5, tie
            (5, 8, 57001, 16000, 43000, 49001),  # exactly on boundary
            (6, 9, 65001, 8000, 58000, 59000),   # open-ended band
        ]:
            trace += sample(frame, seq, stamp, interval)
            trace[-1] += (f" commit_mono_us=Some({stamp - interval + 1})"
                          f" commit_return_mono_us=Some({returned})"
                          f" render_ready_mono_us=Some({ready})")
        result = measure(trace, "eDP-1")
        bands = {b["upper_us"]: b for b in result["completion_bands"]}
        self.assertEqual(bands[250], {"upper_us": 250, "intervals": 2, "gap_intervals": 1,
                                      "fence_later": 1, "kms_return_later": 1, "tied": 0})
        self.assertEqual(bands[500]["tied"], 1)
        self.assertEqual(bands[0]["gap_intervals"], 1)
        self.assertEqual(bands[None]["intervals"], 1)
        self.assertEqual(result["single_cycle_work"]["ready_minus_commit_return"]["p50_us"], -550)
        trace[-1] = trace[-1].replace("Some(59000)", "None")
        self.assertIsNone(measure(trace, "eDP-1")["completion_bands"])

    def test_commit_return_and_fence_must_both_precede_first_boundary(self):
        trace = sample(1, 1, 1000, 0)
        for i, (returned, ready) in enumerate([(4000, 7500), (9000, 6500),
                                                (3000, 9100), (1500, 4500), (7000, 5000)]):
            base = i * 16000
            trace += sample(i + 2, 3 + 2 * i, base + 17000, 16000)
            trace[-1] += (f" commit_mono_us=Some({base + 2000})"
                          f" commit_return_mono_us=Some({base + returned})"
                          f" render_ready_mono_us=Some({base + ready})")
        result = measure(trace, "eDP-1")
        self.assertEqual(result["gap_commit_return"], {"at_or_after": 1, "missing_or_invalid": 1})
        self.assertEqual(result["gap_commit_duration"]["samples"], 4)
        self.assertEqual(result["gap_both_early_margin"]["samples"], 2)
        self.assertEqual(result["gap_both_early_margin"]["p50_us"], 1500)
        self.assertEqual(result["gap_both_early_margin"]["max_us"], 2000)

    def test_lightweight_trace_pairs_later_event_without_gpu_queries(self):
        trace = sample(1, 1, 1000, 0)
        trace.append("tessera::scanout: frame=2 record_start_mono_us=1200 submit_return_mono_us=2300")
        trace += sample(2, 2, 9000, 8000)
        trace[-1] += (" commit_mono_us=Some(3000) commit_return_mono_us=Some(7000)"
                      " render_ready_mono_us=Some(6000)")
        trace += sample(3, 3, 17000, 8000)
        trace[-1] += (" commit_mono_us=Some(10000) commit_return_mono_us=Some(11000)"
                      " render_ready_mono_us=Some(16500)")
        trace += sample(4, 5, 33000, 16000)
        trace[-1] += (" commit_mono_us=Some(21000) commit_return_mono_us=Some(22000)"
                      " render_ready_mono_us=Some(26000)")
        result = measure(trace, "eDP-1")
        single = result["single_cycle_work"]
        self.assertEqual(single["missing_completion"], 0)
        self.assertEqual(single["missing_gpu"], 2)
        self.assertEqual(single["completion_margin"]["p5_us"], 500)
        self.assertEqual(single["completion_margin"]["max_us"], 2000)
        self.assertEqual(single["record_start_to_submit_return"]["p50_us"], 1100)
        self.assertEqual(single["ready_minus_submit_return"]["p50_us"], 3700)
        self.assertEqual(result["gap_work"]["completion_margin"]["p50_us"], -1000)

    def test_record_offsets_use_previous_dispatch_and_preserve_overlap(self):
        trace = sample(1, 1, 1000, 0)
        trace[-1] += " dispatch_mono_us=Some(750)"
        trace += sample(2, 2, 9000, 8000)
        trace[-1] += " dispatch_mono_us=Some(9600)"
        trace += sample(3, 4, 25000, 16000)
        trace += [
            "tessera::scanout: frame=2 record_start_mono_us=1500 submit_return_mono_us=2000",
            "tessera::scanout: frame=3 record_start_mono_us=9300 submit_return_mono_us=10500",
        ]
        result = measure(trace, "eDP-1")
        single = result["single_cycle_work"]
        gap = result["gap_work"]
        self.assertEqual(single["previous_dispatch_minus_flip"]["p50_us"], -250)
        self.assertEqual(single["record_start_minus_previous_dispatch"]["p50_us"], 750)
        self.assertEqual(gap["record_start_minus_previous_dispatch"]["p50_us"], -300)
        self.assertEqual(gap["record_start_minus_previous_flip"]["p50_us"], 300)

    def test_lightweight_host_entry_keeps_signed_overlap_and_missing_dispatch(self):
        trace = sample(1, 1, 1000, 0)
        trace[-1] += " dispatch_mono_us=Some(850)"
        trace += sample(2, 2, 9000, 8000)
        trace[-2] = trace[-2].replace("entry_mono_us=1 ", "entry_mono_us=800 ")
        trace += sample(3, 4, 25000, 16000)
        trace += ["tessera::cpu_frame: frame=2 draw_desktop_us=250 end_us=100",
                  "tessera::cpu_frame: frame=4 draw_desktop_us=999 end_us=120"]
        result = measure(trace, "eDP-1")
        metric = "host_entry_minus_previous_dispatch"
        self.assertEqual(result["single_cycle_work"][metric]["p50_us"], -50)
        self.assertIsNone(result["gap_work"][metric])
        self.assertEqual(result["single_cycle_work"]["draw_desktop"]["p50_us"], 250)
        self.assertIsNone(result["gap_work"]["draw_desktop"])
        self.assertIsNone(result["completion_bands"])

    def test_iteration_requires_contained_submission_and_uses_previous_dispatch(self):
        trace = sample(1, 1, 1000, 0)
        trace[-1] += " dispatch_mono_us=Some(1100)"
        trace += sample(2, 2, 9000, 8000) + sample(3, 4, 25000, 16000)
        trace += [
            "tessera::scanout: frame=2 record_start_mono_us=3200 submit_return_mono_us=4400",
            "tessera::flip_detail: iteration_start_us=1300 wayland_done_us=1800 prepared_us=1900 "
            "render_start_us=2200 iteration_end_us=6000",
            "tessera::scanout: frame=3 record_start_mono_us=10500 submit_return_mono_us=14000",
            "tessera::flip_detail: iteration_start_us=9500 wayland_done_us=9700 prepared_us=9800 "
            "render_start_us=10000 iteration_end_us=12000",
        ]
        result = measure(trace, "eDP-1")
        single = result["single_cycle_work"]
        self.assertEqual(single["iteration_start_minus_previous_dispatch"]["p50_us"], 200)
        self.assertEqual(single["wayland_dispatch"]["p50_us"], 500)
        self.assertEqual(single["iteration_preparation"]["p50_us"], 100)
        self.assertEqual(single["input_and_queue"]["p50_us"], 300)
        self.assertEqual(single["render_start_to_record"]["p50_us"], 1000)
        self.assertEqual(single["missing_iterations"], 0)
        self.assertEqual(result["gap_work"]["missing_iterations"], 1)
        self.assertIsNone(result["gap_work"]["wayland_dispatch"])
        with self.assertRaises(ValueError):
            measure(trace + [trace[-1]], "eDP-1")

    def test_older_trace_cannot_establish_submission_return(self):
        trace = sample(1, 1, 1000, 0) + sample(2, 3, 17000, 16000)
        trace[-1] += " commit_mono_us=Some(2000) render_ready_mono_us=Some(5000)"
        result = measure(trace, "eDP-1")
        self.assertEqual(result["gap_commit_return"], {"at_or_after": 0, "missing_or_invalid": 1})
        self.assertEqual(result["gap_work"]["missing_completion"], 1)
        self.assertIsNone(result["gap_commit_duration"])
        self.assertIsNone(result["gap_both_early_margin"])
        self.assertEqual(result["gap_ready_minus_commit"]["p50_us"], 3000)

    def test_repaint_scopes_and_late_pixels_are_independent_per_flip(self):
        trace = sample(1, 1, 1000, 0) + sample(2, 2, 9000, 8000)
        trace += sample(3, 4, 25000, 16000) + sample(4, 5, 33000, 8000)
        trace += [
            "tessera::cpu_frame: frame=2 output=eDP-1 input_damage=area target_damage=full repaint=full",
            "tessera::cpu_frame: frame=3 output=eDP-1 input_damage=area target_damage=area repaint=full",
            "tessera::cpu_frame: frame=4 output=DP-2 input_damage=area target_damage=full repaint=full",
        ]
        gpu = "tessera::gpu_frame: target=eDP-1 frame=3 damage_px=5 repaint_px=20 output_px=20 gpu_ms=1 "
        trace += [gpu + "stage=desktop", gpu + "stage=recorded",
                  gpu.replace("eDP-1", "DP-2").replace("px=5", "px=3") + "stage=recorded"]
        report = measure(trace, "eDP-1")
        single = report["single_cycle_work"]["repaint"]
        self.assertEqual(single["expanded_to_full_target"], 1)
        self.assertEqual(single["missing_scopes"], 1)
        self.assertEqual(single["missing_areas"], 2)
        gap = report["gap_work"]["repaint"]
        self.assertEqual(gap["expanded_to_full_repaint"], 1)
        self.assertEqual(gap["full_repaints"], 1)
        self.assertEqual(gap["area_samples"], 1)
        self.assertEqual((gap["damage_px"], gap["repaint_px"], gap["output_px"]), (5, 20, 20))
        for value in (6, -1, 21):
            with self.assertRaises(ValueError):
                measure(trace + [gpu.replace("px=5", f"px={value}") + "stage=upload-batches"], "eDP-1")

    def test_upload_queries_distinguish_zero_missing_and_late_results(self):
        trace = sample(1, 1, 1000, 0) + sample(2, 2, 9000, 8000)
        trace += sample(3, 4, 25000, 16000) + sample(4, 5, 33000, 8000)
        trace += [
            "tessera::gpu_frame: target=eDP-1 frame=3 stage=upload-batches gpu_ms=1.125",
            "tessera::gpu_frame: target=eDP-1 frame=2 stage=upload-batches gpu_ms=0.000",
            "tessera::gpu_frame: target=DP-2 frame=4 stage=upload-batches gpu_ms=2.000",
        ]
        report = measure(trace, "eDP-1")
        single = report["single_cycle_work"]
        self.assertEqual(single["missing_uploads"], 1)
        self.assertEqual(single["gpu_upload_batches"]["samples"], 1)
        self.assertEqual(single["gpu_upload_batches"]["p50_us"], 0)
        gap = report["gap_work"]
        self.assertEqual(gap["missing_gpu"], 1)
        self.assertEqual(gap["missing_uploads"], 0)
        self.assertEqual(gap["gpu_upload_batches"]["p50_us"], 1125)

    def test_gpu_queries_join_their_own_flip_after_slot_reuse(self):
        trace = sample(1, 10, 1000, 0)
        trace += [
            "tessera::gpu_frame: frame=2 record_start_mono_us=2000 submit_return_mono_us=3100",
            *sample(2, 11, 9000, 8000),
            "tessera::gpu_frame: frame=3 record_start_mono_us=10000 submit_return_mono_us=13500",
            *sample(3, 13, 25000, 16000),
            "tessera::scanout: gap frame=3 crtc=1 flip_sequence=13 connector=eDP-1 "
            "clock=monotonic render_ready_mono_us=Some(18100)",
            "tessera::gpu_frame: target=eDP-1 frame=3 stage=recorded gpu_ms=4.200",
            "tessera::gpu_frame: target=eDP-1 frame=3 stage=desktop gpu_ms=3.000",
            "tessera::gpu_frame: target=DP-1 frame=3 stage=desktop gpu_ms=7.000",
            "tessera::gpu_frame: target=DP-1 frame=3 stage=recorded gpu_ms=8.000",
            "tessera::gpu_frame: target=eDP-1 frame=2 stage=recorded gpu_ms=3.500",
        ]
        result = measure(trace, "eDP-1")
        single = result["single_cycle_work"]
        self.assertEqual(single["record_start_to_submit_return"]["p50_us"], 1100)
        self.assertEqual(single["gpu_recorded"]["p50_us"], 3500)
        self.assertIsNone(single["ready_minus_submit_return"])
        gap = result["gap_work"]
        self.assertEqual(gap["gpu_recorded"]["p50_us"], 4200)
        self.assertEqual(gap["gpu_desktop"]["p50_us"], 3000)
        self.assertEqual(gap["gpu_recorded_minus_desktop"]["p50_us"], 1200)
        self.assertIsNone(single["gpu_desktop"])
        self.assertIsNone(single["gpu_recorded_minus_desktop"])
        self.assertEqual(gap["record_start_to_submit_return"]["p50_us"], 3500)
        self.assertEqual(gap["ready_minus_submit_return"]["p50_us"], 4600)
        self.assertEqual(gap["submit_return_margin"]["p50_us"], 3500)
        self.assertEqual(gap["post_submit_residual"]["p50_us"], 400)
        self.assertIsNone(single["post_submit_residual"])
        self.assertEqual(single["missing_gpu"], 0)

    def test_residual_uses_matched_timestamps_and_keeps_overlap_signed(self):
        trace = sample(1, 1, 1000, 0)
        for frame, duration, offset in [(2, 4000, 3500), (3, 1000, 1900), (4, None, 100)]:
            stamp = 1000 + (frame - 1) * 8000
            end = stamp - 5000
            trace += sample(frame, frame, stamp, 8000)
            trace[-1] += f" render_ready_mono_us=Some({end + offset})"
            trace.append(f"tessera::gpu_frame: frame={frame} record_start_mono_us={end - 1} "
                         f"submit_return_mono_us={end}")
            if duration is not None:
                trace.append(f"tessera::gpu_frame: frame={frame} target=eDP-1 "
                             f"stage=recorded gpu_ms={duration / 1000}")
        work = measure(trace, "eDP-1")["single_cycle_work"]
        self.assertEqual(work["missing_gpu"], 1)
        self.assertEqual(work["post_submit_residual"]["samples"], 2)
        self.assertEqual(work["post_submit_residual"]["p50_us"], -500)
        self.assertEqual(work["post_submit_residual"]["max_us"], 900)

    def test_gap_timing_joins_late_metadata_and_preserves_missing_fences(self):
        trace = sample(1, 1, 1000, 0) + sample(2, 4, 25000, 24000)
        trace[2] = trace[2].replace("host_entry_mono_us=1", "host_entry_mono_us=9100")
        trace.append(
            "tessera::scanout: gap frame=2 crtc=1 flip_sequence=4 vblanks=3 "
            "connector=eDP-1 clock=monotonic commit_mono_us=Some(9200) render_ready_mono_us=None"
        )
        trace += sample(3, 6, 41000, 16000)
        trace[-1] += " commit_mono_us=Some(31000) render_ready_mono_us=Some(33000)"
        trace.append(
            "tessera::scanout: gap frame=3 crtc=1 flip_sequence=6 connector=DP-1 "
            "clock=monotonic commit_mono_us=Some(40000)"
        )
        result = measure(trace, "eDP-1")
        self.assertEqual(result["flip_to_host_entry"]["samples"], 1)
        self.assertEqual(result["flip_to_host_entry"]["p50_us"], 8100)
        self.assertEqual(result["intervening_vblanks"], 3)
        self.assertEqual(result["gap_intervals"], 2)
        self.assertEqual(result["gap_host_entry_at_or_after_first_vblank"], 1)
        self.assertEqual(result["gap_commit_start"], {"at_or_after": 1, "missing": 0})
        self.assertEqual(result["gap_render_ready"], {"at_or_after": 1, "missing": 1})
        self.assertEqual(result["gap_host_to_commit"]["samples"], 2)
        self.assertEqual(result["gap_host_to_commit"]["p50_us"], 100)
        self.assertEqual(result["gap_ready_minus_commit"]["samples"], 1)
        self.assertEqual(result["gap_ready_minus_commit"]["p50_us"], 2000)

    def test_ready_can_precede_commit_and_reversed_host_stamps_are_excluded(self):
        trace = sample(1, 1, 1000, 0) + sample(2, 3, 17000, 16000)
        trace[-1] += " commit_mono_us=Some(4800) render_ready_mono_us=Some(4300)"
        trace += sample(3, 5, 33000, 16000)
        trace[-2] = trace[-2].replace("host_entry_mono_us=1", "host_entry_mono_us=21500")
        trace[-1] += " commit_mono_us=Some(21000) render_ready_mono_us=Some(23000)"
        result = measure(trace, "eDP-1")
        self.assertEqual(result["gap_host_to_commit"]["samples"], 1)
        self.assertEqual(result["gap_ready_minus_commit"]["samples"], 1)
        self.assertEqual(result["gap_ready_minus_commit"]["p50_us"], -500)

    def test_ready_margin_only_uses_matching_flip_and_first_boundary(self):
        trace = sample(1, 1, 1000, 0) + sample(2, 2, 9000, 8000)
        gpu = trace[-1].replace("::scanout", "::gpu_frame")
        trace.append(gpu + " render_ready_mono_us=Some(8300)")
        trace.append(gpu.replace("9000", "8900") + " render_ready_mono_us=Some(1)")
        trace += sample(3, 4, 25000, 16000)
        trace[-1] += " render_ready_mono_us=Some(17300)"
        result = measure(trace, "eDP-1")
        self.assertEqual(result["single_cycle_ready_margin"]["p50_us"], 700)
        self.assertEqual(result["gap_ready_margin"]["p50_us"], -300)
        self.assertEqual(result["intervals"], 2)

    def test_wrap_idle_and_output_isolation(self):
        trace = (
            sample(1, 2**32 - 1, 100, 0)
            + sample(2, 4, 200, 100, output="DP-1")
            + sample(3, 1, 16767, 16667)
            + sample(4, 2, 25100, 8333, progress=1)
            + sample(5, 99, 900000, 874900)
            + sample(6, 100, 908333, 8333)
            + sample(7, 101, 916666, 8333, crtc=2)
            + sample(8, 102, 924999, 8333)[:1]
        )
        result = measure(trace, "eDP-1")
        self.assertEqual(result["intervals"], 2)
        self.assertEqual(result["intervening_vblanks"], 1)
        self.assertEqual(result["p99_us"], 16667)
        self.assertEqual(result["unmatched_commits"], 1)

    def test_no_inference_from_missing_flips_or_discontinuities(self):
        first = sample(1, 9, 100, 0)
        for tail in [[], sample(2, 8, 200, 100), sample(2, 10, 200, 99),
                     sample(2, 10, 200, 100, crtc=2)]:
            with self.assertRaises(ValueError):
                measure(first + tail, "eDP-1")


def rendered(frame, start, progress, event=None):
    lines = [
        f"tessera::pacing: render_start_us={start}",
        f"tessera::cpu_frame: frame={frame} queries_us=0",
    ]
    if event:
        lines.append(f"tessera::pacing: callback=arm mono_us={start + 900}")
    lines.append(
        f"tessera::cpu_frame: stage=submitted overview={progress} "
        "continuing=true total_us=1000 budget_us=8333"
    )
    if event:
        lines.append(f"tessera::pacing: callback={event} mono_us={start + 8000}")
    return lines


class RenderPacingTests(unittest.TestCase):
    def test_header_binds_progress_to_one_backend_and_source(self):
        profile = {"backend": "drm", "connector": "eDP-1", "clients": 6,
                   "active": 1, "client_commits": [300], "elapsed_us": 5000000}

        def header(**changes):
            return "overview-profile-v1 " + json.dumps(profile | changes)

        trace = sample(1, 1, 1000, 0) + sample(2, 2, 9000, 8000)
        self.assertEqual(measure([header()] + trace, "eDP-1")["profile"], profile)
        self.assertNotIn("profile", measure(trace, "eDP-1"))
        for invalid in [header(backend="nested"), header(connector="DP-2"),
                        header(client_commits=[0]), header(active=2), header(elapsed_us=0),
                        header(active=True), "overview-profile-v2 {}"]:
            with self.assertRaises(ValueError):
                measure([invalid] + trace, "eDP-1")
        with self.assertRaises(ValueError):
            measure([header()] + trace + [header()] + trace, "eDP-1")
        nested = rendered(1, 1000, 0.2, "done") + rendered(2, 17000, 0.4, "done")
        static = header(backend="nested-private", active=0, client_commits=[])
        self.assertEqual(render_pacing([static] + nested, "nested")["profile"]["active"], 0)
        with_prov = header(
            backend="nested-private",
            provenance={"tessera": {"rev": "abc", "dirty": True}, "host": {"kernel": "6.x"}},
        )
        self.assertEqual(
            render_pacing([with_prov] + nested, "nested")["profile"]["provenance"]["tessera"]["rev"],
            "abc",
        )
        bad_prov = header(backend="nested-private", provenance="not-a-dict")
        with self.assertRaises(ValueError):
            render_pacing([bad_prov] + nested, "nested")

    def test_host_gaps_match_only_the_observed_wait(self):
        def host(stamp, crtc=1):
            flip = {
                "connector": "eDP-1", "crtc": crtc, "flip_mono_us": stamp,
                "last_vblank_gap": {
                    "flip_mono_us": 15000, "interval_us": 16000, "vblanks": 2,
                } if stamp >= 15000 else None,
            }
            return json.dumps({"frame": {"compositor_pid": 5, "output_flips": [flip]}})

        trace = rendered(1, 1000, 0.2, "done") + rendered(2, 17000, 0.4, "done")
        logs = [host(100), host(15000), host(23000)]
        result = render_pacing(trace, "nested", None, logs, "eDP-1")["host"]
        self.assertEqual(result["covered_waits"], 1)
        self.assertEqual(result["long_waits_with_sampled_gap"], 1)
        for invalid in [[], [host(90000)], [host(100), host(15000, 2)]]:
            with self.assertRaises(ValueError):
                render_pacing(trace, "nested", None, invalid, "eDP-1")

    def test_delayed_gpu_result_and_callback_timeout(self):
        trace = (
            rendered(10, 1000, 0.1, "done")
            + rendered(11, 9333, 0.5, "timeout")
            + rendered(12, 27000, 0.9, "done")
            + rendered(13, 50000, 1.0, "done")
            + ["tessera::gpu_frame: target=union frame=10 stage=recorded gpu_ms=9.125"]
            + ["tessera::gpu_frame: target=union frame=10 stage=desktop gpu_ms=3.5"]
        )
        report = render_pacing(trace, "nested")
        self.assertEqual(report["render_interval"]["samples"], 2)
        self.assertEqual(report["long_intervals"], 1)
        self.assertEqual(report["callback_timeouts"], 1)
        self.assertEqual(report["long_with_timeout"], 1)
        self.assertEqual(report["long_missing_gpu"], 1)
        self.assertIsNone(report["long_callback_wait"])
        self.assertEqual(report["callback_wait"]["p50_us"], 7100)
        self.assertEqual(report["callback_to_render"]["max_us"], 333)
        self.assertEqual(report["gpu_recorded"]["max_us"], 9125)
        self.assertEqual(report["gpu_over_budget"], 1)
        self.assertEqual(report["missing_gpu"], 1)
        self.assertEqual(render_pacing(trace, "nested", 1)["gpu_recorded"], None)

    def test_long_interval_uses_the_preceding_frame(self):
        trace = rendered(1, 1000, 0.2, "done") + rendered(2, 17000, 0.4, "done")
        trace.append("tessera::gpu_frame: target=union frame=1 stage=recorded gpu_ms=9")
        report = render_pacing(trace, "nested")
        self.assertEqual(report["long_gpu_over_budget"], 1)
        self.assertEqual(report["long_cpu_over_budget"], 0)
        self.assertEqual(report["long_callback_wait"]["p50_us"], 7100)
        self.assertEqual(report["long_callback_to_render"]["p50_us"], 8000)

    def test_never_join_across_idle_or_infer_hardware(self):
        trace = (
            rendered(1, 1, 0.8)
            + rendered(2, 8334, 1.0)
            + rendered(3, 999000, 0.7)
            + rendered(4, 1007333, 0.5)
        )
        report = render_pacing(trace, "headless")
        self.assertEqual(report["render_interval"]["samples"], 1)
        self.assertEqual(report["long_intervals"], 0)
        self.assertNotIn("callback_wait", report)
        with self.assertRaises(ValueError):
            render_pacing(trace, "nested")
        with self.assertRaises(ValueError):
            render_pacing([], "headless")
