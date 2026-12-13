"""Measure trusted local first-parent history without switching the current checkout."""

import argparse
import hashlib
import json
import math
import os
from pathlib import Path
import shutil
import subprocess
import sys
import tarfile
import tempfile

import benchmark
import perf_history

ROOT = Path(__file__).resolve().parents[1]
FIXTURE = Path("crates/tessera-composite/src/tests/occlusion.rs")


def git(*args, root=ROOT):
    return subprocess.check_output(["git", *args], cwd=root, text=True, timeout=30).strip()


def lineage(start, end, root=ROOT):
    left, right = [git("rev-parse", "--verify", "--end-of-options", ref + "^{commit}", root=root)
                   for ref in (start, end)]
    chain = git("rev-list", "--first-parent", "--max-count=4097", right, "^" + left, root=root).splitlines()
    if not chain or len(chain) > 4096 or git("rev-parse", chain[-1] + "^1", root=root) != left:
        raise ValueError("expected two distinct first-parent revisions within 4096 commits")
    return [left, *reversed(chain)]


def classify(base, current, scope, limit, alpha):
    """Require evidence on either side of the practical threshold."""
    if current["machine"] != base["machine"] or current["workload"] != base["workload"]:
        raise ValueError("measurement environment changed")
    if base.get("fixture_sha256") != current.get("fixture_sha256"):
        raise ValueError("benchmark fixture changed during measurement")
    a, b = base["trials"], current["trials"]
    metrics = benchmark.compare(a, b, limit)[scope]
    threshold = [row[scope] * (1 + limit / 100) for row in a]
    observed = [row[scope] for row in b]
    above = benchmark.probability(threshold, observed)
    below = benchmark.probability(observed, threshold)
    verdict = "above" if above <= alpha and metrics["change_pct"] > limit else (
        "below" if below <= alpha and metrics["change_pct"] < limit else "inconclusive")
    return dict(verdict=verdict, change_pct=metrics["change_pct"], p_above=above, p_below=below)


def search(chain, measure, scope, limit, log):
    lo, hi = 0, len(chain) - 1
    # Budget both tails across the endpoint and every possible bisection step.
    alpha = 0.05 / (2 * (1 + math.ceil(math.log2(hi))))
    log.update(alpha=alpha, scope=scope, limit_pct=limit, observations=[])
    base = measure(chain[0])
    log["baseline"] = base["id"]
    index = hi
    while True:
        row = measure(chain[index])
        decision = classify(base, row, scope, limit, alpha)
        log["observations"].append(dict(revision=chain[index], report=row["id"], **decision))
        verdict = decision["verdict"]
        if verdict == "inconclusive":
            return "inconclusive"
        if verdict == "below":
            if index == hi:
                return "no-regression"
            lo = index
        else:
            hi = index
        log.update(lower=chain[lo], upper=chain[hi])
        if hi - lo == 1:
            return "boundary"
        index = (lo + hi) // 2


def export(revision, dest):
    # Only archived files and the current measurement harness enter the build.
    with tempfile.TemporaryFile() as stream:
        subprocess.run(["git", "archive", "--format=tar", revision], cwd=ROOT,
                       stdout=stream, check=True, timeout=60)
        stream.seek(0)
        with tarfile.open(fileobj=stream) as archive:
            archive.extractall(dest, filter="data")
    file = dest / FIXTURE
    if not file.is_file() or "fn measure_covered_video_composition()" not in file.read_text():
        raise ValueError(f"{revision} does not provide the covered video fixture")
    # Earlier versions only printed rounded timings. Pin the test module,
    # including the draw helper, while building each revision's own renderer.
    shutil.copyfile(ROOT / FIXTURE, file)
    driver = dest / ".perf-driver"
    driver.mkdir()
    for name in ("run-tests.py", "benchmark.py", "perf_history.py", "wayland_toolchain.py"):
        shutil.copyfile(ROOT / "scripts" / name, driver / name)
    shutil.copytree(ROOT / "scripts/lib", driver / "lib", ignore=shutil.ignore_patterns("__pycache__"))
    return driver / "run-tests.py"


def measure(revision, args):
    folder = args.output / revision
    env = os.environ.copy()
    for key in list(env):
        if key.startswith(("OPTICS_", "GIT_")) or key == "TESSERA_OPTICS_READY":
            del env[key]
    env.update(CARGO_TARGET_DIR=str(ROOT / "target/perf-bisect"), CARGO_NET_OFFLINE="true")
    with tempfile.TemporaryDirectory(prefix="tessera-revision-") as tmp:
        driver = export(revision, Path(tmp))
        fixture = hashlib.sha256((Path(tmp) / FIXTURE).read_bytes()).hexdigest()
        print(f"Measuring {revision}", flush=True)
        with (args.output / f"{revision}.log").open("x") as stream:
            subprocess.run(["timeout", "-k", "15", "900", sys.executable, "-B", driver,
                            "--backend", "offscreen", "--repeat", str(args.repeat), "--output", folder],
                           cwd=tmp, env=env, stdout=stream, stderr=subprocess.STDOUT, check=True)
    path = folder / "report.json"
    row = json.loads(path.read_text())
    if row.get("status") != "passed" or row.get("optics") != "locked" or len(row["trials"]) != args.repeat:
        raise ValueError(f"incomplete locked build for {revision}")
    row.update(revision=revision, dirty=False, fixture_sha256=fixture)
    path.write_text(json.dumps(row, indent=2) + "\n")
    record = perf_history.read(folder)
    if args.history:
        perf_history.store(args.history, [record], load=False)
    return record


def main(argv):
    parser = argparse.ArgumentParser(prog="cargo xtask test bisect", description=__doc__)
    parser.add_argument("start")
    parser.add_argument("end")
    parser.add_argument("--scope", choices=benchmark.SCOPES, required=True)
    parser.add_argument("--max-regression-pct", type=float, required=True)
    parser.add_argument("--repeat", type=int, default=9)
    parser.add_argument("--output", required=True, type=Path)
    parser.add_argument("--history", type=Path)
    parser.add_argument("--check", action="store_true")
    args = parser.parse_args(argv)
    if not 0 < args.max_regression_pct < math.inf or not benchmark.MIN_RUNS <= args.repeat <= benchmark.MAX_RUNS:
        parser.error("use a positive finite threshold and 5 to 20 trials")
    chain = lineage(args.start, args.end)
    args.output = args.output.absolute()
    if args.output.exists():
        parser.error("choose a new output directory")
    log = dict(schema=1, start=chain[0], end=chain[-1], revisions=len(chain), status="failed")
    for revision in (chain[0], chain[-1]):
        if subprocess.run(["git", "cat-file", "-e", f"{revision}:{FIXTURE}"], cwd=ROOT,
                          stderr=subprocess.DEVNULL, timeout=10).returncode:
            raise ValueError(f"{revision} lacks the occlusion benchmark module")
    if args.check:
        print(json.dumps(chain))
        return
    args.output.mkdir(mode=0o700)
    try:
        log["status"] = search(chain, lambda rev: measure(rev, args), args.scope, args.max_regression_pct, log)
    finally:
        (args.output / "bisect.json").write_text(json.dumps(log, indent=2) + "\n")
        print(json.dumps(log, indent=2))
    if log["status"] != "no-regression":
        raise SystemExit(1 if log["status"] == "boundary" else 2)
