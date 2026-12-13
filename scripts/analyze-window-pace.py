#!/usr/bin/env python3
"""Join a window's Wayland feedback and DRM flips; check the Tessera reference workload."""

import argparse
from contextlib import nullcontext
import csv
import gzip
import json
from pathlib import Path
import re
import sys

from window_pace_trace import describe_shell_gaps, fields, interval_stats, messages


APP = re.compile(r'mono_ns=(\d+) window=(\d+) '
                 r'app="(?:\\.|[^"\\])*" surface=(\d+) generation=(\d+) event=(\w+) (.*)')
FEEDBACK_IDS = re.compile(r'\bfeedback_ids=\[([\d, ]*)\]')
COLUMNS = (
    "window surface feedback outcome attachment surface_commit_ns promote_ns acquire_ready "
    "feedback_ns sequence output frame pulse request_ns client_present_return_ns client_cpu_ns "
    "client_feedback_received_ns record_start_mono_us frame_submit_cpu_us submit_return_mono_us "
    "slot image_index damage_px repaint_px repaint_rects repaint_bbox_px output_px gpu_ms crtc "
    "flip_sequence commit_mono_us render_ready_mono_us flip_time_us output_interval_us "
    "surface_flip_interval_us acquire_hold_ns record_to_submit_us "
    "client_acquire_ns client_record_ns client_submit_ns client_present_ns "
    "assessment damage_causes input_damage target_damage repaint needs_present preview model "
    "upright_reset backdrop cpu_queries_us cpu_scene_us cpu_capture_us cpu_filter_us "
    "cpu_begin_us cpu_draw_us cpu_draw_desktop_us cpu_draw_chrome_us cpu_draw_overlays_us cpu_end_us cpu_transform_us cpu_markers_us "
    "client_host_record_ns client_present_result client_present_attempts "
    "output_vblanks render_ready_status flip_status flip_connector flip_clock dispatch_mono_us commit_generation generation"
).split()


def window_feedback(lines, window):
    pending = {}
    for message in messages(lines, "tessera::app_frame"):
        match = APP.match(message)
        if not match or int(match[2]) != window:
            continue
        stamp, surface, event, detail = int(match[1]), int(match[3]), match[5], match[6]
        data = fields(detail)
        if event in ("commit", "promote"):
            ids = FEEDBACK_IDS.search(detail)
            for value in re.findall(r"\d+", ids[1] if ids else ""):
                key = (surface, int(value))
                if event == "commit":
                    if key in pending:
                        raise ValueError(f"feedback {value} has two open commits on surface {surface}")
                    pending[key] = dict(surface_commit_ns=stamp, commit_generation=int(match[4]),
                                        attachment=data["attachment"])
                elif key in pending:
                    pending[key].update(promote_ns=stamp, acquire_ready=data["acquire_ready"])
                    if "held_ns" in data:
                        pending[key]["acquire_hold_ns"] = int(data["held_ns"])
        elif event in ("feedback", "discard"):
            feedback = int(data["feedback"])
            row = pending.pop((surface, feedback), {})
            row.update(window=window, surface=surface, feedback=feedback,
                       outcome=event, feedback_ns=stamp, generation=int(match[4]))
            if event == "feedback":
                output = re.search(r'\boutput=Some\("([^"]+)"\)', detail)
                row.update(sequence=int(data["sequence"]), output=output[1] if output else None,
                           frame=int(data["frame"]) or None)
            yield row


