#!/usr/bin/env python3
"""Compare paired DRM runs in an already provisioned, disposable Tessera session."""

import argparse
import base64
from contextlib import contextmanager
import fcntl
import hashlib
import json
import os
from pathlib import Path
import runpy
import signal
from statistics import median
import socket
import struct
import subprocess
import tempfile
import time
import zlib

from lib import build
from window_pace_trace import fields, messages


check_reference = runpy.run_path(str(Path(__file__).with_name("analyze-window-pace.py")))["check_reference"]
FRAMES = 10_001
IDLE_NS = 5_000_000_000
# 15-second leases, 64 observations/session. Leave headroom for the warm-up.
DELAY_MS = 300
TRIALS = ("base1", "load1", "idle", "idle-load", "base2", "load2", "base3", "load3")
FORMAT = "tessera-computer-use-v2"


def require(condition, message):
    if not condition:
        raise ValueError(message)


@contextmanager
def child(command, **options):
    with subprocess.Popen(command, **options) as process:
        try:
            yield process
        finally:
            if process.poll() is None:
                process.kill()


def call(bridge, number, tool):
    request = dict(jsonrpc="2.0", id=number, method="tools/call", params=dict(
        name="interaction_domain_" + tool, arguments={}, _meta={
            "io.modelcontextprotocol/protocolVersion": "2026-07-28",
            "io.modelcontextprotocol/clientCapabilities": {}}))
    signal.alarm(15)
    try:
        bridge.stdin.write(json.dumps(request).encode() + b"\n")
        bridge.stdin.flush()
        if tool == "capture":
            require(bridge.stdout.peek(1), "bridge closed before capture")
            time.sleep(DELAY_MS / 1000)
        line = bridge.stdout.readline(48 * 1024 * 1024)
        require(line.endswith(b"\n"), f"missing or oversized {tool} reply")
        reply = json.loads(line)
        require(reply.get("jsonrpc") == "2.0" and reply.get("id") == number and "error" not in reply
                and reply.get("result", {}).get("isError") is False,
                f"{tool} failed (check pairing, quota and session grants)")
        result = reply["result"]
        if tool == "capture":
            inline_image(result)
        return result["structuredContent"]
    finally:
        signal.alarm(0)


def peer_pid(path):
    with socket.socket(socket.AF_UNIX, socket.SOCK_STREAM) as client:
        client.settimeout(2)
        client.connect(os.fspath(path))
        credentials = client.getsockopt(socket.SOL_SOCKET, socket.SO_PEERCRED, struct.calcsize("iII"))
        pid, uid, _ = struct.unpack("iII", credentials)
        require(uid == os.getuid(), "test compositor must run under the current user")
        return pid


def trial(args, name, capture):
    time.sleep(2)  # let mapping and teardown animations settle
    start = time.monotonic_ns()
    captures = []
    if name.startswith("idle"):
        if name == "idle":
            time.sleep(IDLE_NS / 1e9)
        else:
            while time.monotonic_ns() < start + IDLE_NS:
                captures.append(capture())
    else:
        deadline = start + 10**9 * (10 + 2 * FRAMES * 1000 / args.refresh_mhz)
        with (args.directory / f"{name}.jsonl").open("xb") as out, child(
            [args.bin_dir / "tessera-window-pace", "--frames", str(FRAMES)], stdout=out
        ) as pace:
            while pace.poll() is None:
                require(time.monotonic_ns() < deadline, f"{name} timed out")
                if name.startswith("load"):
                    captures.append(capture())
                else:
                    time.sleep(0.05)
            require(pace.returncode == 0, f"{name} failed")
    return dict(start=start, end=time.monotonic_ns(), captures=captures)


