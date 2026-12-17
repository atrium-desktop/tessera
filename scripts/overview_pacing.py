"""Measure overview rendering or physical flips in one compositor trace."""

import argparse
from bisect import bisect_left, bisect_right
import json
import math
import re


def profile_lines(lines, backend, extra, output=None):
    """Read a single capture. Plain compositor logs have no workload metadata."""
    for index, line in enumerate(lines):
        if not line.startswith("overview-profile-"):
            yield line
            continue
        if index or not line.startswith("overview-profile-v1 "):
            raise ValueError("expected a single supported profile at the start of the trace")
        profile = json.loads(line.split(" ", 1)[1])
        if not isinstance(profile, dict):
            raise ValueError("invalid profile header")
        actual = profile.get("backend")
        if ("nested" if actual == "nested-private" else actual) != backend:
            raise ValueError("profile backend mismatch")
        if output is not None and profile.get("connector") != output:
            raise ValueError("profile connector mismatch")
        clients, active = profile.get("clients"), profile.get("active")
        commits = profile.get("client_commits")
        elapsed = profile.get("elapsed_us")
        if (type(clients) is not int or clients <= 0 or type(active) is not int
                or not 0 <= active <= clients or type(elapsed) is not int or elapsed <= 0
                or not isinstance(commits, list) or len(commits) != active
                or any(type(n) is not int or n <= 0 for n in commits)):
            raise ValueError("invalid profile workload or client progress")
        if "provenance" in profile and not isinstance(profile["provenance"], dict):
            raise ValueError("invalid profile provenance")
        extra["profile"] = profile


def repaint_work(records, scopes, pixels):
    """Count explicit scope changes separately from delayed area estimates."""
    frames = [key[0] for key in records]
    known = [scopes[f] for f in frames if f in scopes]
    areas = [pixels[f] for f in frames if f in pixels]
    return {
        "scope_samples": len(known),
        "missing_scopes": len(frames) - len(known),
        "full_repaints": sum(repaint == "full" for _, _, repaint in known),
        "expanded_to_full_target": sum(
            source != "full" and target == "full" for source, target, _ in known
        ),
        "expanded_to_full_repaint": sum(
            target != "full" and repaint == "full" for _, target, repaint in known
        ),
        "area_samples": len(areas),
        "missing_areas": len(frames) - len(areas),
        "damage_px": sum(damage for damage, _, _ in areas),
        "repaint_px": sum(repaint for _, repaint, _ in areas),
        "output_px": sum(output for _, _, output in areas),
    }


