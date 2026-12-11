#!/usr/bin/env python3
"""Check a continuous visible Wayland workload against the Optics hardware pacing gate."""

import argparse
from bisect import bisect_left
from contextlib import nullcontext
from collections import Counter
import json
from pathlib import Path
import sys

from window_pace_trace import describe_shell_gaps, fields, interval_stats, messages as trace_messages


def read_client(lines, start, end):
    if next(lines, "").strip() != "# optics Wayland pacing v1 presentation_clock_id=1":
        raise ValueError("expected a CLOCK_MONOTONIC Optics live capture")
    feedback = {}
    pending = {}
    presented_pulses = set()
    ordinals = {}
    losses = Counter()
    timeouts = discarded = 0
    for line in lines:
        if not line.strip() or line.startswith("#"):
            continue
        actor, stamp_field, pulse_field, event, detail = line.split(maxsplit=4)
        data = fields(detail)
        if "ordinal" not in data:
            raise ValueError("the hardware gate requires the full live capture with ordinals")
        ordinal = int(data["ordinal"])
        expected = ordinals.get(actor, 0) + 1
        if ordinal < expected:
            raise ValueError(f"out-of-order or mixed {actor} stream")
        losses[actor] += ordinal - expected
        ordinals[actor] = ordinal
        if event == "request":
            pending[int(data["feedback"])] = int(pulse_field.removeprefix("pulse="))
        elif event == "present" and int(data["result"]) == 0:
            presented_pulses.add(int(pulse_field.removeprefix("pulse=")))
        elif event in ("timeout", "discarded"):
            if event == "discarded":
                pending.pop(int(data["feedback"]), None)
            if start <= int(stamp_field.removeprefix("time_ns=")) < end:
                timeouts += event == "timeout"
                discarded += event == "discarded"
        elif event == "presented":
            stamp = int(data["seconds"]) * 1_000_000_000 + int(data["nanoseconds"])
            obj = int(data["feedback"])
            feedback[stamp, int(data["sequence"]), obj] = pending.pop(obj, None)
    new_buffers = {key for key, pulse in feedback.items() if pulse and pulse in presented_pulses}
    unmatched = sum(pulse is None for key, pulse in feedback.items() if start <= key[0] < end)
    return feedback.keys(), new_buffers, ordinals, losses, timeouts, discarded, unmatched


def check_shutdown(lines, ordinals):
    counts = {}
    errors = []
    for line in lines:
        if line.startswith("# ") and "live_samples=" in line:
            _, actor, detail = line.split(maxsplit=2)
            if actor in counts:
                raise ValueError(f"duplicate {actor} summary")
            data = fields(detail)
            counts[actor] = int(data["live_samples"])
            if int(data["live_dropped"]):
                errors.append(f"{actor} dropped live samples")
    if not counts or "main" not in counts:
        errors.append("missing application shutdown summary")
    if any(ordinals.get(actor, 0) != count for actor, count in counts.items()) or ordinals.keys() - counts.keys():
        errors.append("live stream does not reach the last sample of each writer")
    return errors


def scanout(lines, wanted, connector):
    associations = {}
    flips = {}
    feedback_counts = Counter()
    flip_timings = {}
    for line in trace_messages(lines, "tessera::scanout"):
        data = fields(line)
        frame = int(data["frame"])
        if "feedback_ns" in data:
            if data["output"] != f'Some("{connector}")':
                continue
            feedback_counts[frame, data.get("shell_panel")] += 1
            key = int(data["feedback_ns"]), int(data["sequence"]), int(data["feedback"])
            if key not in wanted:
                continue
            if key in associations and associations[key] != frame:
                raise ValueError("one presentation matches multiple output frames")
            associations[key] = frame
            continue
        if not frame or ("flip_time_us" not in data and "vblanks" not in data):
            continue
        if "connector" in data and data["connector"] != connector:
            continue
        if "clock" in data and data["clock"] != "monotonic":
            raise ValueError(f"unverified kernel flip clock on {connector}")
        crtc = int(data["crtc"])
        sequence = int(data["flip_sequence"]) if "flip_sequence" in data else None
        if "flip_time_us" in data:
            point = crtc, int(data["flip_time_us"]) * 1000, sequence
            if frame in flips and flips[frame] != point:
                raise ValueError("ambiguous physical flip for a frame ID")
            flips[frame] = point
        observed = {}
        if "vblanks" in data:
            observed["vblanks"] = int(data["vblanks"])
        for name in ("commit_mono_us", "render_ready_mono_us"):
            if name in data:
                value = data[name]
                if value == "None":
                    observed[name] = None
                elif value.startswith("Some(") and value.endswith(")"):
                    observed[name] = int(value[5:-1])
                else:
                    raise ValueError(f"invalid scanout timestamp {value}")
        if "render_ready_status" in data:
            observed["render_ready_status"] = data["render_ready_status"]
        if observed and sequence is not None:
            timing = flip_timings.setdefault((frame, crtc, sequence), {"flip_sequence": sequence})
            for name, value in observed.items():
                if name in timing and timing[name] != value:
                    raise ValueError(f"conflicting {name} on frame {frame}, CRTC {crtc}, sequence {sequence}")
                timing[name] = value
    return associations, flips, feedback_counts, flip_timings


