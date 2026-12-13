"""Regression tests for the Wayland, client and physical frame timing join."""

from io import StringIO
import gzip
import re
import shutil
import sys
import json
import os
from pathlib import Path
import runpy
import subprocess
import tempfile
import unittest
from unittest.mock import patch


analyzer = runpy.run_path(str(Path(__file__).with_name("analyze-window-pace.py")))
join = analyzer["join"]
active_vt = runpy.run_path(str(Path(__file__).with_name("run-reference-window-pace.py")))["active_vt"]

hardware_check = runpy.run_path(str(Path(__file__).with_name("check-window-pace.py")))
gate = hardware_check["check"]


def measured_series(stamps, *, end=1_000_000_000, omitted=None, missing_tail=False, retained=False,
                    extra_scanout=(), refresh_mhz=100_000, kernel_sequences=None, **check_options):
    live = ["# optics Wayland pacing v1 presentation_clock_id=1\n"]
    kernel = []
    for ordinal, stamp in enumerate(stamps, 1):
        live.append(f"main time_ns={stamp} pulse={ordinal} request feedback=9 ordinal={2 * ordinal - 1}\n")
        if not retained:
            live.append(f"presenter time_ns={stamp} pulse={ordinal} present result=0 ordinal={ordinal}\n")
        if ordinal != omitted:
            live.append(f"main time_ns={stamp} pulse=0 presented feedback=9 "
                        f"seconds={stamp // 10**9} nanoseconds={stamp % 10**9} "
                        f"sequence={ordinal} ordinal={2 * ordinal}\n")
        seq = ordinal if kernel_sequences is None else kernel_sequences[ordinal - 1]
        kernel.extend((
            f'TRACE tessera::scanout: feedback=9 sequence={ordinal} feedback_ns={stamp} '
            f'frame={ordinal} output=Some("eDP-1")\n',
            f"TRACE tessera::scanout: crtc=3 flip_sequence={seq} flip_time_us={stamp // 1000} "
            f"frame={ordinal}\n",
        ))
    kernel.extend(extra_scanout)
    count = 2 * len(stamps) + int(missing_tail)
    final = [f"# main live_samples={count} live_dropped=0\n",
             f"# presenter live_samples={0 if retained else len(stamps)} live_dropped=0\n"]
    return gate(iter(live), iter(final), iter(kernel), 0, end, refresh_mhz, "eDP-1", 1, **check_options)


