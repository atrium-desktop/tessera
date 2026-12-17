"""Sample one Intel GT and the compositor frame thread during a bounded DRM run."""

import argparse
from bisect import bisect_left
from collections import Counter
from contextlib import ExitStack
from dataclasses import dataclass
import json
from math import ceil
from pathlib import Path
from statistics import median
import time


MODES = ("all", "frequency", "throttle", "cpu")


def capture(gt, tid, seconds, period_us, mode="all"):
    frequency = mode in ("all", "frequency")
    throttle = mode in ("all", "throttle")
    period = period_us * 1000
    # Keep the descriptors open so a recycled TID cannot replace the thread.
    with ExitStack() as stack:
        def reader(path):
            handle = stack.enter_context(path.open("rb", buffering=0))
            return lambda: int(handle_read(handle))

        if frequency:
            actual = reader(gt / "rps_act_freq_mhz")
            requested = reader(gt / "rps_cur_freq_mhz")
        if throttle:
            limited = reader(gt / "throttle_reason_status")
            reasons = {p.name.removeprefix("throttle_reason_"): reader(p)
                       for p in sorted(gt.glob("throttle_reason_*"))
                       if p.name != "throttle_reason_status"}
        sched = stack.enter_context(Path(f"/proc/{tid}/schedstat").open("rb", buffering=0))
        tick = time.monotonic_ns()
        stop = tick + seconds * 1_000_000_000
        while (start := time.monotonic_ns()) < stop:
            mhz, target = (actual(), requested()) if frequency else (None, None)
            throttled = limited() if throttle else None
            flags = [name for name, read in reasons.items() if read()] if throttled else []
            wait_ns = int(handle_read(sched).split()[1])
            end = time.monotonic_ns()
            yield dict(gt=str(gt), tid=tid, mode=mode, start_us=start // 1000,
                       end_us=(end + 999) // 1000, mhz=mhz, requested_mhz=target,
                       throttled=throttled, reasons=flags, wait_ns=wait_ns)
            # Skip missed samples rather than issuing a burst of catch-up reads.
            now = time.monotonic_ns()
            tick += ((now - tick) // period + 1) * period
            if tick >= stop:
                break
            time.sleep((tick - now) / 1e9)


def handle_read(handle):
    handle.seek(0)
    return handle.read(256)


@dataclass(frozen=True)
class RefreshWindow:
    start_us: int
    boundary_us: float
    missed: bool
    desktop_us: int | None = None

    def duration_band(self):
        period = self.boundary_us - self.start_us
        if self.desktop_us is None:
            return "missing"
        if self.desktop_us <= period / 2:
            return "up_to_half_period"
        if self.desktop_us <= period:
            return "over_half_to_one_period"
        return "over_period"


def correlate(lines, intervals):
    """Compare only reads fully inside each first refresh period."""
    samples = [json.loads(line) for line in lines]
    if not samples:
        raise ValueError("empty i915 trace")
    source = samples[0]
    mode = source["mode"]
    if mode not in MODES:
        raise ValueError("unknown i915 capture mode")
    frequency = mode in ("all", "frequency")
    throttle = mode in ("all", "throttle")
    starts = []
    end = wait = 0
    for row in samples:
        if any(row[key] != source[key] for key in ("gt", "tid", "mode")):
            raise ValueError("mixed i915 devices, threads or capture modes")
        if frequency and any(type(row[k]) is not int or row[k] < 0 for k in ("mhz", "requested_mhz")):
            raise ValueError("invalid i915 frequency")
        if throttle and (row["throttled"] not in (0, 1) or not isinstance(row["reasons"], list)):
            raise ValueError("invalid i915 throttle sample")
        if not (end <= row["start_us"] <= row["end_us"] and wait <= row["wait_ns"]):
            raise ValueError("overlapping i915 reads or non-monotonic thread counters")
        starts.append(row["start_us"])
        end, wait = row["end_us"], row["wait_ns"]

    def group(windows):
        reasons = Counter()
        active, requested, offsets, waits, costs = [], [], [], [], []
        throttle_reads = 0
        repeated_reasons = Counter()
        multi_read = 0
        frames = gaps = covered = limited = zero = 0
        for window in windows:
            start, boundary = window.start_us, window.boundary_us
            frames += 1
            gaps += int(window.missed)
            rows = [r for r in samples[bisect_left(starts, start):bisect_left(starts, boundary)]
                    if r["end_us"] <= boundary]
            if not rows:
                continue
            covered += 1
            costs.extend(r["end_us"] - r["start_us"] for r in rows)
            if frequency:
                running = [r for r in rows if r["mhz"] > 0]
                zero += len(rows) - len(running)
                if running:
                    active.append(median(r["mhz"] for r in running))
                # Compare the same read before aggregating. Zero MHz may
                # represent an idle GT and cannot identify a shortfall.
                paired = [r["mhz"] - r["requested_mhz"] for r in running if r["requested_mhz"]]
                if paired:
                    offsets.append(median(paired))
                requested.append(median(r["requested_mhz"] for r in rows))
            if throttle:
                throttle_reads += sum(r["throttled"] for r in rows)
                limited += any(r["throttled"] for r in rows)
                if len(rows) >= 2:
                    repeated_reasons.update(set.intersection(*(set(r["reasons"]) for r in rows)))
                reasons.update({reason for r in rows for reason in r["reasons"]})
            if len(rows) >= 2:
                multi_read += 1
                waits.append((rows[-1]["wait_ns"] - rows[0]["wait_ns"]) / 1000)
        return dict(frames=frames, gap_intervals=gaps, covered=covered, reads=len(costs),
                    zero_mhz_reads=zero if frequency else None,
                    read_us=stats(costs), active_mhz=stats(active), requested_mhz=stats(requested),
                    active_minus_requested_mhz=stats(offsets),
                    throttled_reads=throttle_reads if throttle else None,
                    throttled_frames=limited if throttle else None,
                    multi_read_frames=multi_read,
                    reason_on_every_read_frames=dict(repeated_reasons) if throttle else None,
                    reason_frames=dict(reasons) if throttle else None, runqueue_wait_us=stats(waits))

    def stats(values):
        if not values:
            return None
        values.sort()
        return dict(samples=len(values), p5=values[ceil(len(values) * .05) - 1], p50=median(values),
                    p95=values[ceil(len(values) * .95) - 1], maximum=values[-1])

    intervals = list(intervals)
    result = {"single_cycle": group(w for w in intervals if not w.missed),
              "gap": group(w for w in intervals if w.missed)}
    if not any(g["covered"] for g in result.values()):
        raise ValueError("no i915 samples inside the measured refresh periods")
    result["overall"] = group(intervals)
    bands = ("up_to_half_period", "over_half_to_one_period", "over_period", "missing")
    result["by_desktop_duration"] = {
        band: group(w for w in intervals if w.duration_band() == band) for band in bands
    }
    result.update(mode=mode, gt=source["gt"], tid=source["tid"])
    return result


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("gt", type=Path, help="e.g. /sys/class/drm/card1/gt/gt0")
    parser.add_argument("tid", type=int, help="compositor frame thread ID")
    parser.add_argument("--mode", choices=MODES, default="all")
    parser.add_argument("--seconds", type=int, default=15)
    parser.add_argument("--period-us", type=int, default=3000)
    args = parser.parse_args()
    if args.seconds < 1 or args.period_us < 1 or args.tid < 1:
        parser.error("duration, sample period and thread ID must be positive")
    try:
        for sample in capture(args.gt, args.tid, args.seconds, args.period_us, args.mode):
            print(json.dumps(sample), flush=True)
    except (OSError, ValueError, IndexError) as error:
        parser.error(str(error))