def inline_image(result):
    images = [part for part in result["content"] if part["type"] == "image"]
    require(len(images) == 1 and images[0]["mimeType"] == "image/png", "missing inline PNG")
    meta = result["structuredContent"]
    png = base64.b64decode(images[0]["data"], validate=True)
    require(meta["image_attached"] is True and len(png) == meta["image_bytes"]
            and png.startswith(b"\x89PNG\r\n\x1a\n\x00\x00\x00\rIHDR")
            and png.endswith(b"\x00\x00\x00\x00IEND\xaeB\x60\x82")
            and struct.unpack(">II", png[16:24]) == (meta["width"], meta["height"]),
            "inconsistent PNG payload")
    # Check all chunk boundaries and checksums without expanding the raster.
    data = memoryview(png)
    pos = 8
    pixels = False
    while pos + 12 <= len(data):
        size = int.from_bytes(data[pos:pos + 4], "big")
        end = pos + size + 12
        require(end <= len(data) and zlib.crc32(data[pos + 4:end - 4]) == int.from_bytes(data[end - 4:end], "big"),
                "corrupt PNG chunk")
        kind = data[pos + 4:pos + 8]
        pixels |= kind == b"IDAT" and size > 0
        pos = end
        if kind == b"IEND":
            break
    require(pixels and pos == len(data) and kind == b"IEND", "incomplete PNG")


def delegated_scene(status):
    require(status["managed"] is True and status["interaction_domain"]["state"] == "active",
            "need an active managed test domain")
    domain = status["interaction_domain"]["id"]
    groups = status["interaction_groups"]
    require(len(groups) == 1 and groups[0]["control_interaction_domain"] == domain
            and len(groups[0]["windows"]) == 1, "delegate just one test toplevel")
    return domain, groups[0]["windows"][0]


def scene_key(image, scene):
    domain, window = scene
    require(image["interaction_domain_id"] == domain and len(image["windows"]) == 1
            and len(image["placements"]) == 1 and image["placements"][0]["window"] == window,
            "lost the directed scene")
    target = image["windows"][0]
    require(target["id"] == window and target["enabled"] is True and target["visible"] is True
            and target["read_only"] is False, "lost control of the delegated toplevel")
    return (image["compositor_lifetime"], image["width"], image["height"],
            image["scale_milli"], image["placements"][0])


def check_instance():
    require(os.environ.get("TESSERA_MCP_INSTANCE_ID")
            and Path(os.environ.get("TESSERA_MCP_SOCKET", "")).is_absolute()
            and Path(os.environ["TESSERA_MCP_SOCKET"]).is_socket(),
            "specify the test TESSERA_MCP_SOCKET and TESSERA_MCP_INSTANCE_ID")


@contextmanager
def bridge_session(binary, trace_path):
    def expired(*_):
        raise TimeoutError("bridge timed out")

    env = dict(os.environ, TESSERA_MCP_TRACE="1", TESSERA_MCP_REVOKE_ON_EXIT="false")
    with trace_path.open("xb") as trace, child(
        [binary, "serve"], env=env, stdin=subprocess.PIPE, stdout=subprocess.PIPE, stderr=trace
    ) as bridge:
        fcntl.fcntl(bridge.stdout, fcntl.F_SETPIPE_SZ, 4096)
        prior = signal.signal(signal.SIGALRM, expired)
        try:
            yield bridge
            bridge.stdin.close()
            require(bridge.wait(timeout=5) == 0, "bridge did not exit cleanly")
        finally:
            signal.signal(signal.SIGALRM, prior)


def probe(binary):
    """Test two real bridge lifetimes without running or claiming a DRM measurement."""
    check_instance()
    previous = None
    with tempfile.TemporaryDirectory() as scratch:
        for index in range(2):
            name = f"probe{index}"
            with bridge_session(binary, Path(scratch) / f"{name}.bridge.jsonl") as bridge:
                start = time.monotonic_ns()
                scene = delegated_scene(call(bridge, 1, "status"))
                sent = time.monotonic_ns()
                key = scene, scene_key(call(bridge, 2, "capture"), scene)
                end = time.monotonic_ns()
                require(previous is None or key == previous, "recovered a different scene")
                previous = key
            record = dict(status=[start, sent], captures=[[sent, end]], end=end)
            events = bridge_trace(Path(scratch), name, {"trials": {name: record}})
            require(events[0]["write_us"] >= 250_000, "capture did not block on slow reader")
    print("Recovered the same controlled window and validated two delayed inline PNG replies.")


