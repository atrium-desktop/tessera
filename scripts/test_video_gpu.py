"""Contracts for the external video observer. No GPU or running session required."""

import json
import runpy
from pathlib import Path
import tempfile
import unittest
from unittest.mock import patch

import video_gpu as gpu


def info(device, render):
    return (f"drm-pdev: {device}\ndrm-client-id: 8\ndrm-engine-render: {render} ns\n"
            "drm-engine-video: 10 ns\ndrm-engine-capacity-video: 2\n")


def row(stamp, frames, render, video):
    return dict(mono_ns=stamp, compositor={"card/1": dict(render=render)},
                player={"card/2": dict(video=video)},
                frame=dict(compositor_pid=40, total_frames=frames, budget_miss_frames=2,
                           path_counts_total={"composited": frames}, target_px_window=1000,
                           damage_px_window=100, repaint_px_window=200))


class VideoObserverTests(unittest.TestCase):
    def test_per_device_dedup_including_inherited_fds(self):
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory)
            for pid in (1, 2):
                folder = root / str(pid) / "fdinfo"
                folder.mkdir(parents=True)
                (folder / "5").write_text(info("0000:00:02.0", 10))
            (folder / "6").write_text(info("0000:01:00.0", 15))
            with patch.object(gpu, "Path", return_value=root):
                data = gpu.clients([1, 2, 3])  # PID 3 has already exited.
        self.assertEqual(data, {"0000:00:02.0/8": {"render": 10, "video": 10},
                                "0000:01:00.0/8": {"render": 15, "video": 10}})

    def test_missing_identity_or_units(self):
        for text in ("drm-engine-render: 20 ns", info("", 10),
                     "drm-pdev: a\ndrm-client-id: 1\ndrm-engine-render: 20 ms"):
            self.assertIsNone(gpu.drm_client(text))

    def test_missing_reset_or_replaced_client_is_not_idle(self):
        before = {"gpu/1": dict(video=40)}
        for after in ({}, {"gpu/1": dict(video=2)}, {"gpu/2": dict(video=80)},
                      {"gpu/1": dict(render=30)}):
            self.assertIsNone(gpu.engine_delta(before, after))
        self.assertEqual(gpu.engine_delta(before, before), {"video": 0})
        self.assertIsNone(gpu.engine_delta({}, {}))

    def test_elapsed_weighted_rates_and_phase_deltas(self):
        summary = gpu.summarize([row(10, 40, 0, 100), row(20, 60, 10, 100),
                                 row(110, 350, 20, 130)])
        self.assertEqual(summary["compositor"]["engine_pct"], {"render": 20})
        self.assertEqual(summary["player"]["engine_pct"], {"video": 30})
        self.assertEqual(summary["paths"], {"composited": 310})
        self.assertEqual(summary["budget_misses"], 0)
        self.assertEqual((summary["damage_pct"], summary["repaint_pct"]), (10, 20))

    def test_paused_or_plane_only_window_has_no_area_estimate(self):
        a, b = row(1, 400, 10, 20), row(10, 400, 10, 20)
        self.assertNotIn("damage_pct", gpu.summarize([a, b]))
        b["frame"].update(total_frames=800, target_px_window=0)
        self.assertNotIn("repaint_pct", gpu.summarize([a, b]))

    def test_live_and_replayed_trials_reject_stalled_or_reset_counters(self):
        start, end = row(1, 40, 1, 1), row(10, 40, 2, 2)
        stalled = gpu.summarize([start, end])
        gpu.validate_phase("idle", stalled)
        with self.assertRaisesRegex(ValueError, "no published frames"):
            gpu.validate_phase("covered", stalled)
        with self.assertRaisesRegex(ValueError, "incomplete"):
            gpu.summarize([start])
        for change in (dict(total_frames=1), dict(compositor_pid=42), dict(budget_miss_frames=0),
                       dict(path_counts_total={"composited": 0})):
            with self.subTest(change=change), self.assertRaisesRegex(ValueError, "counters reset"):
                gpu.summarize([start, dict(end, frame=end["frame"] | change), row(20, 70, 3, 3)])

    def test_capture_checks_identity_and_never_overwrites(self):
        with tempfile.TemporaryDirectory() as directory:
            path = Path(directory) / "trial.jsonl"
            with patch("subprocess.check_output", return_value=json.dumps(row(1, 10, 0, 0))):
                with self.assertRaisesRegex(ValueError, "unexpected IPC"):
                    gpu.capture("test", [1], path, 1, expected_pid=50)
            path.write_text("previous")
            with self.assertRaises(FileExistsError):
                gpu.capture("test", [1], path, 1)
            self.assertEqual(path.read_text(), "previous")

    def test_controls_reject_wrong_foreground_and_playback(self):
        check = runpy.run_path(str(Path(__file__).with_name("run-video-gpu.py")))["check_phase"]
        video = dict(id=1, title="paused", minimized=False, state=dict(fullscreen=False),
                     position=dict(x=0, y=0), size=dict(w=1280, h=720))
        terminal = dict(id=2, minimized=False, state=dict(activated=True),
                        position=dict(x=29, y=26), size=dict(w=1206, h=645))
        check([video, terminal], 1, 2, "idle", "paused", 1280, 720)
        for change in (dict(minimized=True), dict(state=dict(activated=False)),
                       dict(position=dict(x=500, y=500))):
            with self.assertRaises(RuntimeError):
                check([video, terminal | change], 1, 2, "counter", "paused", 1280, 720)
        with self.assertRaises(RuntimeError):
            check([video, terminal], 1, 2, "covered", "playing", 1280, 720)
        # A late configure restored the old floating size in real captures.
        video["size"] = dict(w=1050, h=700)
        with self.assertRaisesRegex(RuntimeError, "player bounds"):
            check([video, terminal], 1, 2, "idle", "paused", 1280, 720)

    def test_delayed_gpu_records_keep_surface_scope_across_targets(self):
        records = list(gpu.recorded_frames([
            "TRACE tessera.damage.assess: metric=damage.visibility assessment=5 id=1 "
            "generation=3 submitted_area=100 visible_area=20",
            "TRACE tessera.damage.assess: metric=damage.visibility assessment=6 id=1 "
            "generation=4 submitted_area=100 visible_area=30",
            "TRACE tessera::gpu_frame: frame=8 assessment=5 stage=desktop",
            "TRACE tessera::gpu_frame: frame=8 target=A assessment=5 slot=0 image_index=3 stage=recorded",
            "TRACE tessera::gpu_frame: frame=9 target=B assessment=5 slot=1 image_index=1 stage=recorded",
        ]))
        self.assertEqual(len(records), 2)
        self.assertEqual(records[0]["image_index"], "3")
        self.assertEqual([r["visibility"][0]["visible_area"] for r in records], [20, 20])