def measure(lines, output, *, i915=None):
    iterations = []
    iteration_starts = []
    pending = {}
    submissions = {}
    desktop_draws = {}
    scopes, pixels = {}, {}
    gpu_stages = {"recorded": {}, "desktop": {}, "upload-batches": {}}
    recorded_gpu = gpu_stages["recorded"]
    gaps = {}
    consecutive = {}
    previous = None
    preceding = {}
    periods = []
    host_entry_delays = []
    skipped = 0
    matched = 0
    extra = {}
    for line in profile_lines(lines, "drm", extra, output):
        if "tessera::flip_detail" in line and "iteration_start_us=" in line:
            fields = dict(re.findall(r"(\w+)=(\S+)", line))
            times = tuple(int(fields[name]) for name in (
                "iteration_start_us", "wayland_done_us", "prepared_us",
                "render_start_us", "iteration_end_us"))
            if times != tuple(sorted(times)) or (iterations and times[0] < iterations[-1][-1]):
                raise ValueError("invalid compositor iteration timeline")
            iterations.append(times)
            iteration_starts.append(times[0])
            continue
        if "input_damage=" in line and "tessera::cpu_frame" in line:
            fields = dict(re.findall(r"(\w+)=(\S+)", line))
            if fields.get("output") == output:
                scope = tuple(fields.get(k) for k in ("input_damage", "target_damage", "repaint"))
                if all(kind in ("none", "area", "full") for kind in scope):
                    scopes[int(fields["frame"])] = scope
            continue
        if "draw_desktop_us=" in line and "tessera::cpu_frame" in line:
            fields = dict(re.findall(r"(\w+)=(\S+)", line))
            desktop_draws[int(fields["frame"])] = int(fields["draw_desktop_us"])
            continue
        if "host_entry_mono_us=" in line and "tessera::cpu_frame" in line:
            fields = dict(re.findall(r"(\w+)=(\S+)", line))
            if fields.get("output") == output and 0 < float(fields["overview"]) < 1:
                pending[int(fields["frame"])] = int(fields["host_entry_mono_us"])
            continue
        gpu = "tessera::gpu_frame" in line
        if (gpu or "tessera::scanout" in line) and "submit_return_mono_us=" in line:
            fields = dict(re.findall(r"(\w+)=(\S+)", line))
            start = int(fields["record_start_mono_us"])
            end = int(fields["submit_return_mono_us"])
            if 0 < start <= end:
                submissions[int(fields["frame"])] = (start, end)
            continue
        if gpu and "gpu_ms=" in line and "stage=" in line:
            fields = dict(re.findall(r"(\w+)=(\S+)", line))
            samples = gpu_stages.get(fields.get("stage"))
            if samples is not None and fields.get("target") == output:
                frame = int(fields["frame"])
                samples[frame] = round(float(fields["gpu_ms"]) * 1000)
                # All stages repeat the same per-slot metadata. A frame
                # contributes once, even if only its upload sample survived.
                if {"damage_px", "repaint_px", "output_px"} <= fields.keys():
                    area = tuple(int(fields[k]) for k in ("damage_px", "repaint_px", "output_px"))
                    damage, repaint, target = area
                    if target <= 0 or min(damage, repaint) < 0 or max(damage, repaint) > target:
                        raise ValueError(f"invalid pixel counts for frame {frame}")
                    if pixels.setdefault(frame, area) != area:
                        raise ValueError(f"conflicting pixel counts for frame {frame}")
            continue
        if ("tessera::scanout" not in line and not gpu) or "flip_sequence=" not in line:
            continue
        fields = dict(re.findall(r"(\w+)=(\S+)", line))
        if fields.get("connector") != output:
            continue
        frame = int(fields["frame"])
        key = frame, fields["crtc"], fields["flip_sequence"]
        if gpu:
            # GPU timing is supplemental. Only a kernel scanout record can
            # establish an interval, and duplicate records must agree on time.
            if key in consecutive and fields.get("clock") == "monotonic":
                _, _, record = consecutive[key]
                if record["flip_time_us"] == fields.get("flip_time_us"):
                    record.update(fields)
            continue
        if "flip_time_us" not in fields:
            # The lightweight trace emits fence timestamps separately, after
            # the flip. Never use another output's or a stale gap's metadata.
            if key in gaps and fields.get("clock") == "monotonic":
                gaps[key][2].update(fields)
            continue
        if frame not in pending:
            previous = None
            continue
        entry = pending.pop(frame)
        matched += 1
        if fields["clock"] != "monotonic":
            previous = None
            continue
        crtc = fields["crtc"]
        seq = int(fields["flip_sequence"])
        stamp = int(fields["flip_time_us"])
        if previous and previous[0] == crtc:
            cycles = (seq - previous[1]) % (1 << 32)
            elapsed = stamp - previous[2]
            if 0 < cycles < (1 << 31) and elapsed > 0 and fields["interval_us"] == f"Some({elapsed})":
                periods.append(elapsed)
                preceding[key] = previous[2], previous[3]
                # The entry stamp precedes KMS submission. Exclude frames
                # already queued before the previous flip and invalid clocks.
                if previous[2] <= entry <= stamp:
                    host_entry_delays.append(entry - previous[2])
                skipped += cycles - 1
                # Fixed refresh only. Estimate the first intervening vblank
                # without including any extra periods in telemetry samples.
                boundary = previous[2] + elapsed / cycles
                if cycles > 1:
                    gaps[key] = (boundary, entry, fields)
                else:
                    consecutive[key] = (stamp, entry, fields)
        previous = crtc, seq, stamp, fields
    if not periods:
        raise ValueError("no consecutive monotonic overview flips for this source output")
    periods.sort()

    def timestamp(fields, name):
        stamp = re.fullmatch(r"Some\((\d+)\)", fields.get(name, ""))
        return int(stamp[1]) if stamp else None

    def ready_margin(records):
        # Positive values mean the fence signalled before the first vblank.
        return distribution([
            round(boundary - stamp)
            for boundary, _, fields in records
            if (stamp := timestamp(fields, "render_ready_mono_us")) is not None
        ])

    def after_boundary(field):
        known = []
        for boundary, _, fields in gaps.values():
            stamp = timestamp(fields, field)
            if stamp is not None:
                known.append(stamp >= boundary)
        return {"at_or_after": sum(known), "missing": len(gaps) - len(known)}

    def completions(records):
        # KMS acceptance and GPU readiness can occur in either order.
        # Neither is a timestamp from the display engine's latch.
        for boundary, entry, fields in records:
            ready = timestamp(fields, "render_ready_mono_us")
            commit = timestamp(fields, "commit_mono_us")
            returned = timestamp(fields, "commit_return_mono_us")
            if (ready is not None and commit is not None and returned is not None
                    and entry <= commit <= returned):
                yield boundary - max(ready, returned), ready - returned

    gap_samples = list(completions(gaps.values()))
    single_samples = list(completions(consecutive.values()))
    gap_margins = [margin for margin, _ in gap_samples]
    host_to_commit = []
    ready_offset = []
    commit_duration, return_margin = [], []
    for boundary, entry, fields in gaps.values():
        commit = timestamp(fields, "commit_mono_us")
        if commit is None or commit < entry:
            continue
        host_to_commit.append(commit - entry)
        # GPU work can overlap host preparation. This signed offset is
        # relative to the start of KMS submission, not GPU execution time.
        ready = timestamp(fields, "render_ready_mono_us")
        if ready is not None:
            ready_offset.append(ready - commit)
        returned = timestamp(fields, "commit_return_mono_us")
        if returned is not None and returned >= commit:
            commit_duration.append(returned - commit)
            return_margin.append(boundary - returned)

    def work(records, samples):
        # The frame ID is process-wide. Query results arrive on slot reuse,
        # sometimes several flips after their matching submission.
        cpu, gpu_times, offsets = [], [], []
        batch_times, desktop_times, outside_desktop = [], [], []
        submit_margin, residual = [], []
        dispatch_offsets, dispatch_to_record, record_offsets = [], [], []
        dispatch_to_entry, draws = [], []
        dispatch_to_loop, wayland, prepare, input_queue, before_record = [], [], [], [], []
        for key, (boundary, entry, fields) in records.items():
            frame = key[0]
            if frame in desktop_draws:
                draws.append(desktop_draws[frame])
            previous_flip, previous_fields = preceding[key]
            dispatch = timestamp(previous_fields, "dispatch_mono_us")
            if dispatch is not None:
                dispatch_offsets.append(dispatch - previous_flip)
                dispatch_to_entry.append(entry - dispatch)
            ready = timestamp(fields, "render_ready_mono_us")
            if frame in gpu_stages["upload-batches"]:
                batch_times.append(gpu_stages["upload-batches"][frame])
            if frame in gpu_stages["desktop"]:
                desktop = gpu_stages["desktop"][frame]
                desktop_times.append(desktop)
                if frame in recorded_gpu:
                    outside_desktop.append(recorded_gpu[frame] - desktop)
            if frame in recorded_gpu:
                gpu_times.append(recorded_gpu[frame])
            if frame in submissions:
                start, end = submissions[frame]
                # A queued frame can already be in progress when the
                # preceding flip is dispatched. Preserve signed offsets.
                record_offsets.append(start - previous_flip)
                if dispatch is not None:
                    dispatch_to_record.append(start - dispatch)
                # Match the complete submission to one render iteration.
                # Every output in a multi-output pass can share its preparation.
                index = bisect_right(iteration_starts, start) - 1
                if index >= 0:
                    wake, served, prepared, render, done = iterations[index]
                    if render <= start and end <= done:
                        if dispatch is not None:
                            dispatch_to_loop.append(wake - dispatch)
                        wayland.append(served - wake)
                        prepare.append(prepared - served)
                        input_queue.append(render - prepared)
                        before_record.append(start - render)
                cpu.append(end - start)
                submit_margin.append(round(boundary - end))
                if ready is not None:
                    offsets.append(ready - end)
                    if frame in recorded_gpu:
                        # Pair before aggregating. GPU execution can start
                        # before submit returns, so this is signed, not a
                        # measurement of time spent waiting in a queue.
                        residual.append(ready - end - recorded_gpu[frame])
        return {
            "repaint": repaint_work(records, scopes, pixels),
            "missing_completion": len(records) - len(samples),
            "completion_margin": distribution([round(m) for m, _ in samples], (1, 5, 50, 95, 99)),
            "ready_minus_commit_return": distribution([delta for _, delta in samples]),
            "missing_gpu": len(records) - len(gpu_times),
            "missing_uploads": len(records) - len(batch_times),
            "gpu_upload_batches": distribution(batch_times),
            "missing_iterations": len(records) - len(wayland),
            "iteration_start_minus_previous_dispatch": distribution(dispatch_to_loop),
            "wayland_dispatch": distribution(wayland),
            "iteration_preparation": distribution(prepare),
            "input_and_queue": distribution(input_queue),
            "render_start_to_record": distribution(before_record),
            "previous_dispatch_minus_flip": distribution(dispatch_offsets),
            "host_entry_minus_previous_dispatch": distribution(dispatch_to_entry),
            "draw_desktop": distribution(draws),
            "record_start_minus_previous_dispatch": distribution(dispatch_to_record),
            "record_start_minus_previous_flip": distribution(record_offsets),
            "record_start_to_submit_return": distribution(cpu),
            "submit_return_margin": distribution(submit_margin),
            "gpu_recorded": distribution(gpu_times),
            "gpu_desktop": distribution(desktop_times),
            "gpu_recorded_minus_desktop": distribution(outside_desktop),
            "ready_minus_submit_return": distribution(offsets),
            "post_submit_residual": distribution(residual),
        }

    if i915 is not None:
        from overview_i915 import RefreshWindow, correlate
        # GPU queries arrive on later slot reuse. Keep the first refresh
        # window fixed even when the matching pass took multiple periods.
        windows = (
            RefreshWindow(preceding[key][0], boundary, missed, gpu_stages["desktop"].get(key[0]))
            for missed, records in ((False, consecutive), (True, gaps))
            for key, (boundary, _, _) in records.items()
        )
        extra["i915"] = correlate(i915, windows)
    return {
        **extra,
        "output": output,
        "matched_flips": matched,
        "unmatched_commits": len(pending),
        "intervals": len(periods),
        "intervening_vblanks": skipped,
        "gap_intervals": len(gaps),
        "gap_work": work(gaps, gap_samples),
        "single_cycle_work": work(consecutive, single_samples),
        # Lightweight traces preferentially sample gaps. Never infer rates
        # from a subset selected by the outcome we are measuring.
        "completion_bands": completion_bands(single_samples, gap_samples)
        if len(single_samples) + len(gap_samples) == len(periods) else None,
        "gap_host_entry_at_or_after_first_vblank": sum(
            entry >= boundary for boundary, entry, _ in gaps.values()
        ),
        "flip_to_host_entry": distribution(host_entry_delays),
        "single_cycle_ready_margin": ready_margin(consecutive.values()),
        "gap_ready_margin": ready_margin(gaps.values()),
        "gap_commit_start": after_boundary("commit_mono_us"),
        "gap_commit_duration": distribution(commit_duration),
        "gap_commit_return": {
            "at_or_after": sum(margin <= 0 for margin in return_margin),
            "missing_or_invalid": len(gaps) - len(return_margin),
        },
        "gap_both_early_margin": distribution([round(m) for m in gap_margins if m > 0]),
        "gap_host_to_commit": distribution(host_to_commit),
        "gap_ready_minus_commit": distribution(ready_offset),
        "gap_render_ready": after_boundary("render_ready_mono_us"),
        "p50_us": periods[math.ceil(len(periods) * 0.50) - 1],
        "p99_us": periods[math.ceil(len(periods) * 0.99) - 1],
        "max_us": periods[-1],
    }