def measure(args):
    dest = args.directory
    require(os.environ.get("WAYLAND_DISPLAY") and not os.environ.get("WAYLAND_SOCKET"),
            "specify the test WAYLAND_DISPLAY without WAYLAND_SOCKET")
    check_instance()
    require(args.refresh_mhz > 0 and all(value.strip() for value in
            (args.connector, args.gpu, args.mode, args.scale, args.power)), "invalid hardware metadata")
    wayland = Path(os.environ["XDG_RUNTIME_DIR"]) / os.environ["WAYLAND_DISPLAY"]
    compositor = peer_pid(os.environ["TESSERA_MCP_SOCKET"])
    require(peer_pid(wayland) == compositor and
            Path(f"/proc/{compositor}/exe").samefile(args.bin_dir / "tessera"),
            "both endpoints must belong to the selected compositor binary")
    manifest = dict(format=FORMAT, connector=args.connector, refresh_mhz=args.refresh_mhz,
                    gpu=args.gpu, mode=args.mode, scale=args.scale, power=args.power,
                    kernel=os.uname().release, delay_ms=DELAY_MS, trials={})
    for name in ("tessera", "tessera-mcp", "tessera-window-pace"):
        with (args.bin_dir / name).open("rb") as stream:
            manifest[name] = hashlib.file_digest(stream, "sha256").hexdigest()
    dest.mkdir(mode=0o700)
    # Six 10k-interval trials at 60 Hz exceed the default 15-minute Actor
    # session TTL. Each trial starts a fresh bridge with the same identity.
    expected = None
    raster = None
    for name in TRIALS:
        with bridge_session(args.bin_dir / "tessera-mcp", dest / f"{name}.bridge.jsonl") as bridge:
            status_start = time.monotonic_ns()
            scene = delegated_scene(call(bridge, 1, "status"))
            status_span = [status_start, time.monotonic_ns()]
            require(expected is None or expected == scene, "delegated application changed")
            expected = scene
            number = 1

            def capture():
                nonlocal number, raster
                number += 1
                start = time.monotonic_ns()
                image = call(bridge, number, "capture")
                key = scene_key(image, scene)
                require(raster is None or raster == key, "compositor or capture geometry changed")
                raster = key
                return [start, time.monotonic_ns()]

            if name == "base1":
                manifest["warmup"] = capture()
            record = trial(args, name, capture)
            record["status"] = status_span
        manifest["trials"][name] = record
        (dest / "run.partial.json").write_text(json.dumps(manifest) + "\n")
        print(f'{name} complete, {len(record["captures"])} captures', flush=True)
    for name in ("tessera", "tessera-mcp", "tessera-window-pace"):
        with (args.bin_dir / name).open("rb") as stream:
            require(hashlib.file_digest(stream, "sha256").hexdigest() == manifest[name],
                    f"{name} changed during the run")
    (dest / "run.partial.json").rename(dest / "run.json")


def compare(base, load, refresh):
    def misses(run):
        return sum(gap["interval_ns"] * refresh * 2 > 3 * 10**12 for gap in run["gaps"])

    delta = load["p99_ns"] - base["p99_ns"]
    extra = misses(load) - misses(base)
    return dict(base_p99_ns=base["p99_ns"], loaded_p99_ns=load["p99_ns"], delta_ns=delta,
                base_misses=misses(base), loaded_misses=misses(load), extra_misses=extra,
                passed=delta * refresh * 10 <= 10**12 and extra <= 1)