def interval_budget_errors(name, values, refresh_mhz):
    if values is None:
        return [f"{name} has insufficient observations"]
    errors = []
    # One period is 10^12 / refresh_mhz ns. Compare rational thresholds exactly.
    for quantile, multiplier in (("p99_ns", 3), ("p999_ns", 5)):
        if values[quantile] * refresh_mhz * 2 > multiplier * 10**12:
            errors.append(f"{name} {quantile} exceeds its refresh-period budget")
    if values["above_50ms"] or max(values["start_gap_ns"], values["end_gap_ns"]) > 50_000_000:
        errors.append(f"{name} has a gap above 50 ms that requires attribution")
    return errors


def longest_gaps(points, start, end, threshold, *, all_gaps):
    # Include the edges so an application that stops producing at the end of a
    # measurement leaves a diagnosable interval. Duplicate feedback per flip is common.
    boundaries = [(start, None), *sorted({(stamp, frame) for stamp, frame in points
                                         if start <= stamp < end}), (end, None)]
    gaps = [dict(start_ns=t0, end_ns=t1, from_frame=f0, to_frame=f1, interval_ns=t1-t0)
            for (t0, f0), (t1, f1) in zip(boundaries, boundaries[1:]) if t1-t0 > threshold]
    gaps.sort(key=lambda row: row["interval_ns"], reverse=True)
    return gaps if all_gaps else gaps[:10]


def describe_gaps(lines, gaps):
    ordered = sorted(gaps, key=lambda row: row["start_ns"])
    if not ordered:
        return
    ends = [row["end_ns"] for row in ordered]
    for row in ordered:
        row["events"] = Counter()
        row["decisions"] = Counter()
    for line in lines:
        if not line.strip() or line.startswith("#"):
            continue
        _, stamp, _, event, detail = line.split(maxsplit=4)
        t = int(stamp.removeprefix("time_ns="))
        index = bisect_left(ends, t)
        if index >= len(ends) or t <= ordered[index]["start_ns"]:
            continue
        row = ordered[index]
        row["events"][event] += 1
        data = fields(detail)
        if event == "decision":
            # Keep declarations explicit. Several inputs may be true on one decision.
            active = [flag for flag in ("pending", "fired", "damaged", "forced", "host_animation",
                                        "ui_animation", "host_skip", "host_static", "has_content",
                                        "input", "caret", "bufferless") if data.get(flag) == "1"]
            row["decisions"][" ".join([data["action"], *active])] += 1
        elif event == "present":
            row.setdefault("present_results", Counter())[data["result"]] += 1
            for field in ("acquire_ns", "record_ns", "submit_ns", "present_ns", "host_record_ns"):
                if field in data:
                    row["max_" + field] = max(row.get("max_" + field, 0), int(data[field]))