class VtTrialTests(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        cls.vt = runpy.run_path(str(Path(__file__).with_name("run-video-gpu-vt.py")))

    def test_only_idle_local_getty_on_the_same_seat(self):
        import os
        source = dict(User=str(os.getuid()), Class="user", Remote="no", LockedHint="no",
                      Seat="seat0", Active="yes", Type="wayland", VTNr="1", TTY="tty1")
        spare = source | dict(Active="no", Type="tty", IdleHint="yes", VTNr="2", TTY="tty2")
        validate = self.vt["validate"]
        validate(source, spare)
        for change in (dict(User="another"), dict(Remote="yes"), dict(Type="wayland"),
                       dict(Active="yes"), dict(LockedHint="yes"), dict(Seat="seat1"),
                       dict(IdleHint="no"), dict(TTY="pts/2"), dict(VTNr="3")):
            with self.subTest(change=change), self.assertRaises(ValueError):
                validate(source, spare | change)

    def test_restore_respects_manual_switch(self):
        restore = self.vt["restore"]
        for current in ("desktop", "spare", "third"):
            calls = []
            with patch.dict(restore.__globals__, session=lambda _: {"Seat": "seat0"},
                            active=lambda _: current, login=lambda *args: calls.append(args)):
                restore("desktop", "spare")
            self.assertEqual(calls, [("activate", "desktop")] if current == "spare" else [])

    def test_pairs_alternate_and_reject_unmatched_capture(self):
        from types import SimpleNamespace
        with tempfile.TemporaryDirectory() as directory:
            output = Path(directory)
            args = SimpleNamespace(root="current", compare="old")
            runs = list(self.vt["trials"](args))
            self.assertEqual([name for name, _ in runs], ["A1", "B1", "B2", "A2", "A3", "B3"])
            for name, build in runs:
                folder = output / name
                folder.mkdir()
                meta = dict(sha256=build, clip_sha256="clip", chrome_build="browser",
                            display=dict(connector="eDP", geometry={}), trace=False,
                            fullscreen_settle_seconds=7)
                (folder / "metadata.json").write_text(json.dumps(meta))
                phases = {}
                for phase in ("fullscreen", "covered", "idle", "counter", "scroll", "exposed"):
                    phases[phase] = dict(before=[], after=[])
                    rows = [row(1, 0, 0, 0), row(101, 0 if phase == "idle" else 320, 20, 5)]
                    (folder / f"{phase}.jsonl").write_text("\n".join(map(json.dumps, rows)))
                (folder / "results.json").write_text(json.dumps(phases))
            summary = self.vt["compare"](output)
            self.assertEqual(summary["A"]["phases"]["covered"]["median_render_pct"], 20)
            self.assertNotIn("repaint_pct", summary["B"]["phases"]["idle"])
            for change in ({"backend": "nested"}, {"library_sha256": {"lib": "changed"}},
                           {"config_sha256": "different"}):
                (folder / "metadata.json").write_text(json.dumps(meta | change))
                with self.assertRaisesRegex(ValueError, "inconsistent build or setup"):
                    self.vt["compare"](output)
            meta["clip_sha256"] = "different"
            (folder / "metadata.json").write_text(json.dumps(meta))
            with self.assertRaisesRegex(ValueError, "inconsistent build or setup"):
                self.vt["compare"](output)

    def test_vt_number_is_resolved_once_before_switch_and_pinned_for_cleanup(self):
        import os
        import sys
        main = self.vt["main"]
        uid = os.getuid()
        source = dict(Id="c2", User=str(uid), Class="user", Remote="no", LockedHint="no",
                      Seat="seat0", Active="yes", Type="wayland", VTNr="1", TTY="tty1")
        target = source | dict(Id="c5", Type="tty", Active="no", IdleHint="yes", VTNr="2", TTY="tty2")
        calls = []

        def login(*args):
            calls.append(args)
            if args[0] == "list-sessions":
                return json.dumps([dict(session="c5", uid=uid, tty="tty2")])
            if args[0] == "show-session":
                info = {"c2": source, "c5": target}[args[1]]
                return "\n".join(f"{k}={v}" for k, v in info.items())
            if args[0] == "show-seat":
                return "c5" if ("activate", "c5") in calls else "c2"
            self.assertEqual(args, ("activate", "c5"))

        with tempfile.TemporaryDirectory() as directory, patch.dict(main.__globals__, login=login):
            root = Path(directory)
            binary = root / "target/release-fast/tessera"
            binary.parent.mkdir(parents=True)
            binary.touch(mode=0o700)
            argv = ["run-video-gpu-vt.py", "--vt", "2", "--clip", str(binary),
                    "--config", str(binary), "--root", str(root), str(root / "result")]
            with patch.object(sys, "argv", argv), patch("subprocess.run") as launch:
                main()
            service = list(map(str, launch.call_args.args[0]))
            self.assertTrue(any(v.startswith("ExecStopPost=") and v.endswith("restore c2 c5")
                                for v in service))
            self.assertNotIn(("activate", "c5"), calls)
            child = service[service.index("--sessions") - 1:]
            with patch.object(sys, "argv", child), patch("subprocess.run") as run, patch("time.sleep"):
                main()
            self.assertEqual(calls.count(("list-sessions", "--json=short")), 1)
            self.assertEqual(calls.count(("activate", "c5")), 1)
            self.assertEqual(run.call_args.kwargs["env"]["TESSERA_DEV_LOGIND_SESSION"], "c5")

    def test_shm_pairs_preserve_frame_data_without_gpu_telemetry(self):
        from video_workloads import PatternScene
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory)
            for name in ("A1", "B1", "A2", "B2", "A3", "B3"):
                folder = root / name
                folder.mkdir()
                meta = dict(sha256=name[0], workload="shm", fixture_sha256="test",
                            display=dict(connector="nested", geometry={}),
                            trace=False, fullscreen_settle_seconds=1)
                (folder / "metadata.json").write_text(json.dumps(meta))
                data = {}
                for phase in PatternScene.phases:
                    data[phase] = dict(before=[], after=[])
                    rows = [row(1, 0, 0, 0), row(101, 0 if phase == "idle" else 320, 0, 0)]
                    for sample in rows:
                        sample.update(compositor={}, player=None)
                    (folder / f"{phase}.jsonl").write_text("\n".join(map(json.dumps, rows)))
                (folder / "results.json").write_text(json.dumps(data))
            group = gpu.compare(root)["A"]["phases"]["marker"]
            self.assertEqual(group["frames"], [320, 320, 320])
            self.assertEqual(group["damage_pct"], [10, 10, 10])
            self.assertNotIn("render_pct", group)
            self.assertNotIn("video_pct", group)