def pressure(captures, start, end, events, workers, results):
    require(len(captures) == len(events) == len(workers) == len(results) > 0,
            "missing, duplicate or dropped captures")
    last = start
    for (sent, received), event, worker, result in zip(captures, events, workers, results):
        require(last <= sent <= int(worker["time_ns"]) <= int(result["finish_ns"]) <= received <= end
                and sent - last < 10**9 and DELAY_MS * 10**6 <= received - sent <= 10**9,
                "missing sustained capture coverage")
        require(worker["reserved"] == result["ok"] == "true"
                and int(worker["batch_slot"]) == int(result["in_flight"]) == 1,
                "capture refused or unexpected queue pressure")
        require(0 <= int(worker["queue_us"]) <= int(result["elapsed_us"]) <= event["call_us"] + 1,
                "impossible native timings")
        last = received
    require(end - last < 10**9, "capture load ended early")
    write_us = median(event["write_us"] for event in events)
    require(write_us >= 250_000, "no sustained slow-reader pressure")
    return dict(captures=len(events), drops=0, max_in_flight=max(int(r["in_flight"]) for r in results),
                max_queue_us=max(int(w["queue_us"]) for w in workers),
                max_native_us=max(int(r["elapsed_us"]) for r in results),
                max_call_us=max(e["call_us"] for e in events), median_write_us=write_us)


def bridge_trace(dest, name, run):
    trial = run["trials"][name]
    with (dest / f"{name}.bridge.jsonl").open() as stream:
        events = [json.loads(line) for line in stream]
    calls = [trial["status"]]
    if name == "base1":
        calls.append(run["warmup"])
    calls.extend(trial["captures"])
    require(len(calls) == len(events), "unmatched capture requests")
    # Every call within a trial must fit a single bridge clock origin.
    earliest, latest = 0, trial["end"]
    for index, ((sent, received), event) in enumerate(zip(calls, events), 1):
        tool = "interaction_domain_status" if index == 1 else "interaction_domain_capture"
        require(event["format"] == "tessera-mcp-v1" and event["seq"] == index
                and event["tool"] == tool and event["written"] is True and event["outcome"] == "ok"
                and all(type(event[key]) is int and event[key] >= 0
                        for key in ("start_us", "call_us", "write_us")), "bridge error or trace gap")
        if index > 1:
            require(event["attached"] is True and event["image_bytes"] > 0, "missing directed image")
        require(type(sent) is int and type(received) is int and 0 < sent < received, "invalid call interval")
        start = event["start_us"] * 1000
        end = start + (event["call_us"] + event["write_us"]) * 1000
        earliest = max(earliest, sent - start - 1000)
        latest = min(latest, received - end + 1_000_000)
        require(earliest <= latest, "bridge trace does not match trial timestamps")
    return events[2:] if name == "base1" else events[1:]