class HardwareGate(unittest.TestCase):
    def test_shell_spans_intersect_physical_gaps_per_process_and_stage(self):
        gaps = [dict(start_ns=20, end_ns=30), dict(start_ns=10, end_ns=20)]
        message = "pid=3 stage=panel_submit start_ns=12 end_ns=24"
        records = [
            json.dumps(dict(level="TRACE", target="tessera::shell_frame", message=message)),
            "TRACE tessera::shell_frame: pid=3 stage=panel_submit start_ns=24 end_ns=26",
            "TRACE tessera::shell_frame: pid=5 stage=catalog_upload start_ns=5 end_ns=15",
            "TRACE tessera::shell_frame: pid=3 stage=panel_present start_ns=30 end_ns=34",
            "TRACE tessera::shell_frame: pid=3 stage=panel_present start_ns=16 end_ns=16",
            "WARN another: TRACE tessera::shell_frame: " + message,
        ]
        count = hardware_check["describe_shell_gaps"](records, gaps)
        self.assertEqual(count, 5)
        self.assertEqual(gaps[0]["shell_overlap"],
                         {"3": {"panel_submit": dict(calls=2, overlap_ns=6, max_call_ns=12)}})
        self.assertEqual(gaps[1]["shell_overlap"], {
            "3": {"panel_submit": dict(calls=1, overlap_ns=8, max_call_ns=12)},
            "5": {"catalog_upload": dict(calls=1, overlap_ns=5, max_call_ns=10)},
        })
        with self.assertRaisesRegex(ValueError, "invalid shell stage interval"):
            hardware_check["describe_shell_gaps"](
                ["TRACE tessera::shell_frame: pid=3 stage=panel_submit start_ns=30 end_ns=12"], gaps)

    def test_interleaved_json_identifies_the_damaged_line(self):
        log = 'unrelated\n{"target":"tessera::scanout","message":"crtc=1 {"level":"TRACE"}\n'
        with self.assertRaisesRegex(ValueError, "invalid compositor JSON on line 2"):
            list(hardware_check["trace_messages"](StringIO(log), "tessera::scanout"))
        with self.assertRaisesRegex(ValueError, "invalid compositor JSON on line 2"):
            list(join(StringIO(log.replace("tessera::scanout", "tessera::app_frame")), 1))

    def test_default_gap_details_scale_with_refresh_without_changing_the_gate(self):
        stamps = [0, 16_665_000, *range(25_000_000, 1_000_000_000, 8_333_000)]
        measured = measured_series(stamps, refresh_mhz=120_000)
        self.assertEqual(measured["explain_above_ns"], 12_500_000)
        self.assertEqual([g["interval_ns"] for g in measured["longest_gaps"]], [16_665_000])
        override = measured_series(stamps, refresh_mhz=120_000, explain_ns=50_000_000)
        self.assertEqual(override["longest_gaps"], [])
        self.assertEqual(override["passed"], measured["passed"])
        self.assertEqual(override["errors"], measured["errors"])
        self.assertEqual(measured_series(stamps, refresh_mhz=60_000)["longest_gaps"], [])

    def test_gap_explanation_keeps_bufferless_grant_and_host_record_time(self):
        gaps = [dict(start_ns=10, end_ns=30)]
        trace = StringIO("main time_ns=15 pulse=2 decision action=paint pending=1 "
                         "host_animation=1 bufferless=1\n"
                         "presenter time_ns=25 pulse=3 present result=0 record_ns=12 host_record_ns=123\n"
                         "presenter time_ns=26 pulse=4 present result=0 record_ns=50\n"
                         "presenter time_ns=31 pulse=5 present result=0 host_record_ns=3000\n")
        hardware_check["describe_gaps"](trace, gaps)
        self.assertEqual(gaps[0]["decisions"], {"paint pending host_animation bufferless": 1})
        self.assertEqual((gaps[0]["max_host_record_ns"], gaps[0]["max_record_ns"]), (123, 50))

    def test_continuous_phase_exposes_a_burst_hidden_by_whole_run_quantiles(self):
        second = 1_000_000_000
        end = 8 * second
        stamps = [tick * 10_000_000 for tick in range(800) if tick not in (1, 3, 5, 7)]
        whole = measured_series(stamps, end=end)
        phases = [("initial-motion", 0, second), ("steady-motion", second, end)]
        checked = measured_series(stamps, end=end, continuous_phases=phases)

        self.assertTrue(whole["passed"])
        self.assertEqual(whole["window_scanout"], checked["window_scanout"])
        self.assertFalse(checked["passed"])
        self.assertEqual(checked["errors"], ["continuous phase 'initial-motion' window_scanout "
                                             "p99_ns exceeds its refresh-period budget"])
        first = checked["continuous_phases"]["initial-motion"]
        self.assertEqual((first["start_ns"], first["end_ns"]), (0, second))
        self.assertEqual(first["window_scanout"]["above_1_5_periods"], 4)
        self.assertEqual(first["window_scanout"]["intervals"], 95)
        steady = checked["continuous_phases"]["steady-motion"]["window_scanout"]
        self.assertEqual((steady["intervals"], steady["above_1_5_periods"]), (699, 0))
        self.assertTrue(measured_series(stamps, end=end, continuous_phases=phases[1:])["passed"])

    def test_phase_requires_physical_new_buffers_within_its_bounds(self):
        stamps = range(0, 1_000_000_000, 10_000_000)
        for retained, end in ((False, 10_000_000), (True, 1_000_000_000)):
            with self.subTest(retained=retained):
                checked = measured_series(stamps, retained=retained, continuous_phases=[("motion", 0, end)])
                self.assertFalse(checked["passed"])
                self.assertIsNone(checked["continuous_phases"]["motion"]["window_scanout"])
                self.assertIn("continuous phase 'motion' window_scanout has insufficient observations",
                              checked["errors"])

    def test_invalid_phase_definitions_are_rejected(self):
        for phases in ([("motion", -1, 1)], [("motion", 0, 1_000_000_001)], [("motion", 1, 1)],
                       [("", 0, 1)], [("motion", 0, 1), ("motion", 1, 2)]):
            with self.subTest(phases=phases), self.assertRaisesRegex(ValueError, "continuous phase"):
                measured_series([0, 10_000_000], continuous_phases=phases)

    def test_miss_count_covers_the_whole_window_and_excludes_an_exact_threshold(self):
        stamps = [0, 15_000_000, *range(35_000_000, 276_000_000, 20_000_000)]
        stamps.extend(range(285_000_000, 1_000_000_000, 10_000_000))
        summary = measured_series(stamps, explain_ns=15_000_000)
        full = measured_series(stamps, explain_ns=15_000_000, all_gaps=True)
        for name in ("feedback", "new_buffer_feedback", "window_scanout"):
            self.assertEqual(summary[name]["above_1_5_periods"], 13)
            self.assertEqual(summary[name], full[name])
        self.assertEqual(len(summary["longest_gaps"]), 10)
        self.assertEqual([row["to_frame"] for row in full["longest_gaps"]], list(range(3, 16)))
        self.assertEqual(summary["errors"], full["errors"])

    def test_gap_uses_its_own_crtc_and_counts_other_feedback_on_that_output(self):
        stamps = [0, 80_000_000, *range(90_000_000, 1_000_000_000, 10_000_000)]
        result = measured_series(stamps, extra_scanout=[
            'TRACE tessera::scanout: feedback=13 sequence=2 feedback_ns=80000000 frame=2 output=Some("eDP-1") surface=4 shell_panel=true\n',
            'TRACE tessera::scanout: feedback=13 sequence=2 feedback_ns=80000000 frame=2 output=Some("HDMI-1") surface=4 shell_panel=true\n',
            'TRACE tessera::scanout: gap frame=2 crtc=3 flip_sequence=2 vblanks=8 commit_mono_us=Some(3000) render_ready_mono_us=None render_ready_status=ioctl_error(25)\n',
            'TRACE tessera::scanout: gap frame=2 crtc=4 flip_sequence=31 vblanks=4 commit_mono_us=None render_ready_mono_us=Some(4000)\n',
            'TRACE tessera::scanout: gap frame=2 crtc=3 flip_sequence=31 vblanks=4 commit_mono_us=None render_ready_mono_us=Some(5000)\n',
        ])
        [gap] = result["longest_gaps"]
        self.assertEqual(gap["output_feedbacks"], 2)
        self.assertNotIn("shell_panel_feedbacks", gap)  # the legacy feedback had no role
        self.assertEqual(gap["output_flip_gap"], dict(vblanks=8, flip_sequence=2,
                         commit_mono_us=3000, render_ready_mono_us=None, render_ready_status="ioctl_error(25)"))

    def test_complete_on_time_series(self):
        result = measured_series(range(0, 1_000_000_000, 10_000_000))
        self.assertTrue(result["passed"])
        self.assertEqual(result["window_scanout"]["intervals"], 99)
        self.assertEqual(result["callback_timeouts"], 0)

    def test_gap_distinguishes_unrecorded_and_unknown_fence(self):
        stamps = [0, 80_000_000, *range(90_000_000, 1_000_000_000, 10_000_000)]
        prefix = 'TRACE tessera::scanout: gap frame=2 crtc=3 flip_sequence=2 vblanks=8'
        for suffix, expected, stamp in (('', 'not_recorded', None),
                                        (' render_ready_mono_us=None', 'unavailable', None),
                                        (' render_ready_mono_us=Some(12000)', 'signaled', 12000)):
            with self.subTest(expected=expected):
                result = measured_series(stamps, extra_scanout=[prefix + suffix + '\n'])
                [gap] = result['longest_gaps']
                detail = gap['output_flip_gap']
                self.assertEqual(detail['render_ready_status'], expected)
                self.assertEqual(detail.get('render_ready_mono_us'), stamp)

    def test_window_gap_keeps_fence_when_another_surface_updated_the_output(self):
        stamps = [0, 20_000_000, *range(30_000_000, 1_000_000_000, 10_000_000)]
        result = measured_series(stamps, kernel_sequences=[t // 10_000_000 for t in stamps], extra_scanout=[
            'TRACE tessera::scanout: crtc=3 flip_sequence=1 flip_time_us=10000 frame=101\n',
            'TRACE tessera::scanout: crtc=3 flip_sequence=2 flip_time_us=20000 frame=2 '
            'interval_us=Some(10000) commit_mono_us=Some(16000) render_ready_mono_us=Some(17700) '
            'render_ready_status=signaled\n',
        ])
        [gap] = result['longest_gaps']
        self.assertEqual(gap['interval_ns'], 20_000_000)
        self.assertNotIn('output_flip_gap', gap)
        self.assertEqual(gap['output_flip'], dict(flip_sequence=2, commit_mono_us=16000,
                         render_ready_mono_us=17700, render_ready_status='signaled'))

    def test_trailing_stall_and_truncated_capture_cannot_pass(self):
        points = range(0, 900_000_000, 10_000_000)
        result = measured_series(points, missing_tail=True)
        self.assertFalse(result["passed"])
        self.assertEqual(result["window_scanout"]["p999_ns"], 10_000_000)
        self.assertEqual(result["window_scanout"]["end_gap_ns"], 110_000_000)
        self.assertTrue(any("last sample" in msg for msg in result["errors"]))

    def test_feedback_on_retained_pixels_does_not_count_as_a_window_update(self):
        result = measured_series(range(0, 1_000_000_000, 10_000_000), retained=True)
        self.assertEqual(result["retained_feedback"], 100)
        self.assertEqual(result["feedback"]["intervals"], 99)
        self.assertIsNone(result["window_scanout"])
        self.assertFalse(result["passed"])

    def test_missing_datagram_and_budget_failure_are_independent(self):
        result = measured_series(range(0, 1_000_000_000, 20_000_000), omitted=6)
        self.assertEqual(result["client_missing_events"]["main"], 1)
        self.assertTrue(any("p99_ns" in msg for msg in result["errors"]))
        self.assertFalse(result["passed"])