def optics_pulses(lines):
    """Each request ID is live until its terminal event. Thread rings dump separately."""
    if not re.fullmatch(r"# optics Wayland pacing v1 presentation_clock_id=1",
                        next(lines, "").strip()):
        raise ValueError("expected an Optics Wayland v1 CLOCK_MONOTONIC trace")
    events = []
    presents = {}
    for line in lines:
        if line.startswith("#") or not line.strip():
            continue
        _, stamp, pulse, event, detail = line.split(maxsplit=4)
        if event not in ("request", "present", "presented", "discarded"):
            continue
        stamp = int(stamp.split("=")[1])
        pulse = int(pulse.split("=")[1])
        data = fields(detail)
        if event == "present":
            stages = {f"client_{name}": int(data[name])
                      for name in ("acquire_ns", "record_ns", "submit_ns", "present_ns")}
            attempt = dict(client_present_return_ns=stamp, client_cpu_ns=sum(stages.values()), **stages)
            if "host_record_ns" in data:
                attempt["client_host_record_ns"] = int(data["host_record_ns"])
            if "result" in data:
                attempt["client_present_result"] = int(data["result"])
            presents.setdefault(pulse, []).append(attempt)
        else:
            events.append((stamp, pulse, event, data))
    pending = {}
    result = {}
    for stamp, pulse, event, data in sorted(events, key=lambda item: item[0]):
        feedback = int(data["feedback"])
        if event == "request":
            pending[feedback] = dict(pulse=pulse, request_ns=stamp)
            continue
        request = pending.pop(feedback, {})
        if event == "presented":
            wire_ns = int(data["seconds"]) * 1_000_000_000 + int(data["nanoseconds"])
            key = (feedback, int(data["sequence"]), wire_ns)
            row = dict(client_feedback_received_ns=stamp, **request)
            attempts = presents.get(request.get("pulse"), [])
            if attempts:
                row["client_present_attempts"] = len(attempts)
                # A retry can carry an outstanding grant. Attribute stages only
                # when there is one attempt or one identifiable successful one.
                candidates = attempts if len(attempts) == 1 else [
                    a for a in attempts if a.get("client_present_result") == 0
                ]
                if len(candidates) == 1:
                    row.update(candidates[0])
            result[key] = row
    return result


def optional_us(value):
    match = re.fullmatch(r"Some\((\d+)\)", value or "")
    return int(match[1]) if match else None


def physical_flip(frame, events, gaps):
    if not events:
        return {"flip_status": "missing"}
    if len(events) > 1:
        return {"flip_status": "ambiguous"}
    (connector, crtc, seq, stamp), detail = next(iter(events.items()))
    gap = gaps.get((frame, connector, crtc, seq), {})
    physical = dict(flip_status="observed", flip_connector=connector, flip_clock=detail.get("clock"), crtc=crtc, flip_sequence=seq, flip_time_us=stamp,
                    output_interval_us=optional_us(detail.get("interval_us")))
    if gap:
        physical["output_vblanks"] = int(gap["vblanks"])
    for key in ("commit_mono_us", "render_ready_mono_us", "render_ready_status", "dispatch_mono_us"):
        values = {source[key] for source in (detail, gap) if key in source}
        if len(values) > 1:
            raise ValueError(f"conflicting {key} on frame {frame}, CRTC {crtc}, sequence {seq}")
        if values:
            value = values.pop()
            physical[key] = value if key == "render_ready_status" else optional_us(value)
    if "render_ready_status" not in physical:
        if "render_ready_mono_us" not in physical:
            physical["render_ready_status"] = "not_recorded"
        else:
            sampled = physical["render_ready_mono_us"] is not None
            physical["render_ready_status"] = "signaled" if sampled else "unavailable"
    return physical


