"""Local performance history. Imports never build, check out or execute revisions."""

import argparse
from contextlib import closing
import hashlib
import json
import math
import os
from pathlib import Path
import re
import sqlite3
import subprocess

import benchmark

ROOT = Path(__file__).resolve().parents[1]


def source(root):
    """Distinguish uncommitted builds at the same revision without staging files."""
    def git(*args):
        return subprocess.check_output(["git", *args], cwd=root, timeout=30)

    revision = git("rev-parse", "HEAD").decode().strip()
    changes = git("diff", "--binary", "--no-ext-diff", "--no-textconv", "HEAD", "--")
    extra = git("ls-files", "-z", "--others", "--exclude-standard")
    digest = hashlib.sha256(changes)
    for raw in sorted(extra.split(b"\0")[:-1]):
        path = root / os.fsdecode(raw)
        digest.update(raw + b"\0")
        if path.is_symlink():
            digest.update(hashlib.sha256(os.readlink(os.fsencode(path))).digest())
        elif path.is_file():
            with path.open("rb") as stream:
                digest.update(hashlib.file_digest(stream, "sha256").digest())
        else:
            raise ValueError(f"cannot fingerprint {path}")
    return dict(revision=revision, dirty=bool(changes or extra), changes_sha256=digest.hexdigest())