def app(stamp, detail, window=7, surface=3):
    return (f'TRACE tessera::app_frame: mono_ns={stamp} window={window} '
            f'app="example app" surface={surface} generation=1 event={detail}\n')


def flip(frame, stamp, crtc=2):
    return (f'TRACE tessera::gpu_frame: frame={frame} crtc={crtc} flip_sequence=14 '
            f'flip_time_us={stamp} interval_us=Some(8333) render_ready_mono_us=None '
            f'commit_mono_us=Some(12000)\n')


def feedback(fb, seq, frame):
    return f'feedback feedback={fb} sequence={seq} output=Some("DP-1") frame={frame}'


class SpareVt(unittest.TestCase):
    def test_busy_vt_is_never_activated(self):
        with patch.dict(active_vt.__wrapped__.__globals__, active_session=lambda: "1"), \
                patch.dict(os.environ, TESSERA_DEV_LOGIND_SESSION=""), \
                patch.dict(active_vt.__wrapped__.__globals__, loginctl=lambda *args: "no"), \
                self.assertRaisesRegex(RuntimeError, "busy VT"):
            with active_vt("2", "tty2", None):
                self.fail("unexpected activation")

    def test_service_cannot_reactivate_after_foreground_switch(self):
        with patch.dict(os.environ, TESSERA_DEV_LOGIND_SESSION="2"), \
                patch.dict(active_vt.__wrapped__.__globals__, active_session=lambda: "3",
                           loginctl=lambda *args: self.fail("unexpected activation")), \
                self.assertRaisesRegex(RuntimeError, "no longer active"):
            with active_vt("2", "tty2", None):
                self.fail("unexpected capture")

    def test_restore_after_failure_and_respect_a_foreground_switch(self):
        for switched in (False, True):
            with self.subTest(switched=switched), tempfile.TemporaryDirectory() as folder:
                tty, report = (Path(folder) / name for name in ("active", "seat.json"))
                tty.write_text("tty1")
                def activate(op, session, *args):
                    if op == "show-session":
                        return "yes"
                    self.assertEqual(op, "activate")
                    tty.write_text("tty" + session)
                with patch.dict(active_vt.__wrapped__.__globals__, {
                    "ACTIVE_TTY": tty, "active_session": lambda: tty.read_text()[-1],
                    "loginctl": activate,
                }):
                    with self.assertRaisesRegex(RuntimeError, "capture interrupted"):
                        with active_vt("2", "tty2", report):
                            self.assertEqual(tty.read_text(), "tty2")
                            if switched:
                                activate("activate", "3")
                            raise RuntimeError("capture interrupted")
                self.assertEqual(json.loads(report.read_text())["tty"], "tty3" if switched else "tty1")