def frame_timings(lines, frame_outputs):
    timings = {frame: {} for frame in frame_outputs}
    flips = {}
    gaps = {}
    for message in messages(lines, "tessera::gpu_frame", "tessera::scanout"):
        data = fields(message)
        if "frame" not in data:
            continue
        frame = int(data["frame"])
        if "flip_time_us" in data:
            crtc, stamp = int(data["crtc"]), int(data["flip_time_us"])
            seq = int(data["flip_sequence"]) if "flip_sequence" in data else None
            if frame in timings:
                # Both trace targets can report the same kernel event.
                flip = flips.setdefault(frame, {}).setdefault((data.get("connector"), crtc, seq, stamp), {})
                for key in ("clock", "dispatch_mono_us", "interval_us", "commit_mono_us", "render_ready_mono_us", "render_ready_status"):
                    if key in data:
                        if key in flip and flip[key] != data[key]:
                            raise ValueError(f"conflicting {key} on frame {frame}, CRTC {crtc}, sequence {seq}")
                        flip[key] = data[key]
            continue
        if frame not in timings:
            continue
        timing = timings[frame]
        if "vblanks" in data:
            key = frame, data.get("connector"), int(data["crtc"]), int(data["flip_sequence"])
            if key in gaps and gaps[key] != data:
                raise ValueError(f"conflicting kernel gap records for {key}")
            gaps[key] = data
        elif data.get("stage") == "recorded":
            for name in ("record_start_mono_us", "slot", "image_index", "assessment",
                         "damage_px", "repaint_px", "repaint_rects", "repaint_bbox_px",
                         "output_px", "gpu_ms"):
                if name in data:
                    timing[name] = data[name]
        elif "submit_return_mono_us" in data:
            if "record_start_mono_us" in data:
                timing["record_start_mono_us"] = data["record_start_mono_us"]
            timing.update(submit_return_mono_us=int(data["submit_return_mono_us"]),
                          frame_submit_cpu_us=int(data["frame_submit_cpu_us"]))
    for frame, timing in timings.items():
        events = flips.get(frame, {})
        timing["outputs"] = {
            output: physical_flip(frame, {key: detail for key, detail in events.items()
                                          if key[0] in (None, output)}, gaps)
            for output in frame_outputs[frame]
        }
        if timing.get("record_start_mono_us") is not None and "submit_return_mono_us" in timing:
            elapsed = (timing["submit_return_mono_us"] - timing["frame_submit_cpu_us"]
                       - int(timing["record_start_mono_us"]))
            if elapsed >= 0:
                timing["record_to_submit_us"] = elapsed
    return timings


def cpu_timings(lines, timings):
    assessment = None
    causes = ""
    for message in messages(lines, "tessera::cpu_frame"):
        data = fields(message)
        if "assessed" in data:
            assessment = data["assessment"]
            causes = ",".join(key for key, value in data.items() if value == "true")
            if data.get("pending") in ("full", "area"):
                causes = ",".join(filter(None, (causes, "pending_" + data["pending"])))
            continue
        if "frame" not in data or (frame := int(data["frame"])) not in timings:
            continue
        timing = timings[frame]
        if "assessment" in data:
            if timing.setdefault("assessment", data["assessment"]) != data["assessment"]:
                raise ValueError(f"conflicting assessments on frame {frame}")
        if assessment is not None and assessment == timing.get("assessment"):
            timing["damage_causes"] = causes
        for key in ("input_damage", "target_damage", "repaint", "needs_present", "preview",
                    "model", "upright_reset", "backdrop"):
            if key in data:
                timing[key] = data[key]
        for stage in ("queries", "scene", "capture", "filter", "begin", "draw", "end",
                      "transform", "markers", "draw_desktop", "draw_chrome", "draw_overlays"):
            field = stage + "_us"
            if field in data:
                timing["cpu_" + field] = int(data[field])


def join(log, window, optics=None):
    rows = list(window_feedback(log, window))
    log.seek(0)
    frame_outputs = {}
    for row in rows:
        if row.get("frame"):
            frame_outputs.setdefault(row["frame"], set()).add(row["output"])
    timings = frame_timings(log, frame_outputs)
    log.seek(0)
    cpu_timings(log, timings)
    pulses = optics_pulses(optics) if optics is not None else {}
    previous = {}
    for row in rows:
        if row["outcome"] == "feedback":
            row.update(pulses.get((row["feedback"], row["sequence"], row["feedback_ns"]), {}))
            timing = timings.get(row["frame"], {"flip_status": "no_frame"})
            row.update({k: v for k, v in timing.items() if k != "outputs"})
            row.update(timing.get("outputs", {}).get(row["output"], {}))
            surface = row["surface"]
            if "crtc" in row:
                output, stamp = (row["output"], row["crtc"]), row["flip_time_us"]
                last = previous.get(surface)
                if last and last[0] == output and stamp > last[1]:
                    row["surface_flip_interval_us"] = stamp - last[1]
                if not last or last[0] != output or stamp > last[1]:
                    previous[surface] = (output, stamp)
            else:
                previous.pop(surface, None)
        yield row