def verify(dest, logfile):
    run = json.loads((dest / "run.json").read_text())
    trials = run["trials"]
    require(run["format"] == FORMAT and run["delay_ms"] == DELAY_MS and set(trials) == set(TRIALS),
            "wrong workload or incomplete run")
    connector, refresh = run["connector"], run["refresh_mhz"]
    require(type(refresh) is int and refresh > 0 and all(run[key].strip() for key in ("connector", "gpu", "mode", "scale", "power", "kernel")),
            "missing hardware metadata")
    for binary in ("tessera", "tessera-mcp", "tessera-window-pace"):
        require(len(bytes.fromhex(run[binary])) == 32, f"missing {binary} fingerprint")
    reports, loads, idle = {}, {}, {}
    workers, results, flips = [], [], []
    previous = 0
    for name in TRIALS:
        trial = trials[name]
        begin, ready = trial["status"]
        require(previous < begin < ready < trial["start"] < trial["end"], f"overlapping or reused trial {name}")
        previous = trial["end"]
    require(trials["base1"]["status"][1] <= run["warmup"][0] < run["warmup"][1] < trials["base1"]["start"],
            "invalid warmup")
    first, last = trials["base1"]["start"], trials["load3"]["end"]
    with logfile.open() as log:
        for msg in messages(log, "tessera::computer_use"):
            data = fields(msg)
            stamp = int(data.get("time_ns") or data["finish_ns"])
            if first <= stamp <= last:
                require(msg.startswith(("capture_worker ", "capture ")), "interrupted test session")
                (workers if msg.startswith("capture_worker ") else results).append(data)
        log.seek(0)
        for msg in messages(log, "tessera::scanout"):
            data = fields(msg)
            if "flip_time_us" in data and data.get("connector") == connector:
                flips.append((int(data["flip_time_us"]) * 1000, int(data["crtc"]), data["clock"]))
        scanout_stamps = {stamp for stamp, _, _ in flips}
        require(scanout_stamps, "missing scanout trace")
        total = 0
        for name in TRIALS:
            trial = trials[name]
            start, end, captures = trial["start"], trial["end"], trial["captures"]
            events = bridge_trace(dest, name, run)
            if name.startswith("idle"):
                require(end - start >= IDLE_NS, "short idle trial")
                idle[name] = sum(start <= stamp < start + IDLE_NS for stamp, _, _ in flips)
            else:
                log.seek(0)
                with (dest / f"{name}.jsonl").open() as client:
                    physical = check_reference(log, client, connector, refresh)
                require(physical["intervals"] == FRAMES - 1 and physical["stall_at"] is None
                        and start <= physical["first_flip_ns"] < physical["last_flip_ns"] <= end,
                        f"wrong workload or timestamps for {name}")
                require(physical["first_flip_ns"] in scanout_stamps and physical["last_flip_ns"] in scanout_stamps,
                        "scanout trace does not span the reference workload")
                reports[name] = physical
            if "load" in name:
                loads[name] = pressure(captures, start, end, events,
                                       [w for w in workers if start <= int(w["time_ns"]) <= end],
                                       [r for r in results if start <= int(r["finish_ns"]) <= end])
                total += len(captures)
            else:
                require(not captures, "unexpected baseline load")
    require(len(workers) == len(results) == total,
            "unmatched work or baseline contamination")
    crtc = reports["base1"]["crtc"]
    require(all(report["crtc"] == crtc for report in reports.values())
            and all(c == crtc and clock == "monotonic" for stamp, c, clock in flips if first <= stamp <= last),
            "changed CRTC or clock")
    require(idle["idle"] == 0, "idle control was not quiescent")
    pairs = [compare(reports[f"base{i}"], reports[f"load{i}"], refresh) for i in range(1, 4)]
    return dict(connector=connector, crtc=crtc, refresh_mhz=refresh, intervals=FRAMES - 1,
                hardware={key: run[key] for key in ("gpu", "mode", "scale", "power", "kernel")},
                pairs=pairs, pressure=loads, idle_flips=idle,
                passed=all(pair["passed"] for pair in pairs) and idle["idle-load"] == 0)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    modes = parser.add_subparsers(dest="mode_name", required=True)
    smoke = modes.add_parser("probe", help="exercise recovery and delayed reads on a disposable delegated app")
    smoke.add_argument("--bridge", type=Path, help="override the session bridge binary")
    record = modes.add_parser("measure", help="use an already delegated test app in a dedicated DRM session")
    record.add_argument("directory", type=Path)
    record.add_argument("--bin-dir", type=Path, help="override the session binary directory")
    record.add_argument("--refresh-mhz", required=True, type=int)
    for flag in ("connector", "gpu", "mode", "scale", "power"):
        record.add_argument("--" + flag, required=True)
    check = modes.add_parser("verify", help="check completed trials against the full compositor log")
    check.add_argument("directory", type=Path)
    check.add_argument("logfile", type=Path)
    args = parser.parse_args()
    try:
        if args.mode_name == "probe":
            probe(args.bridge or build.session_dir(None, no_build=True) / "tessera-mcp")
        elif args.mode_name == "measure":
            args.bin_dir = args.bin_dir or build.session_dir(None, no_build=True)
            measure(args)
        else:
            report = verify(args.directory, args.logfile)
            print(json.dumps(report, indent=2))
            if not report["passed"]:
                raise SystemExit(1)
    except (ValueError, KeyError, TypeError, AttributeError, IndexError, OSError, subprocess.SubprocessError) as error:
        parser.error(str(error))


if __name__ == "__main__":
    main()
