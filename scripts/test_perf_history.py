"""Exercise archived measurements with disposable SQLite and Git fixtures."""

from contextlib import redirect_stdout
import io
import json
from pathlib import Path
import runpy
import sqlite3
import subprocess
import tempfile
import unittest
from unittest.mock import patch

import perf_history as history
from perf_view import render


class HistoryTests(unittest.TestCase):
    def setUp(self):
        work = tempfile.TemporaryDirectory()
        self.addCleanup(work.cleanup)
        self.root = Path(work.name)
        self.db = self.root / "db"

    def archive(self, start, ms=1, **options):
        path = self.root / str(start)
        path.mkdir()
        report = dict(schema=1, started_at=start, workload="covered-video-v1", status="passed",
                      backend="offscreen", suite="performance", machine="a" * 64, dirty=True,
                      revision="a" * 40, optics="local",
                      trials=[dict(full=ms, covered=0.5, pixels=[10, 5])] * 5)
        report.update(options)
        (path / "report.json").write_text(json.dumps(report))
        return path

    def test_duplicate_import_and_atomic_rollback(self):
        one, two = [history.read(self.archive(i)) for i in (1, 2)]
        self.assertEqual(history.store(self.db, [one, one]), [one])
        with self.assertRaisesRegex(ValueError, "conflicting"):
            history.store(self.db, [two, dict(one, status="failed")])
        self.assertEqual(history.store(self.db, []), [one])

    def test_unrelated_database_is_untouched(self):
        db = sqlite3.connect(self.db)
        db.execute("CREATE TABLE other(id INTEGER)")
        db.close()
        with self.assertRaisesRegex(ValueError, "incompatible"):
            history.store(self.db, [])

    def test_first_alert_filters_hosts_failed_runs_and_incomplete_trials(self):
        baseline = history.read(self.archive(1))
        records = [history.read(self.archive(2, 2, machine="b" * 64)),
                   history.read(self.archive(3, 3, status="failed")), history.read(self.archive(4)),
                   history.read(self.archive(5, 2)), history.read(self.archive(6, 1))]
        result = history.analyze(records, baseline, 10)
        self.assertEqual(result["compared"], 3)
        self.assertEqual(result["cutoff"], 0.05 / 6)
        finding, = result["findings"]
        self.assertEqual(finding["first_flagged"], records[3]["id"])
        self.assertEqual(finding["previous"], records[2]["id"])
        self.assertIsNone(finding["git"])
        with self.assertRaisesRegex(ValueError, "no later"):
            history.analyze(records[:2], baseline, 10)

    def test_alert_exit_and_escaped_dashboard(self):
        base = self.archive(1, revision="<script>evil</script>")
        slow = self.archive(2, 1.5)
        out = self.root / "report.html"
        with redirect_stdout(io.StringIO()), self.assertRaises(SystemExit) as error:
            history.main(["--db", str(self.db), "--baseline", str(base), "--max-regression-pct", "5",
                          "--html", str(out), str(base), str(slow)])
        self.assertEqual(error.exception.code, 1)
        self.assertNotIn("<script>", out.read_text())
        self.assertIn("first_flagged", out.read_text())
        with self.assertRaises(FileExistsError):
            history.main(["--db", str(self.db), "--html", str(out)])

    def test_csv_and_report_must_agree(self):
        path = self.archive(1)
        (path / "offscreen.csv").write_text("scope,pixels_per_frame,ms_per_frame\n"
            "full,10,2\ncovered,5,1\ncovered,5,1\nfull,10,2\n")
        with self.assertRaisesRegex(ValueError, "differ"):
            history.read(path)

    def test_trace_join_is_by_pulse_and_preserves_late_present(self):
        path = self.archive(1, suite="window-pacing", backend="private", timing=True,
                            inject_delay=False, workload="virtual-120-v2", status="failed")
        data = dict(changed_slots=239, scheduled_slots=240, refresh_hz=120, observer_max_lateness_us=14,
                    p99_slots=1, p999_slots=2, max_gap_slots=2, interval_budget_met=True,
                    unobserved_slots=[], injected_12ms_at_frame_120=False,
                    repeated_slots=[dict(slot=1, visible_frame=0, previous_sample_ns=100,
                                         deadline_ns=5000, sample_ns=5100)])
        (path / "pacing.json").write_text(json.dumps(data))
        (path / "optics.trace").write_text("main time_ns=1500 pulse=9 request feedback=7\n"
            "presenter time_ns=2000 pulse=8 present result=0\n"
            "presenter time_ns=7800 pulse=9 present present_ns=6000 result=0\n")
        row = history.read(path)
        repeat, = row["pacing"]["repeats"]
        self.assertEqual(repeat["present_return_offset_us"], 2)
        self.assertEqual(repeat["stage_us"]["present"], 6)
        self.assertIn("239 / 240", render([row], {}))

    def test_git_interval_only_for_verified_clean_history(self):
        def git(*cmd):
            return subprocess.check_output(["git", "-c", "user.name=probe", "-c", "user.email=test@example.org",
                                            "-c", "commit.gpgsign=false", *cmd], cwd=self.root, text=True).strip()
        git("init", "-q")
        builds = []
        for value in range(3):
            (self.root / "file").write_text(str(value))
            git("add", "file")
            git("commit", "-qm", str(value))
            builds.append(dict(history.source(self.root), optics="locked"))
        first, middle, last = builds
        self.assertEqual(history.candidates(first, last, self.root),
                         dict(count=2, next_revision=middle["revision"]))
        self.assertIsNone(history.candidates(last, first, self.root))
        (self.root / "untracked").write_text("local")
        dirty = dict(history.source(self.root), optics="locked")
        self.assertNotEqual(dirty["changes_sha256"], last["changes_sha256"])
        self.assertIsNone(history.candidates(first, dirty, self.root))

    def test_batch_keeps_failure_even_when_next_run_passes(self):
        plan = runpy.run_path(str(Path(__file__).with_name("run-tests.py")))
        out = self.root / "batch"
        args = plan["options"](["--suite", "window-pacing", "--timing", "--repeat", "2",
                                "--output", str(out)])

        def run(trial):
            trial.output.mkdir()
            (trial.output / "pacing.json").touch()
            if trial.output.name == "run-01":
                trial.report["status"] = "failed"
                raise subprocess.CalledProcessError(100, "cargo")
            trial.report["status"] = "passed"

        batch = plan["timing_batch"]
        with patch.dict(batch.__globals__, run=run), self.assertRaisesRegex(ValueError, "1 of 2"):
            batch(args)
        self.assertEqual(json.loads((out / "batch.json").read_text())["failed"], 1)