def completion_bands(single, gaps):
    """Count outcomes by observed slack, with inclusive upper bounds in µs."""
    limits = (0, 250, 500, 750, 1000, 1500, 2000)
    bands = [
        {"upper_us": limit, "intervals": 0, "gap_intervals": 0,
         "fence_later": 0, "kms_return_later": 0, "tied": 0}
        for limit in (*limits, None)
    ]
    for samples, is_gap in ((single, False), (gaps, True)):
        for margin, delta in samples:
            band = bands[bisect_left(limits, margin)]
            band["intervals"] += 1
            band["gap_intervals"] += int(is_gap)
            later = "fence_later" if delta > 0 else "kms_return_later" if delta < 0 else "tied"
            band[later] += 1
    return bands


def distribution(values, percentiles=(50, 95, 99)):
    if not values:
        return None
    ordered = sorted(values)
    return {
        "samples": len(values),
        **{f"p{p}_us": ordered[math.ceil(len(values) * p / 100) - 1] for p in percentiles},
        "max_us": ordered[-1],
    }


def sampled_host_gaps(lines, connector, samples):
    """Correlate a same-machine host's sampled gaps without inferring causality."""
    gaps = set()
    first = last = None
    host = None
    for line in lines:
        frame = json.loads(line)["frame"]
        for flip in frame["output_flips"]:
            if flip["connector"] != connector or flip.get("flip_mono_us") is None:
                continue
            identity = frame["compositor_pid"], flip["crtc"]
            if host is not None and host != identity:
                raise ValueError("host process or CRTC changed during sampling")
            host = identity
            last = flip["flip_mono_us"]
            if first is None:
                first = last
            gap = flip.get("last_vblank_gap")
            if gap and gap.get("flip_mono_us") is not None and gap["vblanks"] > 1:
                # At fixed refresh only. A watch sample retains just the
                # latest gap. Repeated samples can carry the same timestamp.
                gaps.add(gap["flip_mono_us"] - gap["interval_us"] * (1 - 1 / gap["vblanks"]))
    if first is None or last < samples[0]["start"] or first > samples[-1]["start"] + samples[-1]["interval"]:
        raise ValueError("no overlapping monotonic host samples for this connector")
    boundaries = sorted(gaps)
    waits = [
        s for s in samples
        if s.get("event") == "done" and first <= s["arm"] <= s["receipt"] <= last
    ]
    matched = [
        s for s in waits
        if bisect_left(boundaries, s["receipt"]) > bisect_left(boundaries, s["arm"])
    ]
    return {
        "connector": connector,
        "covered_waits": len(waits),
        "waits_with_sampled_gap": len(matched),
        "long_waits_with_sampled_gap": sum(2 * s["interval"] > 3 * s["budget"] for s in matched),
    }


