"""Hardware archive validation and automatic measurement decisions without a seat."""

import json
from pathlib import Path
import tempfile
import unittest

import perf_bisect
import perf_history
import perf_live
from video_gpu import summarize
from video_workloads import PatternScene


def measurement(rev, duration):
    return dict(id=str(rev), machine="same", workload="covered-video-v1",
                trials=[dict(full=duration, covered=1, pixels=[10, 5])] * 9)


class BisectTests(unittest.TestCase):
    def test_monotone_boundary(self):
        seen = []
        def measure(rev):
            seen.append(rev)
            return measurement(rev, 1 if rev < 5 else 1.2)
        result = {}
        status = perf_bisect.search(list(range(9)), measure, "full", 10, result)
        self.assertEqual(status, "boundary")
        self.assertEqual((result["lower"], result["upper"]), (4, 5))
        self.assertEqual(seen, [0, 8, 4, 6, 5])

    def test_uncertainty_does_not_advance_the_lower_bound(self):
        log = {}
        status = perf_bisect.search([0, 1, 2], lambda i: measurement(i, [1, 1.1, 1.4][i]),
                                    "full", 10, log)
        self.assertEqual(status, "inconclusive")
        self.assertEqual((log["lower"], log["upper"]), (0, 2))
        self.assertEqual(perf_bisect.search([0, 1], lambda i: measurement(i, 1), "full", 10, {}),
                         "no-regression")

    def test_reject_environment_change(self):
        with self.assertRaisesRegex(ValueError, "environment"):
            perf_bisect.classify(measurement(0, 1), dict(measurement(1, 2), machine="other"), "full", 5, .01)


class LiveHistoryTests(unittest.TestCase):
    def setUp(self):
        temp = tempfile.TemporaryDirectory()
        self.addCleanup(temp.cleanup)
        self.root = Path(temp.name)
        self.run = self.root / "run"
        self.run.mkdir()
        meta = dict(workload="shm", backend="drm", kernel="test", trace=False,
                    display=dict(connector="test", geometry=dict(mode=dict(width=800, height=600,
                                                                           refresh_mhz=120000))),
                    sha256="binary", fixture_sha256="fixture", config_sha256=None, fullscreen_settle_seconds=1)
        (self.run / "metadata.json").write_text(json.dumps(meta))
        report = dict(schema=1, started_at=1, suite="performance", status="passed", backend="drm")
        (self.root / "report.json").write_text(json.dumps(report))
        results = {}
        windows = [dict(app_id="probe", position=dict(x=0, y=0), size=dict(w=20, h=20), minimized=False)]
        for i, name in enumerate(PatternScene.phases):
            records = []
            for j in range(9 if name == "idle" else 13):
                frames = 0 if name == "idle" else 30 * j
                records.append(dict(mono_ns=(i * 20 + j + 1) * 500_000_000, compositor={}, player=None,
                                    frame=dict(compositor_pid=1, total_frames=frames, budget_miss_frames=0,
                                               path_counts_total=dict(composited=frames))))
            (self.run / f"{name}.jsonl").write_text("".join(json.dumps(r) + "\n" for r in records))
            results[name] = dict(summarize(records), before=windows, after=windows)
        self.results = self.run / "results.json"
        self.results.write_text(json.dumps(results))

    def test_physical_pass_requires_raw_replay_and_stall_control(self):
        from unittest.mock import patch

        record = dict(connector="DP-1", refresh_mhz=120000, trace=True, status="passed")
        manifest = dict(format="tessera-window-pace-run-v2", connector="DP-1", refresh_mhz=120000,
                        detail=True, control=True, runs=2, frames=241)
        (self.run / "run.json").write_text(json.dumps(manifest))
        row = dict(frames=241, missed_slots=0, p99_ns=8333000, max_ns=8334000, expectation_met=True)
        runs = {"normal-1": row, "normal-2": row, "stall": dict(row, missed_slots=2)}
        summary = self.run / "summary.json"
        summary.write_text(json.dumps(dict(status="passed", runs=runs)))
        with patch("subprocess.run") as replay:
            replay.return_value.returncode = 0
            replay.return_value.stdout = summary.read_bytes()
            result = perf_live.physical(self.run, record)
            self.assertEqual((result["intervals"], result["missed_slots"]), (480, 0))
            del runs["stall"]
            summary.write_text(json.dumps(dict(status="passed", runs=runs)))
            with self.assertRaisesRegex(ValueError, "differs"):
                perf_live.physical(self.run, record)
            replay.return_value.stdout = summary.read_bytes()
            with self.assertRaisesRegex(ValueError, "differs"):
                perf_live.physical(self.run, record)

    def test_replay_missing_counters_and_mismatch(self):
        record = perf_history.read(self.root)
        scene = record["scene"]
        base, _, machine = perf_live.baseline(self.root, "drm")
        self.assertIsNone(machine)
        self.assertIsNone(perf_live.compare(base, scene)["covered"]["render_pct"])
        with self.assertRaisesRegex(ValueError, "incompatible"):
            perf_live.compare(base, dict(scene, setup="different"))
        with self.assertRaisesRegex(ValueError, "same live backend"):
            perf_live.baseline(self.root, "nested")

    def test_reject_tampered_summary(self):
        data = json.loads(self.results.read_text())
        data["covered"]["budget_misses"] = 1
        self.results.write_text(json.dumps(data))
        with self.assertRaisesRegex(ValueError, "disagree"):
            perf_history.read(self.root)

    def test_reject_partial_capture(self):
        (self.run / "idle.jsonl").write_text("")
        with self.assertRaisesRegex(ValueError, "incomplete"):
            perf_history.read(self.root)


class WorkerTests(unittest.TestCase):
    def test_contention_resets_the_quiet_window_and_never_retries_samples(self):
        import runpy
        from unittest.mock import patch

        wait = runpy.run_path(str(Path(__file__).with_name("run-tests.py")))["wait_idle"]
        times = iter(range(5))
        totals = iter((0, 0, 15000, 15001, 15002))
        with patch.dict(wait.__globals__, pressure=lambda: next(totals)), \
                patch("time.monotonic", side_effect=lambda: next(times)), patch("time.sleep"):
            self.assertEqual(wait(5), 4)
        with patch.dict(wait.__globals__, pressure=iter((0, 10000, 20000)).__next__), \
                patch("time.monotonic", side_effect=(0, 1, 2)), patch("time.sleep"), \
                self.assertRaisesRegex(ValueError, "pressure"):
            wait(2)

    def test_virtual_gate_replays_every_observation(self):
        observations = {}
        for i in range(1, 241):
            due = 1 + i * 1_000_000_000 // 120
            observations[i] = dict(deadline_ns=due, sample_ns=due, visible_frame=i,
                                   first_flush_ns=due-1, last_dispatch_ns=due)
        data = dict(input_mono_ns=1, unobserved_slots=[], changed_slots=240, skipped_content=[],
                    p99_slots=1, p999_slots=1, max_gap_slots=1, observer_max_lateness_us=0,
                    last_visible_frame=240, first_changed_slot=1, trailing_unchanged_slots=0,
                    all_slots_changed=True, interval_budget_met=True, repeated_slots=[])
        perf_history.verify_deadlines(data, observations)
        observations[120]["visible_frame"] = 119
        with self.assertRaisesRegex(ValueError, "differs"):
            perf_history.verify_deadlines(data, observations)

    def test_new_client_does_not_share_a_fixture_identity(self):
        with self.assertRaisesRegex(ValueError, "fixture"):
            perf_bisect.classify(measurement(0, 1), dict(measurement(1, 2), fixture_sha256="new"),
                                 "full", 5, .01)
