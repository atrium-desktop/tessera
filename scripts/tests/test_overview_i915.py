import json
import os
from pathlib import Path
from tempfile import TemporaryDirectory
import unittest

from overview_i915 import RefreshWindow, capture, correlate
from overview_pacing import measure


def sample(start, mhz=1800, *, requested=2100, wait=0, reasons=()):
    return json.dumps(dict(gt="gt0", tid=10, mode="all", start_us=start, end_us=start + 10, wait_ns=wait,
                           mhz=mhz, requested_mhz=requested, throttled=int(bool(reasons)),
                           reasons=reasons))


class FrequencyTests(unittest.TestCase):
    def test_first_period_only_and_no_crossing_reads(self):
        trace = []
        for frame, seq, stamp, elapsed in [(1, 1, 1000, 0), (2, 2, 9000, 8000),
                                           (3, 4, 25000, 16000)]:
            trace.extend([
                f"tessera::cpu_frame: frame={frame} host_entry_mono_us=1 output=eDP-1 overview=0.4",
                f"tessera::scanout: crtc=1 flip_sequence={seq} flip_time_us={stamp} frame={frame} "
                f"interval_us=Some({elapsed}) connector=eDP-1 clock=monotonic",
            ])
        rows = [sample(997), sample(2000, 0), sample(4500, 1600, wait=1000),
                sample(8999, wait=2000), sample(9009, 1900, wait=3000, reasons=["pl4"]),
                sample(12000, 2100, wait=3000, reasons=["pl4"]), sample(17000, 800, wait=4000)]
        report = measure(trace, "eDP-1", i915=rows)["i915"]
        self.assertEqual(report["by_desktop_duration"]["missing"]["frames"], 2)
        single, gap = report["single_cycle"], report["gap"]
        self.assertEqual(single["reads"], 2)
        self.assertEqual(single["zero_mhz_reads"], 1)
        self.assertEqual(single["active_mhz"]["p50"], 1600)
        self.assertEqual(single["runqueue_wait_us"]["p50"], 1)
        self.assertEqual(gap["reads"], 2)
        self.assertEqual(gap["active_mhz"]["p50"], 2000)
        self.assertEqual(gap["runqueue_wait_us"]["p50"], 0)
        self.assertEqual(gap["reason_frames"], {"pl4": 1})

        # Late queries must use the measured frame's first refresh window.
        trace.extend([
            "tessera::gpu_frame: target=eDP-1 frame=3 stage=desktop gpu_ms=8.001",
            "tessera::gpu_frame: target=eDP-1 frame=2 stage=desktop gpu_ms=4.000",
            "tessera::gpu_frame: target=DP-1 frame=3 stage=desktop gpu_ms=5.000",
        ])
        groups = measure(trace, "eDP-1", i915=rows)["i915"]["by_desktop_duration"]
        self.assertEqual(groups["up_to_half_period"]["active_mhz"]["p50"], 1600)
        self.assertEqual(groups["over_period"]["active_mhz"]["p50"], 2000)
        self.assertEqual(groups["over_period"]["gap_intervals"], 1)
        self.assertEqual(groups["up_to_half_period"]["gap_intervals"], 0)
        self.assertEqual(groups["over_period"]["reason_frames"], {"pl4": 1})
        self.assertEqual(groups["missing"]["frames"], 0)
        self.assertEqual(groups["over_half_to_one_period"]["frames"], 0)

    def test_pair_clock_readings_and_separate_repeated_limit_flags(self):
        rows = [
            sample(50, 0, reasons=["pl4"]),
            sample(150, 1350, reasons=["pl4", "pl1"]),
            sample(250, 1050, requested=0, reasons=["pl4"]),
            sample(1050, 2200, reasons=["pl4"]),
            sample(2050, 800),
            sample(2100, 900, reasons=["pl4"]),
        ]
        intervals = [RefreshWindow(i, i + 1000, i > 0) for i in (0, 1000, 2000, 3000)]
        report = correlate(rows, intervals)
        overall = report["overall"]
        self.assertEqual((overall["frames"], overall["covered"]), (4, 3))
        self.assertEqual(overall["multi_read_frames"], 2)
        self.assertEqual(overall["reason_frames"], {"pl4": 3, "pl1": 1})
        self.assertEqual(overall["reason_on_every_read_frames"], {"pl4": 1})
        self.assertEqual(overall["throttled_reads"], 5)
        self.assertEqual(overall["active_minus_requested_mhz"]["p50"], -750)
        self.assertEqual(overall["active_minus_requested_mhz"]["maximum"], 100)

    def test_duration_bands_follow_refresh_rate_and_include_upper_bounds(self):
        for period in (8333.5, 16667):
            def band(duration):
                return RefreshWindow(100, 100 + period, False, duration).duration_band()

            self.assertEqual(band(int(period / 2)), "up_to_half_period")
            self.assertEqual(band(int(period / 2) + 1), "over_half_to_one_period")
            self.assertEqual(band(int(period)), "over_half_to_one_period")
            self.assertEqual(band(int(period) + 1), "over_period")
            self.assertEqual(band(None), "missing")

    def test_unknown_frequency_and_missing_samples_stay_distinct(self):
        result = correlate([sample(1000, 0)], [RefreshWindow(0, 8000, False), RefreshWindow(8000, 16000, True)])
        self.assertIsNone(result["single_cycle"]["active_mhz"])
        self.assertIsNone(result["single_cycle"]["runqueue_wait_us"])
        self.assertEqual(result["gap"]["covered"], 0)
        self.assertEqual(result["gap"]["frames"], 1)

    def test_control_modes_do_not_touch_excluded_counters(self):
        with TemporaryDirectory() as directory:
            gt = Path(directory)
            for mode in ("cpu", "frequency", "throttle", "all"):
                if mode == "frequency":
                    (gt / "rps_act_freq_mhz").write_text("1550")
                    (gt / "rps_cur_freq_mhz").write_text("1650")
                if mode == "throttle":
                    (gt / "throttle_reason_status").write_text("1")
                    (gt / "throttle_reason_pl4").write_text("1")
                rows = list(capture(gt, os.getpid(), 1, 1000000, mode))
                self.assertEqual(len(rows), 1)
                row = rows[0]
                intervals = [RefreshWindow(row["start_us"], row["end_us"] + 1, False)]
                report = correlate([json.dumps(row)], intervals)["single_cycle"]
                self.assertEqual(report["active_mhz"] is None, mode in ("cpu", "throttle"))
                self.assertEqual(report["throttled_frames"], 1 if mode in ("all", "throttle") else None)

    def test_rejects_unrelated_and_non_monotonic_data(self):
        for rows in [[], [sample(9000)], [sample(1000), sample(2000).replace("gt0", "gt1")], [sample(2000), sample(1000)],
                     [sample(1000, wait=500), sample(2000, wait=400)]]:
            with self.assertRaises(ValueError):
                correlate(rows, [RefreshWindow(0, 8000, False)])
