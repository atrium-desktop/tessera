"""Read the covered-video workload and compare independent process runs."""

import csv
import hashlib
import json
import math
import os
from pathlib import Path
import platform
from statistics import median

SCOPES = ("full", "covered")
MIN_RUNS = 5
MAX_RUNS = 20


def machine(source):
    # Keep host identifiers and local driver paths out of archived reports.
    inputs = [source, platform.node(), platform.machine(), platform.release(), sorted(os.sched_getaffinity(0))]
    for device in sorted(Path("/sys/class/drm").glob("renderD*/device")):
        for name in ("vendor", "device"):
            if (device / name).is_file():
                inputs.append((device / name).read_text().strip())
    # Match lib.optics.build_env even when xtask runs outside cargo run.
    env = os.environ.copy()
    if source in ("local", "locked"):
        env.pop("OPTICS_STATIC", None)
        env.pop("OPTICS_DYNAMIC", None)
        env["OPTICS_DYNAMIC" if source == "local" else "OPTICS_STATIC"] = "1"
    for key in sorted(env):
        if key.startswith(("VK_", "MESA_", "DRI_", "CARGO_PROFILE_")) or key in (
                "LP_NUM_THREADS", "RUSTFLAGS", "CARGO_ENCODED_RUSTFLAGS", "OPTICS_DYNAMIC", "OPTICS_STATIC"):
            inputs.append(f"{key}={env[key]}")
    return hashlib.sha256(json.dumps(inputs).encode()).hexdigest()


def trial(path):
    if not path.is_file():
        raise ValueError(f"missing offscreen measurements: {path}")
    with path.open(newline="") as stream:
        rows = list(csv.DictReader(stream))
    if [row.get("scope") for row in rows] != ["full", "covered", "covered", "full"]:
        raise ValueError(f"unexpected sample order in {path}")
    try:
        values = [float(row["ms_per_frame"]) for row in rows]
        pixels = [int(row["pixels_per_frame"]) for row in rows]
    except (ValueError, KeyError, TypeError) as error:
        raise ValueError(f"invalid measurements in {path}") from error
    if not all(math.isfinite(x) and x > 0 for x in values) or not (
            pixels[0] == pixels[3] > pixels[1] == pixels[2] > 0):
        raise ValueError(f"inconsistent measurements in {path}")
    return dict(full=median(values[::3]), covered=median(values[1:3]), pixels=pixels[:2])


def baseline(path, fingerprint):
    if path.is_dir():
        path = path / "report.json"
    content = path.read_bytes()
    data = json.loads(content)
    if not isinstance(data, dict) or any(data.get(k) != v for k, v in dict(
            schema=1, status="passed", suite="performance", backend="offscreen",
            machine=fingerprint, workload="covered-video-v1").items()):
        raise ValueError("baseline requires a successful matching offscreen report on this machine")
    runs = data.get("trials")
    validate(runs)
    return runs, hashlib.sha256(content).hexdigest()


def validate(runs, minimum=MIN_RUNS):
    if not isinstance(runs, list) or not minimum <= len(runs) <= MAX_RUNS:
        raise ValueError("invalid baseline trial count")
    for run in runs:
        if not isinstance(run, dict) or not all(
                type(run.get(k)) in (float, int) and 0 < run[k] < math.inf for k in SCOPES):
            raise ValueError("invalid baseline timings")
        pixels = run.get("pixels")
        if not isinstance(pixels, list) or len(pixels) != 2 or not all(
                type(x) is int for x in pixels) or not pixels[0] > pixels[1] > 0:
            raise ValueError("invalid baseline repaint area")
        if pixels != runs[0]["pixels"]:
            raise ValueError("repaint areas differ across runs")


def probability(old, new):
    """Exact one-sided rank-sum test. Double midranks to retain ties."""
    pool = old + new
    ranks = [2 * sum(y < x for y in pool) + pool.count(x) + 1 for x in pool]
    observed = sum(ranks[len(old):])
    # Count label assignments by number selected and rank sum.
    counts = [{} for _ in range(len(new) + 1)]
    counts[0][0] = 1
    for rank in ranks:
        for size in range(len(new), 0, -1):
            for total, n in counts[size - 1].items():
                counts[size][total + rank] = counts[size].get(total + rank, 0) + n
    return sum(n for total, n in counts[-1].items() if total >= observed) / math.comb(len(pool), len(new))


def compare(old, new, limit):
    if any(run["pixels"] != old[0]["pixels"] for run in old + new):
        raise ValueError("repaint areas differ across runs")
    result = {}
    for scope in SCOPES:
        a, b = ([r[scope] for r in runs] for runs in (old, new))
        change = 100 * (median(b) - median(a)) / median(a)
        p = probability(a, b)
        exceeds = change > limit and not math.isclose(change, limit, abs_tol=1e-10)
        result[scope] = dict(baseline_ms=median(a), current_ms=median(b), change_pct=change,
                             p_value=p, regression=exceeds and p <= 0.05 / len(SCOPES))
    return result