def check(client, shutdown, compositor, start, end, refresh_mhz, connector,
          minimum_seconds=1800, explain_ns=None, *, all_gaps=False, continuous_phases=()):
    if refresh_mhz <= 0 or start < 0 or end <= start or minimum_seconds <= 0:
        raise ValueError("invalid refresh, duration or monotonic interval")
    if explain_ns is None:
        explain_ns = 3 * 10**12 // (2 * refresh_mhz)
    phases = {}
    for name, phase_start, phase_end in continuous_phases:
        if not name.strip() or name in phases:
            raise ValueError(f"continuous phase names must be nonempty and unique: {name!r}")
        if not start <= phase_start < phase_end <= end:
            raise ValueError(f"continuous phase {name!r} must be a positive interval inside the measurement")
        phases[name] = {"start_ns": phase_start, "end_ns": phase_end}
    feedback, new_buffers, ordinals, losses, timeouts, discarded, no_request = read_client(client, start, end)
    errors = (check_shutdown(shutdown, ordinals) if shutdown is not None
              else ["missing application shutdown summary"])
    associations, flips, feedback_counts, flip_timings = scanout(compositor, feedback, connector)
    if end - start < minimum_seconds * 1_000_000_000:
        errors.append("measurement window is too short")
    if sum(losses.values()):
        errors.append("client event ordinals have gaps")
    if timeouts:
        errors.append("client callback watchdog expired")
    if no_request:
        errors.append("client presentation without a matching request")
    frame_ids = {frame for key, frame in associations.items() if key in new_buffers and frame in flips}
    points = [flips[frame] for frame in frame_ids]
    unmatched = sum(associations.get(key) not in flips for key in feedback if start <= key[0] < end)
    if unmatched:
        errors.append("client presentation without an associated kernel flip")
    if len({crtc for crtc, stamp, _ in points if start <= stamp < end}) != 1:
        errors.append("measurement must cover one physical CRTC")
    scanout_stamps = [stamp for _, stamp, _ in points]
    stats = {
        "feedback": interval_stats((key[0] for key in feedback), start, end, refresh_mhz),
        "new_buffer_feedback": interval_stats((key[0] for key in new_buffers), start, end, refresh_mhz),
        "window_scanout": interval_stats(scanout_stamps, start, end, refresh_mhz),
    }
    for name, values in stats.items():
        errors.extend(interval_budget_errors(name, values, refresh_mhz))
    for name, phase in phases.items():
        values = interval_stats(scanout_stamps, phase["start_ns"], phase["end_ns"], refresh_mhz)
        phase["window_scanout"] = values
        errors.extend(interval_budget_errors(f"continuous phase {name!r} window_scanout", values, refresh_mhz))
    gaps = longest_gaps(((flips[f][1], f) for f in frame_ids), start, end, explain_ns, all_gaps=all_gaps)
    for gap in gaps:
        frame = gap["to_frame"]
        if frame is None:
            continue
        unclassified = feedback_counts[frame, None]
        panels = feedback_counts[frame, "true"]
        gap["output_feedbacks"] = panels + feedback_counts[frame, "false"] + unclassified
        if not unclassified:
            gap["shell_panel_feedbacks"] = panels
        crtc, _, seq = flips[frame]
        timing = flip_timings.get((frame, crtc, seq))
        if timing:
            if "render_ready_status" not in timing:
                if "render_ready_mono_us" not in timing:
                    timing["render_ready_status"] = "not_recorded"
                else:
                    timing["render_ready_status"] = "unavailable" if timing["render_ready_mono_us"] is None else "signaled"
            gap["output_flip_gap" if "vblanks" in timing else "output_flip"] = timing
    return dict(longest_gaps=gaps, start_ns=start, end_ns=end, refresh_mhz=refresh_mhz, connector=connector,
                minimum_seconds=minimum_seconds, explain_above_ns=explain_ns,
                client_missing_events=dict(losses),
                unmatched=unmatched, callback_timeouts=timeouts, discarded=discarded,
                retained_feedback=sum(key not in new_buffers for key in feedback if start <= key[0] < end),
                **stats, continuous_phases=phases, passed=not errors, errors=errors)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--client", type=Path, required=True, help="complete Optics live stream")
    parser.add_argument("--shutdown", type=Path, help="normal shutdown trace, required to pass")
    parser.add_argument("--compositor", type=Path, required=True, help="Tessera scanout trace")
    parser.add_argument("--start-ns", type=int, required=True)
    parser.add_argument("--end-ns", type=int, required=True)
    parser.add_argument("--refresh-mhz", type=int, required=True)
    parser.add_argument("--connector", required=True)
    parser.add_argument("--minimum-seconds", type=int, default=1800,
                        help="use a shorter window only for diagnostic runs")
    parser.add_argument("--continuous-phase", action="append", default=[], nargs=3,
                        metavar=("NAME", "START_NS", "END_NS"),
                        help="also gate physical new-buffer intervals during a scripted continuous update (repeatable)")
    parser.add_argument("--explain-above-ms", type=int,
                        help="list details for the ten longest gaps above this size (default: 1.5 refresh periods)")
    parser.add_argument("--all-gaps", action="store_true",
                        help="include every scanout gap above --explain-above-ms")
    args = parser.parse_args()
    if args.explain_above_ms is not None and args.explain_above_ms <= 0:
        parser.error("--explain-above-ms must be positive")
    try:
        phases = [(name, int(start), int(end)) for name, start, end in args.continuous_phase]
    except ValueError:
        parser.error("--continuous-phase times must be integer monotonic nanoseconds")
    try:
        with (args.client.open() as client, args.compositor.open() as log,
              args.shutdown.open() if args.shutdown else nullcontext() as shutdown):
            result = check(client, shutdown, log, args.start_ns, args.end_ns,
                           args.refresh_mhz, args.connector, args.minimum_seconds,
                           args.explain_above_ms * 10**6 if args.explain_above_ms is not None else None,
                           all_gaps=args.all_gaps, continuous_phases=phases)
            client.seek(0)
            describe_gaps(client, result["longest_gaps"])
            if result["longest_gaps"]:
                log.seek(0)
                result["shell_stage_records"] = describe_shell_gaps(log, result["longest_gaps"])
    except (ValueError, KeyError, OSError) as error:
        parser.exit(2, f"Incomplete pacing capture: {error}\n")
    print(json.dumps(result, indent=2))
    return 0 if result["passed"] else 1


if __name__ == "__main__":
    sys.exit(main())
