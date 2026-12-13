"""Replay six-phase SHM captures before comparing hardware observations."""

import hashlib
import json
from pathlib import Path

from video_gpu import summarize, validate_phase
from video_workloads import PatternScene


def identify(data):
    payload = json.dumps(data, sort_keys=True, separators=(",", ":"), allow_nan=False)
    return hashlib.sha256(payload.encode()).hexdigest()


def capture(directory, backend):
    if (directory / "run").is_dir():
        directory = directory / "run"
    meta = json.loads((directory / "metadata.json").read_bytes())
    results = json.loads((directory / "results.json").read_bytes())
    if meta.get("backend") != backend or meta.get("workload") != "shm" or set(results) != set(PatternScene.phases):
        raise ValueError("expected a complete six-phase SHM capture on the selected backend")
    display = meta["display"]
    layout = {}
    phases = {}
    last, pid = 0, None
    for name in PatternScene.phases:
        stored = results[name]
        if not stored["before"] or stored["before"] != stored["after"]:
            raise ValueError(f"unstable windows in {name}")
        layout[name] = sorted((w["app_id"], w["position"]["x"], w["position"]["y"],
                               w["size"]["w"], w["size"]["h"], w["minimized"]) for w in stored["before"])
        with (directory / f"{name}.jsonl").open() as stream:
            rows = [json.loads(line) for line in stream]
        seconds = 4 if name == "idle" else 6
        if len(rows) != 1 + seconds * 2 or rows[0]["mono_ns"] <= last:
            raise ValueError(f"incomplete or reordered sampling in {name}")
        last = rows[-1]["mono_ns"]
        pid = pid or rows[0]["frame"]["compositor_pid"]
        if pid != rows[0]["frame"]["compositor_pid"] or abs(last - rows[0]["mono_ns"] - seconds * 10**9) > 500_000_000:
            raise ValueError(f"compositor or sample duration changed in {name}")
        metrics = summarize(rows)
        validate_phase(name, metrics)
        if any(stored.get(k) != v for k, v in metrics.items()):
            raise ValueError(f"raw samples disagree with {name} summary")
        gpu = metrics["compositor"]
        phases[name] = dict(frames=metrics["frames"], misses=metrics["budget_misses"],
                            repaint_pct=metrics.get("repaint_pct"),
                            render_pct=None if gpu["invalid_intervals"] else gpu["engine_pct"].get("render"))
    setup = {k: meta[k] for k in ("fixture_sha256", "config_sha256", "kernel", "trace",
                                   "fullscreen_settle_seconds", "backend")}
    setup.update(connector=display["connector"], geometry=display["geometry"], layout=layout)
    return dict(setup=identify(setup), mode=display["geometry"]["mode"], binary=meta["sha256"],
                phases=phases, misses=sum(r["misses"] for r in phases.values()))


def baseline(path, backend):
    path = path / "report.json" if path.is_dir() else path
    report = json.loads(path.read_bytes())
    if (report.get("schema"), report.get("status"), report.get("suite"), report.get("backend")) != (
            1, "passed", "performance", backend):
        raise ValueError("a successful baseline on the same live backend is required")
    return capture(path.parent, backend), hashlib.sha256(path.read_bytes()).hexdigest(), report.get("machine")


def compare(base, current):
    if base["setup"] != current["setup"]:
        raise ValueError("incompatible SHM capture setup or window layout")
    changes = {}
    for name, row in current["phases"].items():
        old = base["phases"][name]
        changes[name] = {key: value - old[key] if old[key] is not None and value is not None else None
                         for key, value in row.items()}
    return changes


def physical(directory, record):
    """Verify numbered windows against raw DRM events, including the stall control."""
    import subprocess
    import sys
    manifest = json.loads((directory / "run.json").read_bytes())
    if (manifest.get("format") != "tessera-window-pace-run-v2"
            or manifest.get("wallpaper") or manifest.get("reload_wallpaper")
            or manifest["connector"] != record["connector"] or manifest["refresh_mhz"] != record["refresh_mhz"]
            or not manifest["control"] or manifest["runs"] != 2 or manifest["frames"] != 241
            or manifest["detail"] != record["trace"]):
        raise ValueError("physical pacing manifest mismatch")
    process = subprocess.run([sys.executable, "-B", Path(__file__).with_name("run-reference-window-pace.py"),
                              "--replay", directory], capture_output=True, timeout=60)
    evidence = json.loads(process.stdout)
    passed = record["status"] == "passed"
    if (evidence != json.loads((directory / "summary.json").read_bytes())
            or (passed and (process.returncode != 0 or evidence["status"] != "passed"
                            or set(evidence["runs"]) != {"normal-1", "normal-2", "stall"}))):
        raise ValueError("physical pacing result differs from replay")
    windows = {name: {key: row[key] for key in ("frames", "missed_slots", "p99_ns", "max_ns", "expectation_met")}
               for name, row in evidence["runs"].items()}
    for name, window in windows.items():
        row = evidence["runs"][name]
        window.update(budget_violations=row.get("budget_violations", []),
                      full_repaints=row.get("telemetry", {}).get("full_repaint_frames"),
                      gpu_p99_ms=row.get("telemetry", {}).get("gpu_p99_ms"))
    normal = [row for name, row in windows.items() if name.startswith("normal-")]
    return dict(status=evidence["status"], windows=windows,
                intervals=sum(row["frames"] - 1 for row in normal),
                missed_slots=sum(row["missed_slots"] for row in normal))
