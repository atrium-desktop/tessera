"""Log and timing contracts shared by the Tessera and Optics pacing workloads."""

from bisect import bisect_right
import json
import re


ANSI = re.compile(r"\x1b\[[0-9;]*m")


def fields(text):
    return dict(item.split("=", 1) for item in text.split() if "=" in item)


def messages(lines, *targets, level="TRACE"):
    prefixes = tuple(f"{level} {target}: " for target in targets)
    for number, line in enumerate(lines, 1):
        if not any(target in line for target in targets):
            continue
        if line.startswith("{"):
            try:
                record = json.loads(line)
            except json.JSONDecodeError as error:
                raise ValueError(f"invalid compositor JSON on line {number}: {error.msg}") from error
            if record.get("target") in targets and record.get("level") == level:
                yield record["message"]
        else:
            if "\x1b" in line:
                line = ANSI.sub("", line)
            if line.startswith(prefixes):
                yield line.partition(": ")[2]


def interval_stats(stamps, start, end, refresh_mhz):
    stamps = sorted(set(stamp for stamp in stamps if start <= stamp < end))
    intervals = sorted(b - a for a, b in zip(stamps, stamps[1:]))
    if not intervals:
        return None
    size = len(intervals)
    return {
        "intervals": size,
        "p99_ns": intervals[(size * 99 + 99) // 100 - 1],
        "p999_ns": intervals[(size * 999 + 999) // 1000 - 1],
        "max_ns": intervals[-1],
        "above_1_5_periods": sum(gap * refresh_mhz * 2 > 3 * 10**12 for gap in intervals),
        "above_50ms": sum(gap > 50_000_000 for gap in intervals),
        "start_gap_ns": stamps[0] - start,
        "end_gap_ns": end - stamps[-1],
    }


def describe_shell_gaps(lines, gaps):
    """Count observed shell spans and intersect them with each physical gap."""
    ordered = sorted(gaps, key=lambda row: row["start_ns"])
    ends = [row["end_ns"] for row in ordered]
    records = 0
    for line in messages(lines, "tessera::shell_frame"):
        data = fields(line)
        if data.get("kind") == "state":
            continue
        start, end = int(data["start_ns"]), int(data["end_ns"])
        pid, stage = int(data["pid"]), data["stage"]
        if not 0 <= start <= end or pid <= 0:
            raise ValueError(f"invalid shell stage interval: {line.strip()}")
        records += 1
        if start == end:
            continue
        for index in range(bisect_right(ends, start), len(ordered)):
            row = ordered[index]
            if row["start_ns"] >= end:
                break
            stages = row.setdefault("shell_overlap", {}).setdefault(str(pid), {})
            stats = stages.setdefault(stage, dict(calls=0, overlap_ns=0, max_call_ns=0))
            stats["calls"] += 1
            stats["overlap_ns"] += min(end, row["end_ns"]) - max(start, row["start_ns"])
            stats["max_call_ns"] = max(stats["max_call_ns"], end - start)
    return records