def verify_deadlines(data, observations):
    """Recompute the virtual gate from raw observations, including inconclusive slots."""
    origin = data["input_mono_ns"]
    due = [origin + i * 1_000_000_000 // 120 for i in range(242)]
    changed = [0]
    missing, repeats, skipped = [], [], []
    frame, previous, late = 0, origin, 0
    for slot in range(1, 241):
        row = observations[slot]
        sample, visible = row["sample_ns"], row["visible_frame"]
        if row["deadline_ns"] != due[slot] or sample < due[slot] or sample < previous:
            raise ValueError("inconsistent virtual deadline")
        late = max(late, sample - due[slot])
        if sample >= due[slot + 1] or not row["first_flush_ns"] or row["last_dispatch_ns"] > due[slot]:
            missing.append(slot)
            continue
        if frame == visible:
            repeats.append((slot, frame, previous, sample, due[slot]))
        else:
            changed.append(slot)
            if visible != frame + 1:
                skipped.append([slot, frame, visible])
        frame, previous = visible, sample
    gaps = sorted(b - a for a, b in zip(changed, changed[1:]))
    tail = 240 - changed[-1]
    maximum = max([tail, *gaps])
    p99, p999 = (gaps[(len(gaps) * p + 999) // 1000 - 1] if gaps else None for p in (990, 999))
    expected = dict(unobserved_slots=missing, changed_slots=len(gaps), skipped_content=skipped,
                    p99_slots=p99, p999_slots=p999, max_gap_slots=maximum,
                    observer_max_lateness_us=late // 1000, last_visible_frame=frame,
                    first_changed_slot=changed[1] if gaps else None, trailing_unchanged_slots=tail,
                    all_slots_changed=len(gaps) == 240 and not skipped,
                    interval_budget_met=p99 == 1 and p999 in (1, 2) and maximum <= 6)
    keys = ("slot", "visible_frame", "previous_sample_ns", "sample_ns", "deadline_ns")
    if (any(data[k] != v for k, v in expected.items())
            or repeats != [tuple(row[k] for k in keys) for row in data["repeated_slots"]]):
        raise ValueError("virtual pacing summary differs from observations")


def timing(directory, *, passed=False):
    """Retain failures. Match slow presentations by pulse, never by frame index."""
    data = json.loads((directory / "pacing.json").read_bytes())
    fields = ("changed_slots", "scheduled_slots", "refresh_hz", "observer_max_lateness_us",
              "p99_slots", "p999_slots", "max_gap_slots", "interval_budget_met")
    if not isinstance(data, dict) or any(k not in data for k in fields):
        raise ValueError("incomplete pacing data")
    summary = {k: data[k] for k in fields}
    if "scheduler" in data:
        summary["scheduler"] = data["scheduler"]
    changed = data["changed_slots"]
    repeated, missing = data.get("repeated_slots"), data.get("unobserved_slots")
    if (data["scheduled_slots"] != 240 or data["refresh_hz"] != 120 or type(changed) is not int
            or not 0 <= changed <= 240 or not isinstance(repeated, list) or not isinstance(missing, list)
            or changed + len(repeated) + len(missing) != 240):
        raise ValueError("inconsistent pacing counts")
    summary.update(unobserved=missing, injected=data["injected_12ms_at_frame_120"])
    slots = [item["slot"] for item in repeated] + missing
    if any(type(n) is not int or not 1 <= n <= 240 for n in slots) or len(set(slots)) != len(slots):
        raise ValueError("invalid or duplicate pacing slots")
    observations = {row["slot"]: row for row in data.get("observations", [])}
    if observations and (len(data["observations"]) != 240 or set(observations) != set(range(1, 241))):
        raise ValueError("incomplete deadline observations")
    if "scheduler" in data or any("visible_frame" in row for row in observations.values()):
        try:
            verify_deadlines(data, observations)
        except (KeyError, TypeError) as error:
            raise ValueError("invalid virtual deadline evidence") from error
    if passed and (not observations or data["skipped_content"] or data["first_changed_slot"] != 1):
        raise ValueError("missing or invalid observations for a passing run")
    requests, returns = [], {}
    trace = directory / "optics.trace"
    if trace.exists():
        with trace.open() as stream:
            for line in stream:
                match = re.match(r"(main|presenter) time_ns=(\d+) pulse=(\d+) (request|present) ", line)
                if not match:
                    continue
                actor, ts, pulse, event = match.groups()
                if actor == "main" and event == "request":
                    requests.append((int(ts), int(pulse)))
                if actor == "presenter" and event == "present":
                    durations = {name: int(value) // 1000 for name, value in
                                 re.findall(r" (host_record|present|acquire|record|submit)_ns=(\d+)", line)}
                    returns[int(pulse)] = (int(ts), durations)
    summary["repeats"] = []
    for row in repeated:
        slot, due = row["slot"], row["deadline_ns"]
        item = dict(slot=slot, visible_frame=row["visible_frame"],
                    observer_late_us=(row["sample_ns"] - due) // 1000)
        if slot in observations:
            item["dispatch_offset_us"] = (observations[slot]["last_dispatch_ns"] - due) // 1000
        matches = [(ts, pulse) for ts, pulse in requests if row["previous_sample_ns"] <= ts <= due]
        if len(matches) == 1:
            ts, pulse = matches[0]
            item.update(pulse=pulse, request_offset_us=(ts - due) // 1000)
            if pulse in returns:
                returned, durations = returns[pulse]
                item.update(present_return_offset_us=(returned - due) // 1000, stage_us=durations)
        summary["repeats"].append(item)
    return summary


def read(path):
    path = path / "report.json" if path.is_dir() else path
    raw = path.read_bytes()
    r = json.loads(raw)
    if not isinstance(r, dict) or r.get("schema") != 1 or r.get("status") not in ("passed", "failed"):
        raise ValueError(f"invalid report: {path}")
    if type(r.get("started_at")) not in (int, float) or not 0 < r["started_at"] < 253402300799:
        raise ValueError("missing run timestamp")
    for key in ("revision", "machine", "workload", "changes_sha256"):
        if key in r and not isinstance(r[key], str):
            raise ValueError(f"invalid {key}")
    if r.get("suite") == "performance" and r.get("backend") == "offscreen":
        if r.get("workload") != "covered-video-v1" or not re.fullmatch("[0-9a-f]{64}", str(r.get("machine"))):
            raise ValueError("unknown workload or machine")
        runs = r.get("trials", [])
        if runs != [] or r["status"] == "passed":
            benchmark.validate(runs, minimum=1)
        for i, run in enumerate(runs, 1):
            csv = path.with_name("offscreen.csv" if i == 1 else f"offscreen-{i}.csv")
            if csv.exists() and benchmark.trial(csv) != run:
                raise ValueError(f"measurements differ from {csv}")
    elif r.get("suite") == "physical-pacing" and r.get("backend") == "drm":
        import perf_live
        if r["status"] == "passed" or path.with_name("run").joinpath("summary.json").is_file():
            verified = perf_live.physical(path.parent / "run", r)
            if "physical" in r and verified != r["physical"]:
                raise ValueError("physical report does not match raw capture")
            r["physical"] = verified
    elif r.get("suite") == "performance" and r.get("backend") in ("drm", "nested"):
        import perf_live
        if r["status"] == "passed" or "scene" in r:
            scene = perf_live.capture(path.parent, r["backend"])
            if "scene" in r and scene != r["scene"]:
                raise ValueError("live report does not match raw capture")
            r.update(workload="shm-six-v1", scene=scene)
    elif r.get("suite") == "window-pacing" and r.get("timing"):
        if path.with_name("pacing.json").exists():
            r["pacing"] = timing(path.parent, passed=r["status"] == "passed")
            if r["status"] == "passed" and (r["pacing"]["unobserved"]
                    or not r["pacing"]["interval_budget_met"]
                    or (r.get("require_every_slot") and r["pacing"]["changed_slots"] != 240)):
                raise ValueError("reported pass conflicts with pacing evidence")
            if r["pacing"]["injected"] != r.get("inject_delay"):
                raise ValueError("pacing control flag mismatch")
        elif r["status"] == "passed":
            raise ValueError("missing pacing measurements")
    else:
        raise ValueError("expected a performance or window timing report")
    r["id"] = hashlib.sha256(raw).hexdigest()
    return r


def store(database, records, *, load=True):
    with closing(sqlite3.connect(database, timeout=10)) as db, db:
        db.execute("PRAGMA trusted_schema=OFF")
        db.execute("BEGIN IMMEDIATE")
        version = db.execute("PRAGMA user_version").fetchone()[0]
        if version == 0 and not db.execute("SELECT 1 FROM sqlite_master").fetchone():
            db.execute("CREATE TABLE runs(id TEXT PRIMARY KEY, started REAL NOT NULL, report TEXT NOT NULL)")
            db.execute("CREATE INDEX chronology ON runs(started, id)")
            db.execute("PRAGMA user_version=1")
        elif version != 1 or not db.execute("SELECT 1 FROM sqlite_master WHERE name='runs'").fetchone():
            raise ValueError("incompatible performance database")
        for r in records:
            value = json.dumps(r, sort_keys=True, allow_nan=False)
            db.execute("INSERT INTO runs VALUES(?,?,?) ON CONFLICT(id) DO NOTHING",
                       (r["id"], r["started_at"], value))
            if db.execute("SELECT report FROM runs WHERE id=?", (r["id"],)).fetchone()[0] != value:
                raise ValueError("conflicting measurements for existing report")
        if not load:
            return
        return [json.loads(row[0]) for row in db.execute("SELECT report FROM runs ORDER BY started,id")]


def candidates(a, b, root=ROOT):
    """Return a bisect probe only for a provable clean Git ancestry interval."""
    if any(r.get("dirty") is not False or not re.fullmatch("[0-9a-f]{40}", str(r.get("revision")))
           for r in (a, b)) or a["revision"] == b["revision"]:
        return None
    if a.get("optics") != "locked" or b.get("optics") != "locked":
        return None
    left, right = a["revision"], b["revision"]

    def git(*args):
        return subprocess.run(["git", *args], cwd=root, timeout=10, capture_output=True, text=True)

    if git("merge-base", "--is-ancestor", left, right).returncode:
        return None
    result = git("rev-list", "--bisect-vars", right, "^" + left)
    if result.returncode:
        return None
    probe = re.search(r"bisect_rev='([0-9a-f]{40})'", result.stdout)
    count = re.search(r"bisect_all=(\d+)", result.stdout)
    if not probe or not count:
        return None
    return dict(count=int(count[1]), next_revision=probe[1])


def analyze(records, base, limit):
    if base.get("backend") != "offscreen" or base["status"] != "passed":
        raise ValueError("a passed offscreen baseline is required")
    benchmark.validate(base["trials"])
    checks = []
    for r in records:
        if (r["started_at"] <= base["started_at"] or r.get("machine") != base["machine"]
                or r.get("workload") != base["workload"] or len(r.get("trials", [])) < benchmark.MIN_RUNS
                or r["trials"][0]["pixels"] != base["trials"][0]["pixels"]):
            continue
        if r["status"] != "passed" and not r.get("comparison"):
            continue
        checks.append((r, benchmark.compare(base["trials"], r["trials"], limit)))
    if not checks:
        raise ValueError("no later comparable runs with enough trials")
    cutoff = 0.05 / (len(benchmark.SCOPES) * len(checks))
    findings = []
    for scope in benchmark.SCOPES:
        previous = base
        for r, metrics in checks:
            m = metrics[scope]
            if m["regression"] and m["p_value"] <= cutoff:
                findings.append(dict(scope=scope, previous=previous["id"], first_flagged=r["id"],
                                     baseline=base["id"], cutoff=cutoff, metrics=m,
                                     git=candidates(previous, r)))
                break
            previous = r
    latest, metrics = checks[-1]
    for metric in metrics.values():
        metric["regression"] = metric["regression"] and metric["p_value"] <= cutoff
    return dict(baseline=base["id"], compared=len(checks), cutoff=cutoff,
                latest=latest["id"], latest_metrics=metrics,
                max_regression_pct=limit, findings=findings)


def main(argv):
    parser = argparse.ArgumentParser(prog="cargo xtask test history", description=__doc__)
    parser.add_argument("--db", required=True, type=Path)
    parser.add_argument("--html", type=Path)
    parser.add_argument("--baseline", type=Path)
    parser.add_argument("--max-regression-pct", type=float)
    parser.add_argument("archives", nargs="*", type=Path)
    args = parser.parse_args(argv)
    if (args.baseline is None) != (args.max_regression_pct is None) or (
            args.baseline and not 0 <= args.max_regression_pct < math.inf):
        parser.error("provide both a baseline and a finite nonnegative threshold")
    if not args.archives and not args.db.is_file():
        parser.error("missing database and input archives")
    inputs = []
    for path in args.archives:
        if path.is_dir() and (path / "batch.json").exists():
            batch = json.loads((path / "batch.json").read_bytes())
            if (not isinstance(batch, dict) or batch.get("schema") != 1
                    or not isinstance(batch.get("runs"), list) or not 1 <= len(batch["runs"]) <= benchmark.MAX_RUNS):
                parser.error("invalid timing batch")
            for i, info in enumerate(batch["runs"], 1):
                record = read(path / f"run-{i:02}")
                if not record.get("timing") or info != dict(directory=f"run-{i:02}", status=record["status"]):
                    parser.error("inconsistent timing batch")
                inputs.append(record)
            if batch.get("failed") != sum(info["status"] == "failed" for info in batch["runs"]):
                parser.error("inconsistent timing failure count")
        else:
            inputs.append(read(path))
    records = store(args.db, inputs)
    analysis = analyze(records, read(args.baseline), args.max_regression_pct) if args.baseline else {}
    if args.html:
        from perf_view import render
        document = render(records, analysis)
        with args.html.open("x") as out:
            out.write(document)
    print(json.dumps(dict(runs=len(records), **analysis), indent=2))
    if analysis.get("findings"):
        raise SystemExit(1)