class ReferenceWindowPace(unittest.TestCase):
    campaign = Path(__file__).resolve().parents[1] / "tests/fixtures/window-pace-campaign"

    def test_physical_workload_and_incomplete_campaigns_via_the_public_runner(self):
        def replay(directory, code):
            result = subprocess.run([sys.executable, "-B", str(Path(__file__).with_name("run-reference-window-pace.py")),
                                     "--replay", str(directory)], capture_output=True, text=True)
            self.assertEqual(result.returncode, code, result.stderr or result.stdout)
            return json.loads(result.stdout)

        good = replay(self.campaign, 0)
        self.assertTrue(all(r["expectation_met"] for r in good["runs"].values()))
        self.assertTrue(good["runs"]["wallpaper-change"]["reload_observed"])
        [control] = good["runs"]["stall"]["gaps"]
        self.assertTrue(control["injection_covers_missed_slots"])
        self.assertEqual((control["repaint_rects"], control["repaint_bbox_px"]), ("1", "19200"))
        self.assertGreater(good["runs"]["normal-1"]["shell_stage_records"], 0)
        self.assertGreater(good["runs"]["stall"]["shell_stage_records"], 0)
        with gzip.open(self.campaign / "compositor.log.gz", "rt") as log:
            cold_rows = list(join(log, good["runs"]["normal-1"]["window"]))
        self.assertTrue(any(
            int(row["repaint_rects"]) > 1 and int(row["repaint_bbox_px"]) > int(row["repaint_px"])
            for row in cold_rows if "repaint_rects" in row
        ))
        failed = replay(self.campaign.with_name("window-pace-submit-gap"), 1)
        self.assertEqual(failed["regressions"], ["normal-1"])
        [gap] = failed["runs"]["normal-1"]["gaps"]
        self.assertEqual((gap["serial"], gap["slots"]), (13, 2))
        offsets = gap["from_previous_flip_us"]
        self.assertLess(offsets["client_commit"], 0)
        self.assertLess(offsets["record_start"], offsets["submit_return"])
        self.assertLess(offsets["kms_commit"], offsets["render_ready"])
        with tempfile.TemporaryDirectory() as temp:
            work = Path(temp) / "capture"
            shutil.copytree(self.campaign, work)
            manifest = json.loads((work / "run.json").read_text())
            (work / "run.json").write_text(json.dumps(manifest | {"frames": manifest["frames"] + 2}))
            self.assertTrue(any("requested workload" in e for e in replay(work, 2)["errors"]))
            (work / "run.json").write_text(json.dumps(manifest))
            snapshot = json.loads((work / "frame-stats.json").read_text())
            output = snapshot["frame"]["output_flips"][0]
            original_gap = output["last_vblank_gap"]
            self.assertIsNotNone(original_gap)
            output["last_vblank_gap"] = None
            (work / "frame-stats.json").write_text(json.dumps(snapshot))
            self.assertTrue(any("frame-stats" in e for e in replay(work, 2)["errors"]))
            output["last_vblank_gap"] = original_gap
            snapshot["frame"]["output_flips"][0]["flip_mono_us"] += 1
            (work / "frame-stats.json").write_text(json.dumps(snapshot))
            self.assertTrue(any("frame-stats" in e for e in replay(work, 2)["errors"]))
            snapshot["frame"]["output_flips"][0]["flip_mono_us"] -= 1
            (work / "frame-stats.json").write_text(json.dumps(snapshot))
            raw_log = gzip.decompress((work / "compositor.log.gz").read_bytes()).decode()
            without_shell_spans = "\n".join(
                line for line in raw_log.splitlines()
                if not ("tessera::shell_frame" in line and "start_ns=" in line)
            ) + "\n"
            (work / "compositor.log.gz").write_bytes(gzip.compress(without_shell_spans.encode()))
            self.assertTrue(any("shell stage spans" in e for e in replay(work, 2)["errors"]))
            (work / "launches.json").unlink()
            self.assertEqual(replay(work, 2)["status"], "incomplete")


    def test_window_identity_and_evidence_loss_on_a_real_capture(self):
        with gzip.open(self.campaign / "normal-1.jsonl.gz", "rt") as f:
            samples = [json.loads(line) for line in f]
        with gzip.open(self.campaign / "compositor.log.gz", "rt") as f:
            records = f.read()
        def check(log=records, client=samples):
            return analyzer["check_reference"](StringIO(log), StringIO("\n".join(map(json.dumps, client))),
                                               "eDP-1", 120_000)
        baseline = check()
        rows = [row for row in join(StringIO(records), baseline["window"]) if row.get("flip_sequence") is not None]
        frame = rows[-1]["frame"]
        def is_last_flip(line):
            return "flip_time_us=" in line and re.search(rf"\bframe={frame}\b", line)
        # Remove both detailed and lightweight copies of the last physical event.
        without_final = "".join(line for line in records.splitlines(keepends=True) if not is_last_flip(line))
        invalid = [
            (records, samples[:-1], "incomplete"),
            (records, [samples[0] | {"completed": 0}, *samples[1:]], "outstanding"),
            (records, [*samples[:-1], samples[-1] | {"feedback_ns": None}], "discarded"),
            (records, [*samples[:-1], samples[-1] | {"serial": 1}], "out-of-order"),
            (records, [samples[0] | {"stall_at": 2}, *samples[1:]], "declared delay"),
            (records.replace("event=callback count=1 visible=true", "event=withheld", 1), samples, "callbacks"),
            (without_final, samples, "kernel flip"),
            (records.replace("connector=eDP-1", "connector=HDMI-A-1"), samples, "kernel flip"),
            (records.replace("clock=monotonic", "clock=unverified"), samples, "clock"),
            (records.replace("event=commit attachment=buffer", "event=commit attachment=unchanged"),
             samples, "buffer commit"),
            (records.replace("generation=1 event=feedback", "generation=0 event=feedback"),
             samples, "generation"),
        ]
        for log, client, error in invalid:
            with self.subTest(error=error), self.assertRaisesRegex(ValueError, error):
                check(log, client)
        # The other CRTC may share the output-frame ID or even the same numeric
        # CRTC ID on a different card. It cannot satisfy this window's feedback.
        other = "".join(line.replace("connector=eDP-1", "connector=HDMI-A-1")
                        for line in records.splitlines(keepends=True) if "flip_time_us=" in line)
        self.assertTrue(check(records + other)["passed"])
        offset = (2**32 - 1) - rows[0]["flip_sequence"]
        wrapped = re.sub(r"flip_sequence=(\d+)", lambda m: f"flip_sequence={(int(m[1]) + offset) % 2**32}", records)
        self.assertEqual(check(wrapped)["missed_slots"], 0)


