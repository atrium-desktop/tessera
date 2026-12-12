"""Recording and verification controls for shared-desktop qualification."""

from contextlib import contextmanager
from io import BufferedReader, BytesIO
import base64
import json
import os
from pathlib import Path
import runpy
import socket
import tempfile
from types import SimpleNamespace
import unittest
from unittest.mock import patch


gate = runpy.run_path(str(Path(__file__).with_name("qualify-computer-use.py")))
verify = gate["verify"]


class Qualification(unittest.TestCase):
    def test_exact_boundaries(self):
        # 100 Hz, 10 ms period. A 15 ms interval is not a miss.
        base = dict(p99_ns=10_000_000, gaps=[])
        load = dict(p99_ns=11_000_000, gaps=[dict(interval_ns=15_000_000), dict(interval_ns=15_000_001)])
        compare = gate["compare"]
        self.assertTrue(compare(base, load, 100_000)["passed"])
        self.assertFalse(compare(base, load | dict(p99_ns=11_000_001), 100_000)["passed"])
        self.assertFalse(compare(base, load | dict(gaps=load["gaps"] * 2), 100_000)["passed"])

    def test_rpc_rejects_errors_and_missing_images_without_retry(self):
        for reply in (dict(id=1, error={}), dict(id=2, result=dict(isError=False)),
                      dict(id=1, result=dict(isError=False, content=[]))):
            with self.subTest(reply=reply):
                reply["jsonrpc"] = "2.0"
                bridge = SimpleNamespace(stdin=BytesIO(), stdout=BufferedReader(BytesIO(json.dumps(reply).encode() + b"\n")))
                with patch("time.sleep"), self.assertRaises(ValueError):
                    gate["call"](bridge, 1, "capture")
                self.assertEqual(len(bridge.stdin.getvalue().splitlines()), 1)

    def test_peer_pid_uses_local_socket_credentials(self):
        path = self.root / "socket"
        with socket.socket(socket.AF_UNIX, socket.SOCK_STREAM) as listener:
            listener.bind(os.fspath(path))
            listener.listen()
            self.assertEqual(gate["peer_pid"](path), os.getpid())

    def test_measure_requires_explicit_session(self):
        with patch.dict(os.environ, clear=True), self.assertRaisesRegex(ValueError, "WAYLAND_DISPLAY"):
            gate["measure"](SimpleNamespace(directory=Path(".")))

    def test_campaign_reopens_bridge_and_requires_clean_final_exit(self):
        args = SimpleNamespace(directory=self.root / "run", bin_dir=self.root, connector="test",
                               refresh_mhz=60_000, gpu="test", mode="test", scale="1", power="test")
        (self.root / "tessera").symlink_to("/proc/self/exe")
        for name in ("tessera-mcp", "tessera-window-pace"):
            (self.root / name).write_bytes(b"fixture")
        endpoint = str(self.root / "ipc")
        environment = dict(XDG_RUNTIME_DIR=str(self.root), WAYLAND_DISPLAY="ipc",
                           TESSERA_MCP_SOCKET=endpoint, TESSERA_MCP_INSTANCE_ID="fixture")
        status = dict(managed=True, interaction_domain=dict(state="active", id=2),
                      interaction_groups=[dict(control_interaction_domain=2, windows=[11])])
        image = dict(interaction_domain_id=2, compositor_lifetime="1", width=1, height=1, scale_milli=1000,
                     placements=[dict(window=11)], windows=[dict(id=11, enabled=True, visible=True, read_only=False)])
        sessions = {}

        @contextmanager
        def session(binary, path):
            self.assertEqual(binary, self.root / "tessera-mcp")
            self.assertNotIn(path.name, sessions)
            sessions[path.name] = []
            yield sessions[path.name]
            if fail and path.name == "load3.bridge.jsonl":
                raise ValueError("unclean exit")

        def call(calls, seq, tool):
            calls.append((seq, tool))
            return status if tool == "status" else image

        def trial(args, name, capture):
            return dict(captures=[capture()] if "load" in name else [])

        measure = gate["measure"]
        with socket.socket(socket.AF_UNIX, socket.SOCK_STREAM) as listener, \
                patch.dict(os.environ, environment, clear=True), patch("builtins.print"), \
                patch.dict(measure.__globals__, bridge_session=session, call=call, trial=trial):
            listener.bind(endpoint)
            listener.listen(8)
            fail = True
            with self.assertRaisesRegex(ValueError, "unclean exit"):
                measure(args)
            self.assertFalse((args.directory / "run.json").exists())
            self.assertNotIn("load3", json.loads((args.directory / "run.partial.json").read_text())["trials"])
            sessions.clear()
            fail = False
            args.directory = self.root / "complete"
            measure(args)
        self.assertFalse((args.directory / "run.partial.json").exists())
        run = json.loads((args.directory / "run.json").read_text())
        self.assertEqual(tuple(run["trials"]), gate["TRIALS"])
        for name in gate["TRIALS"]:
            expected = [(1, "status")]
            if name == "base1" or "load" in name:
                expected.append((2, "capture"))
            self.assertEqual(sessions[f"{name}.bridge.jsonl"], expected)

    def setUp(self):
        directory = tempfile.TemporaryDirectory()
        self.addCleanup(directory.cleanup)
        self.root = Path(directory.name)
        self.log = self.root / "compositor.log"
        self.trials = {}
        self.run = dict(format=gate["FORMAT"], delay_ms=300, warmup=[200_000_000, 550_000_000], connector="eDP-1",
                        gpu="test", mode="1920x1080", scale="1", power="balanced", kernel="test",
                        refresh_mhz=100_000, trials=self.trials)
        for name in ("tessera", "tessera-mcp", "tessera-window-pace"):
            self.run[name] = "ab" * 32
        common = dict(format="tessera-mcp-v1", outcome="ok", written=True, start_us=1, call_us=1, write_us=1)
        image = dict(common, tool="interaction_domain_capture", attached=True, image_bytes=100_000,
                     write_us=300_000, call_us=1000)
        self.traces = {}
        self.records = []
        # Simulate the join boundary. The kernel/client join itself is covered by test_window_pace.
        for index, name in enumerate(gate["TRIALS"], 1):
            start = index * 200_000_000_000
            end = start + (5_000_000_000 if name.startswith("idle") else 101_000_000_000)
            captures = []
            origin = 1 if name == "base1" else start - 2_000_000_000
            self.trials[name] = dict(start=start, end=end, captures=captures,
                                     status=[origin, origin + 1_000_000])
            trace = [dict(common, seq=1, tool="interaction_domain_status")]
            self.traces[name] = trace
            if name == "base1":
                trace.append(dict(image, seq=2, start_us=200_000))
            if "load" in name:
                for stamp in range(start, end, 500_000_000):
                    captures.append([stamp, stamp + 490_000_000])
                    trace.append(dict(image, seq=len(trace) + 1, start_us=(stamp - origin) // 1000))
                    self.records += [
                        f"TRACE tessera::computer_use: capture_worker time_ns={stamp + 1} "
                        "queue_us=2 reserved=true batch_slot=1",
                        f"TRACE tessera::computer_use: capture finish_ns={stamp + 2} "
                        "in_flight=1 ok=true elapsed_us=12",
                    ]
            if not name.startswith("idle"):
                data = dict(crtc=1, intervals=10_000, stall_at=None, first_flip_ns=start + 1000,
                            last_flip_ns=end - 1000, p99_ns=10_000_000, gaps=[])
                for stamp in [data["first_flip_ns"], data["last_flip_ns"]]:
                    self.records.append(f"TRACE tessera::scanout: flip_time_us={stamp // 1000} "
                                        "crtc=1 connector=eDP-1 clock=monotonic")
                (self.root / f"{name}.jsonl").write_text(json.dumps(data))

    def evaluate(self):
        (self.root / "run.json").write_text(json.dumps(self.run))
        for name, events in self.traces.items():
            (self.root / f"{name}.bridge.jsonl").write_text("\n".join(map(json.dumps, events)))
        self.log.write_text("\n".join(self.records))
        with patch.dict(verify.__globals__, check_reference=lambda log, client, *_: json.load(client)):
            return verify(self.root, self.log)

    def test_each_pair_and_idle_wakeups_are_independent_gates(self):
        self.assertTrue(self.evaluate()["passed"])
        stamp = self.trials["idle-load"]["start"] // 1000 + 20
        self.records.append(f"TRACE tessera::scanout: flip_time_us={stamp} crtc=1 connector=eDP-1 clock=monotonic")
        self.assertFalse(self.evaluate()["passed"])
        self.records.pop()
        file = self.root / "load3.jsonl"
        file.write_text(json.dumps(json.loads(file.read_text()) | dict(p99_ns=12_000_000)))
        self.assertFalse(self.evaluate()["passed"])

    def test_interrupted_baseline_or_missing_worker_fails(self):
        self.records.append(f'TRACE tessera::computer_use: interrupt_all time_ns={self.trials["base1"]["start"]}')
        with self.assertRaisesRegex(ValueError, "interrupted"):
            self.evaluate()
        self.records.pop()
        self.records.pop(2)
        with self.assertRaisesRegex(ValueError, "dropped"):
            self.evaluate()

    def test_oversubscription_and_fake_pressure_fail(self):
        self.records[3] = self.records[3].replace("in_flight=1", "in_flight=2")
        with self.assertRaisesRegex(ValueError, "queue pressure"):
            self.evaluate()
        self.records[3] = self.records[3].replace("in_flight=2", "in_flight=1")
        for event in self.traces["load1"]:
            event["write_us"] = 1
        with self.assertRaisesRegex(ValueError, "slow-reader"):
            self.evaluate()

    def test_spliced_trace_or_incomplete_manifest_fails(self):
        self.traces["load3"][-1]["start_us"] += 2_000_000
        with self.assertRaisesRegex(ValueError, "trial timestamps"):
            self.evaluate()
        self.run["tessera-mcp"] = ""
        with self.assertRaisesRegex(ValueError, "fingerprint"):
            self.evaluate()

    def test_non_idle_baseline_and_missing_scanout_are_inconclusive(self):
        stamp = self.trials["idle"]["start"] // 1000 + 1
        self.records.append(f"TRACE tessera::scanout: flip_time_us={stamp} crtc=1 connector=eDP-1 clock=monotonic")
        with self.assertRaisesRegex(ValueError, "quiescent"):
            self.evaluate()
        self.records = [line for line in self.records if "scanout" not in line]
        with self.assertRaisesRegex(ValueError, "missing scanout"):
            self.evaluate()

    def test_replayed_trial_or_trace_gap_fails(self):
        prior = self.trials["load3"]
        self.trials["load3"] = self.trials["load1"]
        with self.assertRaisesRegex(ValueError, "reused"):
            self.evaluate()
        self.trials["load3"] = prior
        self.traces["load1"][3]["seq"] = 1
        with self.assertRaisesRegex(ValueError, "trace gap"):
            self.evaluate()

    def test_image_envelope_matches_the_measured_raster(self):
        data = "iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAQAAAC1HAwCAAAAC0lEQVR42mNk+A8AAQUBAScY42YAAAAASUVORK5CYII="
        image = dict(type="image", mimeType="image/png", data=data)
        meta = dict(image_attached=True, image_bytes=len(base64.b64decode(data)), width=1, height=1)
        result = dict(structuredContent=meta, content=[image])
        gate["inline_image"](result)
        corrupt = bytearray(base64.b64decode(data))
        corrupt[44] ^= 1
        with self.assertRaisesRegex(ValueError, "corrupt PNG"):
            gate["inline_image"](result | dict(content=[image | dict(data=base64.b64encode(corrupt).decode())]))
        for invalid in (dict(width=2), dict(image_bytes=1), dict(image_attached=False)):
            with self.assertRaises(ValueError):
                gate["inline_image"](result | dict(structuredContent=meta | invalid))
        for parts in ([image, image], [image | dict(data="AAAA")], [image | dict(mimeType="text/plain")]):
            with self.assertRaises(ValueError):
                gate["inline_image"](result | dict(content=parts))

    def test_changed_or_read_only_target_fails(self):
        group = dict(control_interaction_domain=2, windows=[11])
        status = dict(interaction_domain=dict(id=2, state="active"), managed=True, interaction_groups=[group])
        scene = gate["delegated_scene"](status)
        self.assertEqual(scene, (2, 11))
        group["windows"].append(12)
        with self.assertRaises(ValueError):
            gate["delegated_scene"](status)
        target = dict(id=11, enabled=True, visible=True, read_only=False)
        image = dict(interaction_domain_id=2, compositor_lifetime="1", width=1, height=1, scale_milli=1000,
                     placements=[dict(window=11)], windows=[target])
        key = gate["scene_key"](image, scene)
        self.assertNotEqual(gate["scene_key"](image | dict(compositor_lifetime="2"), scene), key)
        for invalid in (dict(id=10), dict(read_only=True), dict(enabled=False), dict(visible=False)):
            with self.assertRaises(ValueError):
                gate["scene_key"](image | dict(windows=[target | invalid]), scene)

    def test_native_timing_and_process_continuity_are_required(self):
        self.records[3] = self.records[3].replace("elapsed_us=12", "elapsed_us=1")
        with self.assertRaisesRegex(ValueError, "native timings"):
            self.evaluate()
        self.traces["base1"][1]["attached"] = False
        with self.assertRaisesRegex(ValueError, "directed image"):
            self.evaluate()

    def test_baseline_contamination_and_short_runs_are_rejected(self):
        start = self.trials["base2"]["start"]
        self.records.append(f"TRACE tessera::computer_use: capture finish_ns={start + 100} "
                            "in_flight=1 ok=true elapsed_us=12")
        with self.assertRaisesRegex(ValueError, "baseline contamination"):
            self.evaluate()
        self.records.pop()
        file = self.root / "load1.jsonl"
        file.write_text(json.dumps(json.loads(file.read_text()) | dict(intervals=9999)))
        with self.assertRaisesRegex(ValueError, "wrong workload"):
            self.evaluate()

    def test_partial_campaign_cannot_be_verified(self):
        self.trials.pop("load3")
        with self.assertRaisesRegex(ValueError, "incomplete run"):
            self.evaluate()