def reference_capture(client, refresh_mhz):
    header = json.loads(next(client, "{}"))
    if (header.get("format"), header.get("app_id"), header.get("clock_id")) != (
        "tessera-window-pace-v1", "org.tessera.WindowPace", 1
    ):
        raise ValueError("expected a CLOCK_MONOTONIC Tessera reference capture")
    samples = [json.loads(line) for line in client]
    if len(samples) != header["frames"] or not 2 <= len(samples) < 2**20:
        raise ValueError(f"incomplete reference capture: {len(samples)} of {header['frames']} frame records")
    if header.get("submitted", len(samples)) != len(samples) or header.get("completed", len(samples)) != len(samples):
        raise ValueError("reference client stopped with outstanding frames")
    stall = header["stall_at"]
    if stall is not None and not 2 <= stall <= len(samples):
        raise ValueError("invalid injected stall position")
    for serial, sample in enumerate(samples, 1):
        if serial != sample["serial"] or sample["feedback_ns"] is None:
            raise ValueError(f"missing, discarded, or out-of-order client frame {serial}")
        if not 0 < sample["trigger_ns"] <= sample["commit_ns"] <= sample["feedback_ns"] <= sample["received_ns"]:
            raise ValueError(f"inconsistent monotonic timestamps for frame {serial}")
        if stall == serial and sample["commit_ns"] - sample["trigger_ns"] < 25_000_000:
            raise ValueError(f"declared delay missing from the client timeline at frame {serial}")
        if abs(sample["refresh_ns"] * refresh_mhz - 10**12) > 10**10:
            raise ValueError(f"frame {serial} does not report the requested fixed refresh rate")
    return header, samples


def feedback_key(row):
    return row["feedback_ns"], row["sequence"], row["feedback"]


def reference_window(log, header, first):
    # Wayland object IDs are per client and are reused. Match the first actual
    # terminal event before selecting a Tessera window for the rest of the run.
    windows = set()
    for message in messages(log, "tessera::app_frame"):
        if f' app="{header["app_id"]}" ' not in message:
            continue
        match = APP.match(message)
        if not match or int(match[3]) != header["surface"] or match[5] != "feedback":
            continue
        data = fields(match[6])
        if (int(match[1]), int(data["sequence"]), int(data["feedback"])) == feedback_key(first):
            windows.add(int(match[2]))
    if len(windows) != 1:
        raise ValueError("could not identify one reference window from its own feedback")
    return windows.pop()


CPU_STAGES = ("queries", "scene", "capture", "filter", "begin", "draw", "end", "transform", "markers")
ALWAYS_FORBIDDEN_CAUSES = ("chrome_dirty", "outputs")
STEADY_FORBIDDEN_CAUSES = ("forced",)