def render_pacing(lines, backend, last=None, host_stats=None, connector=None):
    """Pair consecutive moving frames and join delayed Vulkan queries by sample ID."""
    from collections import deque

    samples = deque(maxlen=last)
    gpu = {}
    previous = current = None
    extra = {}
    for line in profile_lines(lines, backend, extra):
        if "tessera::gpu_frame" in line and "stage=recorded " in line:
            fields = dict(re.findall(r"(\w+)=(\S+)", line))
            if fields["target"] == "union":
                gpu[fields["frame"]] = round(float(fields["gpu_ms"]) * 1000)
        elif "tessera::pacing" in line:
            fields = dict(re.findall(r"(\w+)=(\S+)", line))
            if "render_start_us" in fields:
                current = {"start": int(fields["render_start_us"])}
            elif fields.get("callback") == "arm" and current is not None:
                current["arm"] = int(fields["mono_us"])
            elif "callback" in fields and previous is not None and "arm" in previous:
                previous["event"] = fields["callback"]
                previous["receipt"] = int(fields["mono_us"])
        elif "tessera::cpu_frame" in line and current is not None:
            if "queries_us=" in line:
                current["frame"] = dict(re.findall(r"(\w+)=(\S+)", line))["frame"]
            elif "stage=submitted" in line:
                fields = dict(re.findall(r"(\w+)=(\S+)", line))
                moving = fields["continuing"] == "true" and 0 < float(fields["overview"]) < 1
                if moving and previous is not None:
                    interval = current["start"] - previous["start"]
                    if interval <= 0:
                        raise ValueError("non-monotonic render trace")
                    previous["interval"] = interval
                    samples.append(previous)
                current["cpu"] = int(fields["total_us"])
                current["budget"] = int(fields["budget_us"])
                previous = current if moving else None
                current = None
    if not samples:
        raise ValueError("no consecutive moving frames with CPU and pacing traces")
    if any("arm" in s for s in samples) != (backend == "nested"):
        raise ValueError("backend does not match frame callback trace")
    timed = [s for s in samples if s.get("frame") in gpu]
    long = [s for s in samples if 2 * s["interval"] > 3 * s["budget"]]
    report = {
        **extra,
        "backend": backend,
        "render_interval": distribution([s["interval"] for s in samples]),
        "long_intervals": len(long),
        "long_cpu_over_budget": sum(s["cpu"] > s["budget"] for s in long),
        "long_gpu_over_budget": sum(
            gpu[s["frame"]] > s["budget"] for s in long if s.get("frame") in gpu
        ),
        "long_missing_gpu": sum(s.get("frame") not in gpu for s in long),
        "cpu": distribution([s["cpu"] for s in samples]),
        "cpu_over_budget": sum(s["cpu"] > s["budget"] for s in samples),
        "gpu_recorded": distribution([gpu[s["frame"]] for s in timed]),
        "missing_gpu": len(samples) - len(timed),
        "gpu_over_budget": sum(gpu[s["frame"]] > s["budget"] for s in timed),
    }
    if backend == "nested":
        if host_stats is not None:
            report["host"] = sampled_host_gaps(host_stats, connector, samples)
        done = [s for s in samples if s.get("event") == "done"]
        long_done = [s for s in long if s.get("event") == "done"]
        report.update(
            long_callback_wait=distribution([s["receipt"] - s["arm"] for s in long_done]),
            long_callback_to_render=distribution(
                [s["start"] + s["interval"] - s["receipt"] for s in long_done]
            ),
            callback_wait=distribution([s["receipt"] - s["arm"] for s in done]),
            callback_to_render=distribution(
                [s["start"] + s["interval"] - s["receipt"] for s in done]
            ),
            callback_timeouts=sum(s.get("event") == "timeout" for s in samples),
            missing_callbacks=sum("event" not in s for s in samples),
            long_with_timeout=sum(s.get("event") == "timeout" for s in long),
        )
    return report


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("trace", type=argparse.FileType("r"))
    parser.add_argument("output", nargs="?", help="source connector for a native DRM trace")
    parser.add_argument("--backend", choices=("nested", "headless"))
    parser.add_argument("--require-gpu", action="store_true",
                        help="fail if any measured interval lacks a recorded GPU timestamp pair")
    parser.add_argument("--i915", type=argparse.FileType("r"),
                        help="same-session JSON lines from overview_i915.py")
    parser.add_argument("--require-iterations", action="store_true",
                        help="require a complete render iteration for every measured DRM interval")
    parser.add_argument("--require-completion", action="store_true",
                        help="require paired KMS return and fence times for every DRM interval")
    parser.add_argument("--require-uploads", action="store_true",
                        help="require upload batch timings for every measured DRM interval")
    parser.add_argument("--host-stats", type=argparse.FileType("r"), help="host frame-stats JSON lines")
    parser.add_argument("--connector", help="physical host connector for nested sampling")
    parser.add_argument("--last", type=int, help="limit render analysis to the last N intervals")
    args = parser.parse_args()
    if bool(args.output) == bool(args.backend):
        parser.error("specify either a DRM source connector or --backend")
    if args.i915 and args.backend:
        parser.error("--i915 requires a DRM source connector")
    if args.require_iterations and args.backend:
        parser.error("--require-iterations requires a DRM source connector")
    if args.require_completion and args.backend:
        parser.error("--require-completion requires a DRM source connector")
    if args.require_uploads and args.backend:
        parser.error("--require-uploads requires a DRM source connector")
    if args.last is not None and (not args.backend or args.last < 1):
        parser.error("--last requires a render backend and a positive interval count")
    if (args.host_stats or args.connector) and not (
        args.backend == "nested" and args.host_stats and args.connector
    ):
        parser.error("--host-stats and --connector require each other and --backend nested")
    try:
        if args.backend:
            result = render_pacing(args.trace, args.backend, args.last, args.host_stats, args.connector)
        else:
            result = measure(args.trace, args.output, i915=args.i915)
        if args.require_gpu:
            missing = result["missing_gpu"] if args.backend else sum(
                result[key]["missing_gpu"] for key in ("gap_work", "single_cycle_work")
            )
            if missing:
                parser.error(f"{missing} missing GPU samples. Enable tessera::gpu_frame=trace "
                             "and capture through frame slot reuse.")
        if args.require_iterations:
            missing = sum(result[key]["missing_iterations"] for key in ("gap_work", "single_cycle_work"))
            if missing:
                parser.error(f"{missing} unmatched render iterations. Enable tessera::flip_detail=trace "
                             "with tessera::scanout=trace and capture through submission.")
        if args.require_completion:
            missing = sum(result[key]["missing_completion"] for key in ("gap_work", "single_cycle_work"))
            if missing:
                parser.error(f"{missing} incomplete DRM intervals. Enable tessera::flip_detail=trace "
                             "with tessera::scanout=trace and verify render fence support.")
        if args.require_uploads:
            missing = sum(result[key]["missing_uploads"] for key in ("gap_work", "single_cycle_work"))
            if missing:
                parser.error(f"{missing} missing upload samples. Enable tessera::gpu_frame=trace "
                             "and capture through frame slot reuse.")
        print(json.dumps(result, indent=2))
    except (ValueError, KeyError) as error:
        parser.error(str(error))