class WindowPace(unittest.TestCase):
    def test_light_scanout_supplies_flips_and_only_the_matching_fence(self):
        log = [
            app(10, feedback(1, 1, 51)), app(20, feedback(2, 2, 52)),
            app(30, feedback(3, 3, 53)), app(40, feedback(4, 4, 54)),
            'TRACE tessera::scanout: crtc=2 flip_sequence=40 flip_time_us=8000 frame=0\n',
            'TRACE tessera::scanout: crtc=2 flip_sequence=41 flip_time_us=12000 frame=51 interval_us=Some(4000)\n',
            'TRACE tessera::scanout: gap frame=52 crtc=2 flip_sequence=43 vblanks=2 '
            'commit_mono_us=Some(13123) render_ready_mono_us=Some(21111)\n',
            'TRACE tessera::scanout: crtc=2 flip_sequence=43 flip_time_us=24000 frame=52\n',
            'TRACE tessera::scanout: gap frame=52 crtc=3 flip_sequence=43 vblanks=2 '
            'commit_mono_us=Some(999) render_ready_mono_us=None\n',
            'TRACE tessera::scanout: gap frame=52 crtc=2 flip_sequence=42 vblanks=2 '
            'commit_mono_us=Some(888) render_ready_mono_us=None\n',
            'TRACE tessera::scanout: crtc=3 flip_sequence=9 flip_time_us=40000 frame=53\n',
            'TRACE tessera::scanout: gap frame=53 crtc=3 flip_sequence=9 vblanks=3 '
            'commit_mono_us=Some(31000) render_ready_mono_us=None render_ready_status=no_fence\n',
            'TRACE tessera::scanout: gap frame=54 crtc=2 flip_sequence=47 vblanks=4 '
            'commit_mono_us=Some(48000) render_ready_mono_us=Some(50000)\n',
        ]
        a, b, c, unpaired = join(StringIO(''.join(log)), 7)
        self.assertEqual((a['flip_time_us'], a['output_interval_us'], a['render_ready_status']),
                         (12000, 4000, 'not_recorded'))
        self.assertEqual((b['output_vblanks'], b['commit_mono_us'], b['render_ready_mono_us'],
                          b['render_ready_status'], b['surface_flip_interval_us']),
                         (2, 13123, 21111, 'signaled', 12000))
        self.assertEqual(c['render_ready_status'], 'no_fence')
        self.assertIsNone(c['render_ready_mono_us'])
        self.assertIsNone(c['output_interval_us'])  # Older light traces have no per-CRTC interval.
        self.assertNotIn('surface_flip_interval_us', c)
        self.assertNotIn('flip_time_us', unpaired)
        self.assertNotIn('render_ready_mono_us', unpaired)

    def test_detailed_and_light_reports_share_a_flip_only_if_its_identity_matches(self):
        light = 'TRACE tessera::scanout: crtc=2 flip_sequence=14 flip_time_us=20000 frame=25\n'
        gpu = flip(25, 20000)
        for records in ([gpu, light], [light, gpu]):
            [row] = join(StringIO(''.join([app(15, feedback(2, 1, 25)), *records])), 7)
            self.assertEqual((row['flip_time_us'], row['commit_mono_us'], row['output_interval_us'],
                              row['render_ready_status']), (20000, 12000, 8333, 'unavailable'))
        for mismatch in (('crtc=2', 'crtc=3'), ('sequence=14', 'sequence=15'),
                         ('time_us=20000', 'time_us=20001')):
            [row] = join(StringIO(app(15, feedback(2, 1, 25)) + gpu + light.replace(*mismatch)), 7)
            self.assertEqual(row['flip_status'], 'ambiguous')
            self.assertNotIn('flip_time_us', row)
        conflicting = light.rstrip() + ' interval_us=Some(9000)\n'
        with self.assertRaisesRegex(ValueError, 'conflicting interval_us'):
            list(join(StringIO(app(15, feedback(2, 1, 25)) + gpu + conflicting), 7))

    def test_window_trace_supplies_readiness_on_a_normal_flip_without_gpu_queries(self):
        message = ('TRACE tessera::scanout: crtc=2 flip_sequence=14 flip_time_us=20000 frame=25 '
                   'interval_us=Some(8333) commit_mono_us=Some(13300) render_ready_mono_us=Some(17111) '
                   'render_ready_status=signaled\n')
        [row] = join(StringIO(app(15, feedback(2, 1, 25)) + message), 7)
        self.assertEqual((row['flip_status'], row['render_ready_status'], row['render_ready_mono_us']),
                         ('observed', 'signaled', 17111))
        self.assertNotIn('output_vblanks', row)
        self.assertNotIn('gpu_ms', row)

    def test_cpu_stages_and_damage_belong_to_the_same_assessment(self):
        log = StringIO("".join([
            "TRACE tessera::cpu_frame: assessment=4 assessed=full primary=full pending=none forced=true\n",
            "TRACE tessera::cpu_frame: frame=25 assessment=4 queries_us=7 draw_us=100 draw_desktop_us=80 draw_chrome_us=15 draw_overlays_us=5 end_us=9000\n",
            "TRACE tessera::cpu_frame: frame=25 assessment=4 input_damage=full target_damage=full repaint=full backdrop=true\n",
            app(55, feedback(5, 2, 25)), flip(25, 20000),
            "TRACE tessera::cpu_frame: assessment=5 assessed=area pending=area forced=false\n",
            "TRACE tessera::cpu_frame: frame=26 assessment=7 draw_us=45\n",
            app(60, feedback(6, 3, 26)), flip(26, 36666),
        ]))
        first, second = join(log, 7)
        self.assertEqual((first["damage_causes"], first["target_damage"], first["cpu_end_us"]),
                         ("forced", "full", 9000))
        self.assertEqual([first["cpu_draw_" + key + "_us"] for key in ("desktop", "chrome", "overlays")],
                         [80, 15, 5])
        self.assertEqual(second["cpu_draw_us"], 45)
        self.assertNotIn("damage_causes", second)

    def test_wire_ids_are_scoped_to_the_window_surface_and_request_lifetime(self):
        log = StringIO("".join([
            app(50, "commit attachment=buffer feedback_ids=[4, 5]"),
            app(51, "commit attachment=buffer feedback_ids=[4]", window=8),
            app(52, "commit attachment=unchanged feedback_ids=[6]", surface=12),
            app(53, "promote held_ns=3 acquire_ready=false feedback_ids=[4, 5]"),
            app(54, "discard feedback=4"),
            app(55, feedback(5, 4294967296, 25)),
            app(56, "commit attachment=buffer feedback_ids=[4]"),
            app(57, feedback(4, 4294967297, 26)),
            app(57, feedback(6, 4294967297, 26), surface=12),
            app(57, feedback(4, 4294967297, 26), window=8),
            flip(25, 20000), flip(26, 36666),
            "TRACE tessera::gpu_frame: frame=25 submit_return_mono_us=9012 frame_submit_cpu_us=137\n",
            "TRACE tessera::gpu_frame: target=DP-1 frame=25 slot=0 image_index=2 assessment=11 damage_px=96 "
            "repaint_px=196 repaint_rects=2 repaint_bbox_px=2400 stage=recorded gpu_ms=1.234 record_start_mono_us=7111\n",
        ]))
        # The presenter ring is dumped after the main ring, including older events.
        optics = StringIO(
            "# optics Wayland pacing v1 presentation_clock_id=1\n# main overwritten=0\n"
            "main time_ns=51 pulse=0 presented feedback=4 seconds=0 nanoseconds=42 sequence=27\n"
            "main time_ns=54 pulse=0 discarded feedback=4\n"
            "main time_ns=65 pulse=0 presented feedback=4 seconds=0 nanoseconds=57 sequence=4294967297\n"
            "# presenter overwritten=0\n"
            "presenter time_ns=30 pulse=2 request feedback=4\n"
            "presenter time_ns=52 pulse=3 request feedback=4\n"
            "presenter time_ns=55 pulse=4 request feedback=4\n"
            "presenter time_ns=58 pulse=4 present acquire_ns=5 record_ns=1 submit_ns=2 present_ns=3 result=0\n"
        )
        discard, old, new, child = join(log, 7, optics)
        self.assertEqual((discard["outcome"], discard["promote_ns"]), ("discard", 53))
        self.assertNotIn("flip_time_us", discard)
        self.assertEqual((old["gpu_ms"], old["acquire_ready"]), ("1.234", "false"))
        self.assertEqual((old["slot"], old["image_index"], old["assessment"]), ("0", "2", "11"))
        self.assertEqual((old["repaint_rects"], old["repaint_bbox_px"]), ("2", "2400"))
        self.assertEqual((old["submit_return_mono_us"], old["frame_submit_cpu_us"]), (9012, 137))
        self.assertNotIn("pulse", old)
        self.assertEqual((old["acquire_hold_ns"], old["record_to_submit_us"]), (3, 1764))
        self.assertEqual((new["surface_commit_ns"], new["pulse"], new["client_cpu_ns"]), (56, 4, 11))
        self.assertEqual(tuple(new[f"client_{stage}_ns"] for stage in ("acquire", "record", "submit", "present")),
                         (5, 1, 2, 3))
        self.assertNotIn("client_host_record_ns", new)  # Older v1 traces omit this span.
        self.assertNotIn("record_to_submit_us", new)
        self.assertNotIn("acquire_hold_ns", new)
        self.assertEqual((new["surface_flip_interval_us"], new["output_interval_us"]), (16666, 8333))
        self.assertIsNone(new["render_ready_mono_us"])
        self.assertEqual(child["attachment"], "unchanged")
        self.assertNotIn("surface_flip_interval_us", child)

    def test_host_record_time_follows_the_successful_present_attempt(self):
        def attempt(stamp, result, host_ns):
            return (f"presenter time_ns={stamp} pulse=2 present acquire_ns=1 record_ns=2 "
                    f"submit_ns=3 present_ns=4 result={result} host_record_ns={host_ns}\n")

        def row(*attempts):
            trace = StringIO("# optics Wayland pacing v1 presentation_clock_id=1\n"
                             "main time_ns=10 pulse=2 request feedback=4\n"
                             "main time_ns=60 pulse=0 presented feedback=4 seconds=0 "
                             "nanoseconds=50 sequence=7\n" + "".join(attempts))
            return next(join(StringIO(app(50, feedback(4, 7, 25))), 7, trace))

        successful = attempt(20, 0, 9000)
        failed = attempt(30, 3, 100)
        for attempts in ((successful,), (successful, failed), (failed, successful)):
            result = row(*attempts)
            self.assertEqual((result["client_present_result"], result["client_host_record_ns"],
                              result["client_cpu_ns"], result["client_present_attempts"]),
                             (0, 9000, 10, len(attempts)))
        self.assertEqual(row(failed)["client_present_result"], 3)
        ambiguous = row(successful, attempt(30, 0, 500))
        self.assertEqual((ambiguous["pulse"], ambiguous["client_present_attempts"]), (2, 2))
        self.assertNotIn("client_host_record_ns", ambiguous)
        self.assertNotIn("client_present_result", ambiguous)

    def test_untraced_frames_missing_flips_output_changes_and_duplicate_feedback(self):
        events = [feedback(1, i, frame) for i, frame in enumerate([10, 10, 11, 12, 0, 13, 14])]
        log = "".join(app(100 + i, event) for i, event in enumerate(events))
        log += flip(10, 20000) + flip(11, 28333, crtc=3) + flip(13, 45000)
        log += flip(14, 53333) + flip(14, 53335, crtc=3)
        rows = list(join(StringIO(log), 7))
        self.assertEqual(len(rows), 7)
        self.assertEqual([row["flip_status"] for row in rows],
                         ["observed", "observed", "observed", "missing", "no_frame", "observed", "ambiguous"])
        self.assertTrue(all("surface_flip_interval_us" not in row for row in rows))
        self.assertNotIn("surface_commit_ns", rows[0])  # Partial log starts at feedback.
        for i in [3, 4, 6]:
            self.assertNotIn("flip_time_us", rows[i])
        self.assertIsNone(rows[4]["frame"])
        self.assertEqual(list(join(StringIO(log), 9)), [])

    def test_client_clock_must_match(self):
        with self.assertRaisesRegex(ValueError, "CLOCK_MONOTONIC"):
            list(join(StringIO(app(10, feedback(3, 1, 10))), 7,
                      StringIO("# optics Wayland pacing v1 presentation_clock_id=0\n")))

    def test_native_json_and_colored_text_match_only_the_log_record_target(self):
        message = app(13, feedback(4, 19, 25)).split(": ", 1)[1]
        log = "\n".join([
            json.dumps(dict(level="TRACE", target="tessera::app_frame", message=message)),
            flip(25, 14000).replace("TRACE", "\x1b[35mTRACE\x1b[0m"),
            'WARN other: ' + app(15, feedback(7, 21, 44)),
        ])
        [row] = join(StringIO(log), 7)
        self.assertEqual((row["feedback"], row["flip_time_us"]), (4, 14000))

    def test_detail_budgets_catch_pre_drop_gpu_cpu_full_repaint_and_spurious_causes(self):
        summarize = analyzer["summarize_frame_telemetry"]
        evaluate = analyzer["evaluate_detail_budgets"]
        clean_rows = [
            dict(
                gpu_ms="1.200",
                cpu_queries_us=10,
                cpu_draw_us=400,
                cpu_end_us=200,
                repaint="area",
                repaint_px="200000",
                repaint_bbox_px="400000",
                output_px="5898240",
                damage_causes="",
            )
            for _ in range(10)
        ]
        telemetry = summarize(clean_rows)
        self.assertEqual(telemetry["gpu_samples"], 10)
        self.assertEqual(telemetry["cpu_samples"], 10)
        self.assertEqual(telemetry["output_px"], 5898240)
        self.assertEqual(evaluate(telemetry, 120_000), [])

        # GPU spike above 75% of 8.333 ms (6.25 ms) fails even with zero missed slots.
        slow_gpu = [*clean_rows[:-1], {**clean_rows[-1], "gpu_ms": "6.800"}]
        self.assertTrue(any("gpu_max_ms" in v for v in evaluate(summarize(slow_gpu), 120_000)))

        # CPU recording spike above 40% of 8.333 ms (3333 us) fails.
        slow_cpu = [*clean_rows[:-1], {**clean_rows[-1], "cpu_end_us": 4000}]
        self.assertTrue(any("cpu_max_us" in v for v in evaluate(summarize(slow_cpu), 120_000)))

        # Unexpected full-output repaint fails normal runs, allowed only when opted in.
        full_row = [*clean_rows[:-1], {**clean_rows[-1], "repaint": "full"}]
        self.assertTrue(any("full-output" in v for v in evaluate(summarize(full_row), 120_000)))
        self.assertEqual(evaluate(summarize(full_row), 120_000, allow_full_repaints=True), [])

        # Partial-damage pixel inflation above 25% of output fails even when repaint stays "area".
        inflated_area = [*clean_rows[:-1], {**clean_rows[-1], "repaint_px": "2000000"}]
        self.assertTrue(any("partial-damage" in v for v in evaluate(summarize(inflated_area), 120_000)))
        self.assertEqual(evaluate(summarize(inflated_area), 120_000, allow_full_repaints=True), [])

        # Spurious chrome_dirty or outputs causes fail even when full repaints are allowed;
        # forced full redraws fail steady-state runs but are allowed on wallpaper-change.
        spurious = [*clean_rows[:-1], {**clean_rows[-1], "damage_causes": "chrome_dirty"}]
        self.assertTrue(
            any("spurious" in v for v in evaluate(summarize(spurious), 120_000, allow_full_repaints=True))
        )
        forced = [*clean_rows[:-1], {**clean_rows[-1], "damage_causes": "forced"}]
        self.assertTrue(any("spurious" in v for v in evaluate(summarize(forced), 120_000)))
        self.assertEqual(evaluate(summarize(forced), 120_000, allow_full_repaints=True), [])

    def test_campaign_replay_fails_as_regression_on_pre_drop_budget_violation(self):
        fixture = Path(__file__).resolve().parents[1] / "tests/fixtures/window-pace-campaign"
        runner = Path(__file__).with_name("run-reference-window-pace.py")
        with tempfile.TemporaryDirectory() as tmp:
            copy = Path(tmp) / "campaign"
            shutil.copytree(fixture, copy)
            log_path = copy / "compositor.log.gz"
            with gzip.open(log_path, "rt") as stream:
                lines = stream.readlines()
            replaced = False
            for idx, line in enumerate(lines):
                if "stage=recorded gpu_ms=" in line and "repaint_px=458528" in line:
                    lines[idx] = re.sub(r"gpu_ms=[0-9.]+", "gpu_ms=7.500", line, count=1)
                    replaced = True
                    break
            self.assertTrue(replaced, "fixture must contain a recorded gpu_frame line to mutate")
            with gzip.open(log_path, "wt") as stream:
                stream.writelines(lines)
            proc = subprocess.run(
                [sys.executable, str(runner), "--replay", str(copy)],
                capture_output=True,
                text=True,
            )
            self.assertEqual(proc.returncode, 1, proc.stderr)
            summary = json.loads(proc.stdout)
            self.assertEqual(summary["status"], "regression")
            self.assertTrue(summary["regressions"])
            self.assertTrue(
                any(
                    any("gpu_max_ms" in v for v in run["budget_violations"])
                    for run in summary["runs"].values()
                )
            )


if __name__ == "__main__":
    unittest.main()
