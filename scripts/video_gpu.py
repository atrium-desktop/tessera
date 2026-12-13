#!/usr/bin/env python3
"""Sample one video phase outside the compositor. Only inspect the selected process trees."""

import argparse
import json
from pathlib import Path
from statistics import median
import subprocess
import time

from window_pace_trace import fields, messages


def drm_client(text):
    """Return a device-scoped client and cumulative engine nanoseconds."""
    fields = {}
    engines = {}
    for line in text.splitlines():
        key, _, value = line.partition(":")
        if key in ("drm-pdev", "drm-client-id"):
            fields[key] = value.strip()
        elif key.startswith("drm-engine-"):
            parts = value.split()
            if len(parts) == 2 and parts[1] == "ns" and parts[0].isdecimal():
                engines[key.removeprefix("drm-engine-")] = int(parts[0])
    if fields.get("drm-pdev") and fields.get("drm-client-id", "").isdecimal() and engines:
        return f'{fields["drm-pdev"]}/{fields["drm-client-id"]}', engines
    return None


def clients(pids):
    counters = {}
    for pid in pids:
        try:
            files = list((Path("/proc") / str(pid) / "fdinfo").iterdir())
        except (FileNotFoundError, ProcessLookupError):
            # A short-lived browser helper exited after tree discovery.
            # Any lost DRM client invalidates the interval in engine_delta.
            continue
        for fd in files:
            try:
                client = drm_client(fd.read_text(errors="replace"))
            except (FileNotFoundError, ProcessLookupError):  # An fd closed between enumeration and read.
                continue
            if client:
                key, engines = client
                counters.setdefault(key, engines)
    return counters


def process_tree(roots):
    """Include GPU helpers even if the browser creates them after startup."""
    children = {}
    starts = {}
    for entry in Path("/proc").iterdir():
        if not entry.name.isdecimal():
            continue
        try:
            stat = (entry / "stat").read_bytes().rsplit(b") ", 1)[1].split()
        except (FileNotFoundError, ProcessLookupError, PermissionError):
            continue
        pid = int(entry.name)
        starts[pid] = int(stat[19])
        children.setdefault(int(stat[1]), []).append(pid)
    tree = set()
    pending = list(roots)
    while pending:
        pid = pending.pop()
        if pid not in tree:
            tree.add(pid)
            pending.extend(children.get(pid, ()))
    if not tree <= starts.keys():
        raise ValueError("player root missing or inaccessible")
    return {pid: starts[pid] for pid in sorted(tree)}


def engine_delta(before, after):
    # A new GPU client can have a large lifetime counter. Missing data is
    # distinct from zero work. Never subtract totals across client turnover.
    if not before or before.keys() != after.keys():
        return None
    delta = {}
    for client, engines in after.items():
        prev = before[client]
        if engines.keys() != prev.keys():
            return None
        for name, value in engines.items():
            diff = value - prev[name]
            if diff < 0:
                return None
            delta[name] = delta.get(name, 0) + diff
    return delta


def summarize(rows):
    if len(rows) < 2:
        raise ValueError("incomplete phase capture")
    for a, b in zip(rows, rows[1:]):
        if b["mono_ns"] <= a["mono_ns"]:
            raise ValueError("non-increasing sample time")
        prev, current = a["frame"], b["frame"]
        if (prev["compositor_pid"] != current["compositor_pid"]
                or current["total_frames"] < prev["total_frames"]
                or current["budget_miss_frames"] < prev["budget_miss_frames"]
                or current["path_counts_total"].keys() != prev["path_counts_total"].keys()
                or any(current["path_counts_total"][k] < v for k, v in prev["path_counts_total"].items())):
            raise ValueError("compositor changed or frame counters reset")
    first, last = rows[0]["frame"], rows[-1]["frame"]
    frames = last["total_frames"] - first["total_frames"]
    result = dict(frames=frames, budget_misses=last["budget_miss_frames"] - first["budget_miss_frames"],
                  paths={k: v - first["path_counts_total"][k] for k, v in last["path_counts_total"].items()})
    # The IPC snapshot normally advances every 16 submissions. Discard
    # potentially stale windows, including the last active window on pause.
    if frames >= 272 and last.get("target_px_window"):
        for key in ("damage", "repaint"):
            result[key + "_pct"] = 100 * last[key + "_px_window"] / last["target_px_window"]
    for role in ("compositor", "player"):
        if rows[0][role] is None:
            continue
        busy = {}
        elapsed = 0
        observed = {}
        invalid = 0
        for a, b in zip(rows, rows[1:]):
            delta = engine_delta(a[role], b[role])
            if delta is None:
                invalid += 1
                continue
            duration = b["mono_ns"] - a["mono_ns"]
            elapsed += duration
            for name, ns in delta.items():
                busy[name] = busy.get(name, 0) + ns
                observed[name] = observed.get(name, 0) + duration
        result[role] = dict(invalid_intervals=invalid, elapsed_ns=elapsed,
                            engine_pct={k: 100 * v / observed[k] for k, v in busy.items()})
    return result


def validate_phase(name, result):
    # Published counts are quantized. Never treat a missing area estimate as zero.
    if name != "idle" and result["frames"] <= 0:
        raise ValueError(f"no published frames in {name}")


