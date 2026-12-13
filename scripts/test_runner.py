"""Check the test plan without launching a compositor or touching a seat."""

from contextlib import redirect_stderr, redirect_stdout
import io
import json
import os
from pathlib import Path
import runpy
import subprocess
import tempfile
import unittest
from unittest.mock import patch

import benchmark


class RunnerTests(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        cls.plan = runpy.run_path(str(Path(__file__).with_name("run-tests.py")))

    def options(self, *args):
        return self.plan["options"](args)

    def test_default_is_private_even_inside_a_desktop(self):
        main = self.plan["main"]
        calls = []

        def execute(*args):
            self.assertNotIn("WAYLAND_DISPLAY", os.environ)
            self.assertNotIn("DBUS_SESSION_BUS_ADDRESS", os.environ)
            runtime = Path(os.environ["XDG_RUNTIME_DIR"])
            self.assertTrue(runtime.is_dir())
            self.assertEqual(runtime.stat().st_mode & 0o777, 0o700)
            calls.append((args, runtime))

        with patch.dict(os.environ, WAYLAND_DISPLAY="host", DBUS_SESSION_BUS_ADDRESS="host"), \
                patch.dict(main.__globals__, execute=execute), patch("os.chdir"), \
                patch("shutil.which", side_effect=lambda name: name in
                      {"cargo", "cargo-nextest", "pkg-config", "wayland-scanner"}), \
                patch("subprocess.run") as probe, redirect_stdout(io.StringIO()):
            probe.return_value.returncode = 0
            main([])
            self.assertEqual(os.environ["WAYLAND_DISPLAY"], "host")
        self.assertFalse(calls[0][1].exists())
        self.assertIn("unittest", calls[0][0])
        for args, _ in calls[1:]:
            self.assertEqual(args[:3], ("cargo", "nextest", "run"))
            self.assertIn("--locked", args)
        self.assertIn("--no-default-features", calls[-1][0])
        self.assertIn("test(reference_window_pace::)", calls[-1][0])

    def test_rejects_ambiguous_and_live_ci_requests(self):
        for argv in ("--vt 0", "--vt 2 --backend nested", "--suite core --vt 2",
                     "--ci --vt 2", "--ci --suite compatibility", "--backend nested --ci",
                     "--clip video", "--trace", "--compare old", "--suite composition --backend drm",
                     "--suite physical-pacing", "--connector eDP-1", "--max-budget-misses 0",
                     "--suite physical-pacing --vt 2 --connector eDP-1 --refresh-mhz 120000 --ci --output out",
                     "--suite physical-pacing --vt 2 --output out", "--vt 2 --wait-idle 2",
                     "--timing", "--suite window-pacing --timing --ci --output tmp",
                     "--suite compatibility --backend offscreen", "--chrome", "--repeat 2",
                     "--backend nested --repeat 2 --output tmp", "--backend offscreen --output tmp --repeat 0",
                     "--backend offscreen --baseline b --repeat 4 --output tmp",
                     "--backend offscreen --max-regression-pct 2 --output tmp",
                     "--backend offscreen --baseline b --max-regression-pct nan --output tmp"):
            with self.subTest(argv=argv), redirect_stderr(io.StringIO()), self.assertRaises(SystemExit):
                self.options(*argv.split())

    def test_native_suites_keep_driver_search_paths_but_isolate_the_display(self):
        main = self.plan["main"]
        paths = "/opt/vendor/share:/usr/share"

        def verify(args):
            self.assertNotIn("WAYLAND_DISPLAY", os.environ)
            self.assertNotEqual(os.environ["XDG_DATA_HOME"], "/host")
            if args.suite == "core":
                self.assertNotEqual(os.environ["XDG_DATA_DIRS"], paths)
            else:
                self.assertEqual(os.environ["XDG_DATA_DIRS"], paths)

        with patch.dict(os.environ, XDG_DATA_DIRS=paths, XDG_DATA_HOME="/host", WAYLAND_DISPLAY="host"), \
                patch.dict(main.__globals__, preflight=lambda _: None, prepare=lambda *_: {},
                           native_environment=lambda: None, deterministic=verify), patch("os.chdir"), redirect_stdout(io.StringIO()):
            for suite in ("core", "composition", "performance"):
                main(["--suite", suite])
                self.assertEqual(os.environ["WAYLAND_DISPLAY"], "host")
                self.assertEqual(os.environ["XDG_DATA_DIRS"], paths)

    def test_offscreen_suites_select_native_tests_only(self):
        run = self.plan["deterministic"]
        with patch.dict(run.__globals__, execute=lambda *args: calls.append(args)):
            calls = []
            run(self.options("--suite", "composition", "--ci"))
            self.assertIn("test(reference_window_pace::)", calls[0])
            self.assertNotIn("--no-default-features", calls[0])
            self.assertIn("tessera-composite", calls[1])
            self.assertTrue(all("ci" in call for call in calls))
            calls.clear()
            run(self.options("--suite", "performance"))
            self.assertEqual(len(calls), 1)
            self.assertIn("test(measure_covered_video_composition)", calls[0])
            self.assertIn("--run-ignored", calls[0])

    def test_archive_records_failed_measurement_and_refuses_overwrite(self):
        main = self.plan["main"]
        with tempfile.TemporaryDirectory() as tmp, patch.dict(os.environ), redirect_stdout(io.StringIO()), \
                patch.dict(main.__globals__, execute=lambda *args: None, preflight=lambda _: None,
                           prepare=lambda *_: {}, native_environment=lambda: None, ROOT=Path(tmp)), patch("os.chdir"):
            out = Path(tmp) / "measurements"
            args = ["--suite", "performance", "--output", str(out)]
            with self.assertRaisesRegex(ValueError, "missing offscreen measurements"):
                main(args)
            self.assertEqual(json.loads((out / "report.json").read_text())["status"], "failed")
            with self.assertRaises(FileExistsError):
                main(args)

    def test_discovery_and_check_do_not_execute_suites(self):
        main = self.plan["main"]
        with tempfile.TemporaryDirectory() as tmp, patch.dict(os.environ), patch("os.chdir"), \
                patch.dict(main.__globals__, prepare=lambda *_: {}), patch("shutil.which", return_value=True), \
                patch("subprocess.run") as run, redirect_stdout(io.StringIO()) as output:
            main(["--list"])
            run.assert_not_called()
            for suite in self.plan["SUITES"]:
                self.assertIn(suite, output.getvalue())
            main(["--suite", "computer-use", "--check", "--output", str(Path(tmp) / "out")])
            self.assertEqual(list(Path(tmp).iterdir()), [])
            self.assertEqual([c.args[0][-1] for c in run.call_args_list], ["Qt6Widgets", "xkbcommon"])

    def test_computer_use_defaults_to_qt_and_records_failing_step(self):
        run = self.plan["deterministic"]
        calls = []
        with patch.dict(os.environ), patch.dict(run.__globals__, execute=lambda *cmd: calls.append(cmd)):
            run(self.options("--suite", "computer-use"))
            self.assertIn("--qt-only", calls[-1])
            self.assertIn("test(mcp_bridge::)", calls[-2])
            run(self.options("--suite", "computer-use", "--chrome"))
            self.assertNotIn("--qt-only", calls[-1])
        args = self.options("--suite", "window-pacing")
        with patch.dict(os.environ, XDG_CACHE_HOME="/private"), \
                patch("subprocess.run", side_effect=subprocess.CalledProcessError(2, "cargo")), \
                redirect_stdout(io.StringIO()), self.assertRaises(subprocess.CalledProcessError):
            run(args)
        self.assertEqual(args.report["steps"][0]["status"], "failed")

    def test_timing_follows_deterministic_probe_and_uses_private_cache(self):
        run = self.plan["deterministic"]
        calls = []

        def record(*cmd):
            calls.append(cmd)
            if "--run-ignored" in cmd:
                Path(os.environ["TESSERA_PACE_JSON"]).write_text("{}")

        with tempfile.TemporaryDirectory() as tmp, patch.dict(os.environ, XDG_CACHE_HOME=tmp), \
                patch.dict(run.__globals__, execute=record):
            run(self.options("--suite", "window-pacing", "--timing", "--trace", "--output", tmp))
            self.assertNotIn("--run-ignored", calls[0])
            self.assertIn("--run-ignored", calls[1])
            self.assertEqual(os.environ["MESA_SHADER_CACHE_DIR"], tmp)
            self.assertEqual(os.environ["OPTICS_TRACE_PACE_FILE"], str(Path(tmp) / "optics.trace"))

    def test_offscreen_comparison_and_gate(self):
        def sample(*cmd):
            path = Path(os.environ["TESSERA_OFFSCREEN_CSV"])
            path.write_text("scope,pixels_per_frame,ms_per_frame\n"
                            f"full,10,{duration}\ncovered,5,1\ncovered,5,1\nfull,10,{duration}\n")

        main = self.plan["main"]
        with tempfile.TemporaryDirectory() as tmp, patch.dict(os.environ), redirect_stdout(io.StringIO()), \
                patch.dict(main.__globals__, execute=sample, preflight=lambda _: None,
                           prepare=lambda *_: {}, native_environment=lambda: None, ROOT=Path(tmp)), patch("os.chdir"):
            base = Path(tmp) / "base"
            out = Path(tmp) / "current"
            duration = 2
            main(["--backend", "offscreen", "--repeat", "5", "--output", str(base)])
            self.assertEqual(len(list(base.glob("*.csv"))), 5)
            with self.assertRaisesRegex(ValueError, "matching"):
                benchmark.baseline(base, "different")
            duration = 3
            with self.assertRaisesRegex(ValueError, "regression"):
                main(["--backend", "offscreen", "--baseline", str(base), "--output", str(out),
                      "--max-regression-pct", "10"])
            report = json.loads((out / "report.json").read_text())
            self.assertEqual(report["status"], "failed")
            self.assertEqual(report["comparison"]["full"]["change_pct"], 50)
            self.assertFalse(report["comparison"]["covered"]["regression"])

    def test_fingerprint_uses_effective_link_mode_with_and_without_cargo(self):
        with patch.dict(os.environ, {}, clear=True):
            local = benchmark.machine("local")
            os.environ["OPTICS_DYNAMIC"] = "1"
            self.assertEqual(benchmark.machine("local"), local)
            self.assertNotEqual(benchmark.machine("locked"), local)

    def test_rank_sum_and_csv_validation(self):
        self.assertEqual(benchmark.probability([1] * 5, [2] * 5), 1 / 252)
        old = [dict(full=1, covered=0.5, pixels=[10, 5])] * 5
        new = [dict(full=1.1, covered=0.5, pixels=[10, 5])] * 5
        self.assertFalse(benchmark.compare(old, new, 10)["full"]["regression"])
        self.assertEqual(benchmark.probability([1, 2, 3], [1, 2, 3]), 0.7)
        with tempfile.TemporaryDirectory() as tmp:
            path = Path(tmp) / "sample.csv"
            path.write_text("scope,pixels_per_frame,ms_per_frame\n"
                            "full,10,nan\ncovered,5,1\ncovered,5,1\nfull,10,2\n")
            with self.assertRaises(ValueError):
                benchmark.trial(path)

    def test_missing_nextest_is_an_error(self):
        with patch("shutil.which", side_effect=lambda name: name != "cargo-nextest"), \
                self.assertRaisesRegex(ValueError, "cargo-nextest"):
            self.plan["preflight"](self.options())

    def test_vt_check_only_probes_and_never_builds_or_switches(self):
        main = self.plan["main"]
        with patch("shutil.which", return_value=True), patch("subprocess.run") as run, \
                patch("os.chdir"), redirect_stdout(io.StringIO()):
            run.return_value.returncode = 0
            main(["--vt", "2", "--check"])
        commands = [list(map(str, call.args[0])) for call in run.call_args_list]
        self.assertEqual(commands[0][0], "pkg-config")
        self.assertEqual(commands[1][-3:], ["--vt", "2", "--check"])
        self.assertEqual(commands[2][0], "pkg-config")
        self.assertEqual(len(commands), 3)

    def test_capture_pressure_retained_on_failure(self):
        step = self.plan["step"]
        args = self.options("--suite", "core")
        args.report = {}
        def fail():
            raise ValueError("capture failed")
        with patch.dict(step.__globals__, execute=fail, pressure=iter((100, 50100)).__next__), \
                patch("time.monotonic", side_effect=(1, 3)), self.assertRaisesRegex(ValueError, "capture failed"):
            step(args, "capture")
        entry, = args.report["steps"]
        self.assertEqual((entry["status"], entry["cpu_pressure_some_pct"]), ("failed", 2.5))

    def test_setup_failure_preserves_incomplete_batch(self):
        batch = self.plan["timing_batch"]
        def abort(trial):
            trial.output.mkdir()
            trial.report.update(status="failed")
            (trial.output / "report.json").write_text(json.dumps(trial.report))
            raise ValueError("busy")
        with tempfile.TemporaryDirectory() as tmp, patch.dict(batch.__globals__, run=abort):
            args = self.options("--suite", "window-pacing", "--timing", "--repeat", "5",
                                "--output", str(Path(tmp) / "out"))
            with self.assertRaisesRegex(ValueError, "busy"):
                batch(args)
            result = json.loads((args.output / "batch.json").read_text())
            self.assertFalse(result["complete"])
            self.assertEqual((result["planned"], result["failed"], len(result["runs"])), (5, 1, 1))

    def test_physical_timing_requires_an_explicit_seat_and_uses_the_service(self):
        live = self.plan["live"]
        args = self.options("--suite", "physical-pacing", "--vt", "2", "--connector", "eDP-1",
                            "--refresh-mhz", "120000", "--output", "capture", "--trace")
        calls = []
        with patch.dict(os.environ), redirect_stdout(io.StringIO()), \
                patch.dict(live.__globals__, execute=lambda *cmd: calls.append(cmd)):
            live(args)
        self.assertIn("tessera-window-pace", calls[1])
        self.assertIn("--pace-connector", calls[2])
        self.assertIn("120000", calls[2])
        self.assertIn("--trace", calls[2])
        self.assertIn("--vt", calls[2])

    def test_vt_builds_shm_first_and_compatibility_alone_needs_media(self):
        live = self.plan["live"]
        with tempfile.TemporaryDirectory() as tmp, patch.dict(os.environ), redirect_stdout(io.StringIO()), \
                patch.dict(live.__globals__, ROOT=Path(tmp), execute=lambda *args: calls.append(args)):
            (Path(tmp) / "target").mkdir()
            calls = []
            live(self.options("--vt", "2"))
            self.assertIn("--build-only", calls[0])
            self.assertIn("tessera-window-pace", calls[1])
            self.assertIn("--vt", calls[2])
            self.assertNotIn("--config", calls[2])
            self.assertNotIn("--clip", calls[2])
            self.assertEqual(len(calls), 3)
            calls.clear()
            live(self.options("--suite", "compatibility"))
            self.assertEqual(calls[1][0], "ffmpeg")
            self.assertEqual(calls[1][-1], calls[2][calls[2].index("--clip") + 1])
            calls.clear()
            live(self.options("--suite", "compatibility", "--clip", "local.mp4"))
            self.assertEqual(len(calls), 2)
            self.assertIn(Path("local.mp4"), calls[1])


class WaylandToolchainTests(unittest.TestCase):
    def test_invalid_archive_is_never_extracted(self):
        import wayland_toolchain as tools
        with tempfile.TemporaryDirectory() as tmp, patch.dict(os.environ, TESSERA_WAYLAND_ARCHIVES=tmp), \
                patch.object(tools, "run") as run:
            name, version, digest = tools.RELEASES[0]
            (Path(tmp) / f"{name}-{version}.tar.xz").write_bytes(b"invalid archive")
            with self.assertRaisesRegex(ValueError, "SHA-256"):
                tools.archive(Path(tmp), name, version, digest, check=False)
            run.assert_not_called()

    def test_check_never_downloads_or_creates_a_prefix(self):
        import wayland_toolchain as tools
        with tempfile.TemporaryDirectory() as tmp, patch.dict(os.environ, {}, clear=True), \
                patch("shutil.which", return_value=True), patch("subprocess.run") as run, \
                redirect_stderr(io.StringIO()):
            run.return_value.returncode = 1
            self.assertEqual(tools.prepare(Path(tmp), check=True), {})
            self.assertTrue(all(call.args[0][0] == "pkg-config" for call in run.call_args_list))
            self.assertEqual(list(Path(tmp).iterdir()), [])

    def test_offline_does_not_attempt_network(self):
        import wayland_toolchain as tools
        with tempfile.TemporaryDirectory() as tmp, patch.dict(os.environ, {"CARGO_NET_OFFLINE": "true"},
                                                          clear=True), patch.object(tools, "run") as run:
            with self.assertRaisesRegex(ValueError, "TESSERA_WAYLAND_ARCHIVES"):
                tools.archive(Path(tmp), *tools.RELEASES[0], check=False)
            run.assert_not_called()