def percentile(ordered, num, den):
    return ordered[min(len(ordered) - 1, (len(ordered) * num - 1) // den)]


def summarize_frame_telemetry(rows):
    gpu_ms = sorted(float(row["gpu_ms"]) for row in rows if "gpu_ms" in row)
    cpu_us = sorted(
        sum(row.get("cpu_" + stage + "_us", 0) for stage in CPU_STAGES)
        for row in rows
        if any("cpu_" + stage + "_us" in row for stage in CPU_STAGES)
    )
    repaint_px = [int(row["repaint_px"]) for row in rows if "repaint_px" in row]
    bbox_px = [int(row["repaint_bbox_px"]) for row in rows if "repaint_bbox_px" in row]
    output_px = next((int(row["output_px"]) for row in rows if "output_px" in row), None)
    full_repaint_frames = sum(1 for row in rows if row.get("repaint") == "full")
    causes = {}
    for row in rows:
        row_causes = {c for c in row.get("damage_causes", "").split(",") if c}
        for key in (*ALWAYS_FORBIDDEN_CAUSES, *STEADY_FORBIDDEN_CAUSES):
            if key in row_causes:
                causes[key] = causes.get(key, 0) + 1
    return dict(
        gpu_samples=len(gpu_ms),
        gpu_p99_ms=round(percentile(gpu_ms, 99, 100), 3) if gpu_ms else None,
        gpu_max_ms=round(gpu_ms[-1], 3) if gpu_ms else None,
        cpu_samples=len(cpu_us),
        cpu_p99_us=percentile(cpu_us, 99, 100) if cpu_us else None,
        cpu_max_us=cpu_us[-1] if cpu_us else None,
        repaint_max_px=max(repaint_px) if repaint_px else None,
        repaint_bbox_max_px=max(bbox_px) if bbox_px else None,
        output_px=output_px,
        full_repaint_frames=full_repaint_frames,
        spurious_causes=causes,
    )


def evaluate_detail_budgets(telemetry, refresh_mhz, *, allow_full_repaints=False):
    period_ms = 1_000_000.0 / refresh_mhz
    gpu_p99_budget_ms = round(0.50 * period_ms, 3)
    gpu_max_budget_ms = round(0.75 * period_ms, 3)
    cpu_max_budget_us = int(0.40 * period_ms * 1000)
    violations = []
    if telemetry["gpu_samples"] == 0:
        violations.append("missing tessera::gpu_frame detail samples")
    else:
        if telemetry["gpu_p99_ms"] > gpu_p99_budget_ms:
            violations.append(
                f"gpu_p99_ms {telemetry['gpu_p99_ms']:.3f} exceeds {gpu_p99_budget_ms:.3f} ms budget (50% of refresh)"
            )
        if telemetry["gpu_max_ms"] > gpu_max_budget_ms:
            violations.append(
                f"gpu_max_ms {telemetry['gpu_max_ms']:.3f} exceeds {gpu_max_budget_ms:.3f} ms budget (75% of refresh)"
            )
    if telemetry["cpu_samples"] == 0:
        violations.append("missing tessera::cpu_frame detail samples")
    elif telemetry["cpu_max_us"] > cpu_max_budget_us:
        violations.append(
            f"cpu_max_us {telemetry['cpu_max_us']} exceeds {cpu_max_budget_us} us budget (40% of refresh)"
        )
    if not allow_full_repaints:
        if telemetry["full_repaint_frames"] > 0:
            violations.append(
                f"unexpected full-output repaints during steady-state window updates: {telemetry['full_repaint_frames']}"
            )
        output_px = telemetry["output_px"]
        repaint_max_px = telemetry["repaint_max_px"]
        if output_px and repaint_max_px is not None and repaint_max_px * 4 > output_px:
            pct = 100.0 * repaint_max_px / output_px
            violations.append(
                f"repaint_max_px {repaint_max_px} ({pct:.1f}% of {output_px}) exceeds 25% partial-damage budget"
            )
    forbidden = (
        ALWAYS_FORBIDDEN_CAUSES
        if allow_full_repaints
        else (*ALWAYS_FORBIDDEN_CAUSES, *STEADY_FORBIDDEN_CAUSES)
    )
    bad_causes = {k: v for k, v in telemetry["spurious_causes"].items() if k in forbidden}
    if bad_causes:
        violations.append(
            f"spurious full-damage causes during reference run: {bad_causes}"
        )
    return violations


def check_reference(log, client, connector, refresh_mhz, *, wayland_only=False,
                    check_budgets=False, allow_full_repaints=False):
    header, samples = reference_capture(client, refresh_mhz)
    window = reference_window(log, header, samples[0])
    log.seek(0)
    rows = [r for r in join(log, window) if r["surface"] == header["surface"]]
    if len(rows) != len(samples):
        raise ValueError("the server and client disagree on the number of terminal events")
    for sample, row in zip(samples, rows):
        serial = sample["serial"]
        if (row["outcome"] != "feedback" or row.get("attachment") != "buffer"
                or feedback_key(row) != feedback_key(sample)
                or not sample["commit_ns"] <= row["surface_commit_ns"] <= row["feedback_ns"]):
            raise ValueError(f"frame {serial} does not match its server buffer commit and feedback")
        if (row["generation"] != (row["commit_generation"] + 1) % 2**64
                or serial > 1 and row["commit_generation"] != rows[serial - 2]["generation"]):
            raise ValueError(f"frame {serial} does not carry its next buffer generation")
    # A reused feedback object does not prove that the next draw was granted.
    # This client requests exactly one visible callback until its last picture.
    log.seek(0)
    grants = []
    for message in messages(log, "tessera::app_frame"):
        match = APP.match(message)
        if (match and int(match[2]) == window and int(match[3]) == header["surface"]
                and match[5] == "callback"):
            data = fields(match[6])
            if data.get("visible") != "true" or data.get("count") != "1":
                raise ValueError("expected a single visible frame callback")
            grants.append((int(match[1]), int(match[4])))
    if len(grants) != len(rows) - 1:
        raise ValueError("missing or extra visible frame callbacks")
    for row, following, (grant, generation) in zip(rows, samples[1:], grants):
        if generation != row["generation"] or not row["surface_commit_ns"] <= grant <= following["trigger_ns"]:
            raise ValueError(f"frame {following['serial']} lacks its matching visible callback")
    if wayland_only:
        return dict(scope="wayland", window=window, surface=header["surface"], frames=len(rows),
                    first_generation=rows[0]["generation"], last_generation=rows[-1]["generation"])
    stamps = []
    gaps = []
    missed = 0
    for sample, row in zip(samples, rows):
        serial = sample["serial"]
        if (row["output"] != connector or row["flip_status"] != "observed"
                or row["flip_sequence"] is None or not 0 <= row["flip_sequence"] < 2**32
                or row["crtc"] != rows[0]["crtc"]):
            raise ValueError(f"frame {serial} lacks an unambiguous kernel flip on {connector}")
        if not (row.get("flip_connector") == connector and row.get("flip_clock") == "monotonic"):
            raise ValueError(f"frame {serial} lacks physical connector or monotonic clock evidence")
        stamp = row["flip_time_us"] * 1000
        if row["flip_time_us"] < row["surface_commit_ns"] // 1000:
            raise ValueError(f"frame {serial} flipped before its buffer was committed")
        kms_commit = row.get("commit_mono_us")
        if kms_commit is not None and not row["surface_commit_ns"] // 1000 <= kms_commit <= row["flip_time_us"]:
            raise ValueError(f"frame {serial} has an inconsistent KMS commit timestamp")
        stamps.append(stamp)
        if serial == 1:
            continue
        last = rows[serial - 2]
        elapsed = stamp - stamps[-2]
        # Linux DRM event sequence is an unsigned 32-bit vblank count.
        slots = (row["flip_sequence"] - last["flip_sequence"]) % 2**32
        if not 0 < slots < 2**31 or elapsed <= 0:
            raise ValueError(f"frame {serial} lacks its own later physical refresh")
        missed += slots - 1
        if slots == 1 and 2 * elapsed * refresh_mhz <= 3 * 10**12:
            continue
        gap = dict(serial=serial, frame=row["frame"], previous_frame=last["frame"],
                   start_ns=stamps[-2], end_ns=stamp,
                   previous_flip_sequence=last["flip_sequence"], flip_sequence=row["flip_sequence"],
                   slots=slots, interval_ns=elapsed)
        if serial == header["stall_at"]:
            # At fixed refresh the deliberately held commit must span every
            # missed vblank, including the last one before the actual flip.
            gap["injection_covers_missed_slots"] = (slots > 1
                and (sample["trigger_ns"] - stamps[-2]) * slots < elapsed
                and (sample["commit_ns"] - stamps[-2]) * slots > (slots - 1) * elapsed)
        baseline = last["flip_time_us"]
        times = dict(previous_flip_dispatch=last.get("dispatch_mono_us"), submit_return=row.get("submit_return_mono_us"),
                     trigger=sample["trigger_ns"] // 1000, client_commit=sample["commit_ns"] // 1000,
                     surface_commit=row["surface_commit_ns"] // 1000,
                     kms_commit=row.get("commit_mono_us"), render_ready=row.get("render_ready_mono_us"))
        if row.get("record_start_mono_us") is not None:
            times["record_start"] = int(row["record_start_mono_us"])
        gap["from_previous_flip_us"] = {k: v - baseline for k, v in times.items() if v is not None}
        gap.update({k: v for k, v in row.items() if k.startswith("cpu_") or k in (
            "render_ready_status", "record_to_submit_us", "frame_submit_cpu_us", "damage_causes",
            "damage_px", "repaint_px", "repaint_rects", "repaint_bbox_px", "gpu_ms")})
        gaps.append(gap)
    wallpaper = []
    initial_wallpaper = None
    latest_install = -1
    log.seek(0)
    for message in messages(log, "tessera::cpu_frame", "tessera::wallpaper"):
        prefix, separator, source = message.partition(" source=")
        data = fields(prefix)
        stage = data.get("stage")
        if stage not in ("wallpaper_activate", "wallpaper_upload"):
            continue
        start_ns, end_ns = int(data["start_ns"]), int(data["end_ns"])
        if end_ns < start_ns:
            raise ValueError(f"reversed {stage} interval")
        detail = (dict(installed=data["installed"] == "true") if stage == "wallpaper_activate"
                  else dict(thread=data["thread"], transport=data.get("transport")))
        if stage == "wallpaper_activate" and separator:
            detail["source"] = json.loads(source)
        if detail.get("installed") and end_ns <= stamps[0] and end_ns > latest_install:
            initial_wallpaper = detail.get("source")
            latest_install = end_ns
        if start_ns >= stamps[-1] or end_ns <= stamps[0]:
            continue
        if stage == "wallpaper_upload" and "success" in data:
            detail.update(success=data["success"] == "true", imported=int(data["imported"]),
                          managed=int(data["managed"]))
        wallpaper.append(dict(stage=stage, start_ns=start_ns, end_ns=end_ns, **detail))
        for gap in gaps:
            before, after = stamps[gap["serial"] - 2:gap["serial"]]
            if start_ns < after and end_ns > before:
                key = "wallpaper_activations" if stage == "wallpaper_activate" else "wallpaper_uploads"
                gap.setdefault(key, []).append(dict(start_from_previous_flip_us=(start_ns - before) // 1000,
                    end_from_previous_flip_us=(end_ns - before) // 1000,
                    duration_us=(end_ns - start_ns) // 1000, **detail))
    # Panel feedback only counts on a frame independently joined to the
    # reference window's physical output.
    log.seek(0)
    window_frames = {row["frame"] for row in rows}
    panel_frames = set()
    for message in messages(log, "tessera::scanout"):
        if "shell_panel=true" in message:
            data = fields(message)
            if data.get("output") == f'Some("{connector}")' and "feedback_ns" in data:
                panel_frames.add(int(data["frame"]))
    log.seek(0)
    shell_spans = describe_shell_gaps(log, gaps)
    periods = len(stamps) - 1 + missed
    if abs((stamps[-1] - stamps[0]) * refresh_mhz - periods * 10**12) > periods * 10**10:
        raise ValueError("physical vblank rate disagrees with the requested fixed refresh rate")
    stats = interval_stats(stamps, stamps[0], stamps[-1] + 1, refresh_mhz)
    telemetry = summarize_frame_telemetry(rows)
    budget_violations = (
        evaluate_detail_budgets(telemetry, refresh_mhz, allow_full_repaints=allow_full_repaints)
        if check_budgets else []
    )
    return dict(scope="physical", window=window, surface=header["surface"], connector=connector, crtc=rows[0]["crtc"],
                refresh_mhz=refresh_mhz, frames=len(rows), missed_slots=missed, stall_at=header["stall_at"],
                output_evidence="kernel_connector",
                shell_panel_frames=len(panel_frames & window_frames), shell_stage_records=shell_spans,
                first_flip_ns=stamps[0], last_flip_ns=stamps[-1], wallpaper=wallpaper,
                wallpaper_at_first_flip=initial_wallpaper, visible_callbacks=len(grants),
                map_trigger_to_first_flip_ns=stamps[0] - samples[0]["trigger_ns"],
                p99_ns=stats["p99_ns"], p999_ns=stats["p999_ns"], max_ns=stats["max_ns"],
                intervals=stats["intervals"], telemetry=telemetry,
                budget_violations=budget_violations, gaps=gaps,
                passed=not gaps and not budget_violations)


def open_trace(path, **kwargs):
    return gzip.open(path, "rt", **kwargs) if path.suffix == ".gz" else path.open(**kwargs)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("log", type=Path, help="trace from one Tessera process")
    mode = parser.add_mutually_exclusive_group(required=True)
    mode.add_argument("--window", type=int, help="Tessera window ID for a per-frame CSV")
    mode.add_argument("--reference", type=Path, help="check every numbered frame in a reference-client JSONL")
    parser.add_argument("--connector", help="expected physical connector for the reference check")
    parser.add_argument("--refresh-mhz", type=int, help="expected fixed refresh in millihertz")
    parser.add_argument("--wayland-only", action="store_true", help="verify buffer generations and wire feedback on a private display")
    parser.add_argument("--check-budgets", action="store_true", help="enforce refresh-proportional GPU/CPU/damage budgets on detail traces")
    parser.add_argument("--allow-full-repaints", action="store_true", help="allow intentional full-output repaints (e.g. wallpaper-change run)")
    parser.add_argument("--optics", type=Path, help="native trace from the matching client")
    args = parser.parse_args()
    try:
        if args.wayland_only and (not args.reference or args.connector or args.check_budgets):
            parser.error("--wayland-only requires --reference and excludes physical --connector and --check-budgets")
        if args.reference:
            if (not args.connector and not args.wayland_only or not args.refresh_mhz
                    or args.refresh_mhz < 1 or args.optics):
                parser.error("--reference requires a positive --refresh-mhz and either --connector or --wayland-only")
            with open_trace(args.log, errors="replace") as log, open_trace(args.reference) as client:
                report = check_reference(
                    log, client, args.connector, args.refresh_mhz,
                    wayland_only=args.wayland_only,
                    check_budgets=args.check_budgets,
                    allow_full_repaints=args.allow_full_repaints,
                )
            print(json.dumps(report, indent=2))
            return 0 if args.wayland_only or report["passed"] else 1
        writer = csv.DictWriter(sys.stdout, fieldnames=COLUMNS)
        with open_trace(args.log, errors="replace") as log, (
            open_trace(args.optics) if args.optics else nullcontext()
        ) as optics:
            rows = join(log, args.window, optics)
            first = next(rows, None)
            if first is None:
                parser.exit(1, f"no terminal app_frame events for window {args.window}\n")
            writer.writeheader()
            writer.writerow(first)
            writer.writerows(rows)
    except (ValueError, KeyError, TypeError, OSError) as error:
        parser.exit(2, f"Incomplete pacing capture: {error}\n")


if __name__ == "__main__":
    sys.exit(main())