def compare(output):
    """Report like-for-like trials only. Leave raw measurements intact on failure."""
    from video_workloads import BrowserScene, PatternScene

    report = {}
    baseline = None
    bounds = {}
    for variant in ("A", "B"):
        phases = {}
        build = None
        for index in range(1, 4):
            folder = output / f"{variant}{index}"
            meta = json.loads((folder / "metadata.json").read_text())
            display = meta["display"]
            synthetic = meta.get("workload") == "shm"
            scene = PatternScene if synthetic else BrowserScene
            inputs = (meta["fixture_sha256"],) if synthetic else (meta["clip_sha256"], meta["chrome_build"])
            setup = (inputs, meta.get("backend"), meta.get("config_sha256"), display["connector"],
                     display["geometry"], meta["trace"], meta["fullscreen_settle_seconds"])
            if baseline is None:
                baseline = setup
            identity = (meta["sha256"], meta.get("library_sha256"))
            if setup != baseline or (build and build != identity):
                raise ValueError(f"inconsistent build or setup in {folder}")
            build = identity
            results = json.loads((folder / "results.json").read_text())
            for name in scene.phases:
                windows = results[name]["before"]
                geometry = sorted((w["app_id"] == scene.cover_id, w["position"]["x"], w["position"]["y"],
                                   w["size"]["w"], w["size"]["h"]) for w in windows)
                if bounds.setdefault(name, geometry) != geometry or windows != results[name]["after"]:
                    raise ValueError(f"inconsistent window state in {folder}/{name}")
                with (folder / f"{name}.jsonl").open() as stream:
                    row = summarize([json.loads(line) for line in stream])
                validate_phase(name, row)
                for role in ("compositor", "player"):
                    if synthetic and role == "player":
                        continue
                    if row[role]["invalid_intervals"] and (not synthetic or row[role]["elapsed_ns"]):
                        raise ValueError(f"incomplete {role} counters in {folder}/{name}")
                phases.setdefault(name, []).append(row)
        report[variant] = {"sha256": build[0], "library_sha256": build[1], "phases": {}}
        for name, rows in phases.items():
            group = dict(frames=[r["frames"] for r in rows], paths=[r["paths"] for r in rows],
                         budget_misses=sum(r["budget_misses"] for r in rows))
            for role, engine in (("compositor", "render"), ("player", "video")):
                if all(role in r and engine in r[role]["engine_pct"] for r in rows):
                    values = [r[role]["engine_pct"][engine] for r in rows]
                    group[f"{engine}_pct"] = values
                    group[f"median_{engine}_pct"] = median(values)
            for key in ("damage_pct", "repaint_pct"):
                if all(key in r for r in rows):
                    group[key] = [r[key] for r in rows]
            report[variant]["phases"][name] = group
    return report


def recorded_frames(lines):
    """Join delayed GPU timestamps to their original logical surface deltas."""
    visibility = {}
    for message in messages(lines, "tessera.damage.assess", "tessera::gpu_frame"):
        data = fields(message)
        key = data.get("assessment")
        if data.get("metric") == "damage.visibility" and key:
            visibility.setdefault(key, []).append({
                name: int(data[name]) for name in ("id", "generation", "submitted_area", "visible_area")
            })
        elif data.get("stage") == "recorded":
            # One assessment may feed several targets. Include the logical
            # scope as context only, never add it across targets or stages.
            yield dict(data, visibility=visibility.get(key, []))


def capture(binary, roots, output, seconds, interval_ms=500, expected_pid=None, env=None):
    rows = []
    identity = None
    with output.open("x") as stream:
        origin = time.monotonic_ns()
        for tick in range(1 + seconds * 1000 // interval_ms):
            deadline = origin + tick * interval_ms * 1_000_000
            time.sleep(max(0, deadline - time.monotonic_ns()) / 1e9)
            report = json.loads(subprocess.check_output(
                [binary, "--json", "system", "frame-stats"], timeout=3, env=env))
            pid = report["frame"]["compositor_pid"]
            if expected_pid is not None and pid != expected_pid:
                raise ValueError("unexpected IPC compositor")
            tree = process_tree(roots) if roots else {}
            if pid <= 0 or pid in tree:
                raise ValueError("missing compositor or overlapping process trees")
            current = (pid, *(tree[root] for root in roots))
            if identity is not None and identity != current:
                raise ValueError("compositor or player restarted")
            identity = current
            start = time.monotonic_ns()
            try:
                compositor = clients([pid])
            except PermissionError:
                if roots:
                    raise
                # The SHM workload is useful on systems without DRM telemetry.
                compositor = {}
            player = clients(tree)
            end = time.monotonic_ns()
            if compositor.keys() & player.keys():
                raise ValueError("compositor and player share a DRM client")
            row = dict(mono_ns=(start + end) // 2, read_ns=end - start,
                       frame=report["frame"], host=report.get("host", {}),
                       player_pids=tree, compositor=compositor, player=player if roots else None)
            print(json.dumps(row), file=stream, flush=True)
            rows.append(row)
    return summarize(rows)


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--tessera", default="tessera")
    parser.add_argument("--player", type=int, action="append", required=True,
                        help="host root PID of the isolated player (repeat for separate processes)")
    parser.add_argument("--seconds", type=int, default=20)
    parser.add_argument("output", type=Path, help="new JSONL file")
    args = parser.parse_args()
    if not 1 <= args.seconds <= 3600 or min(args.player) <= 0:
        parser.error("expected positive PIDs and 1–3600 seconds")
    try:
        print(json.dumps(capture(args.tessera, args.player, args.output, args.seconds), indent=2))
    except (OSError, ValueError, subprocess.SubprocessError) as error:
        parser.exit(1, f"capture failed: {error}\n")
