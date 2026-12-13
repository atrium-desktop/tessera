#!/usr/bin/env python3
"""Capture short Tessera reference-client runs on a logged-in spare VT."""

import argparse
from contextlib import ExitStack, contextmanager
import gzip
import hashlib
import json
import os
from pathlib import Path
import signal
import socket
import struct
import subprocess
import sys
import tempfile
import time

from lib import build
from window_pace_trace import fields, messages


ACTIVE_TTY = Path("/sys/class/tty/tty0/active")
ROOT = Path(__file__).resolve().parents[1]


def loginctl(*args):
    return subprocess.check_output(["loginctl", *args], text=True, timeout=4).strip()


def active_session():
    return loginctl("show-seat", "seat0", "-p", "ActiveSession", "--value")


def tty_session(vt):
    sessions = []
    for line in loginctl("list-sessions", "--no-legend").splitlines():
        session = line.split()[0]
        properties = dict(item.split("=", 1) for item in loginctl(
            "show-session", session, "-p", "User", "-p", "Seat", "-p", "TTY", "-p", "Type"
        ).splitlines())
        if (properties["User"], properties["Seat"], properties["TTY"], properties["Type"]) == (
            str(os.getuid()), "seat0", f"tty{vt}", "tty"
        ):
            sessions.append(session)
    if len(sessions) != 1:
        raise RuntimeError(f"expected one login for uid {os.getuid()} on tty{vt}, found {sessions}")
    return sessions[0]


def stop_group(process):
    try:
        os.killpg(process.pid, signal.SIGTERM)
        process.wait(timeout=2)
    except ProcessLookupError:
        process.wait()
    except subprocess.TimeoutExpired:
        os.killpg(process.pid, signal.SIGKILL)
        process.wait(timeout=2)


def wait_for(check, timeout, failure):
    deadline = time.monotonic() + timeout
    while not (result := check()):
        if time.monotonic() >= deadline:
            raise RuntimeError(failure)
        time.sleep(0.025)
    return result


@contextmanager
def active_vt(session, target, report_path):
    prior = active_session()
    if not prior:
        raise RuntimeError("could not identify the session to restore")
    managed = os.environ.get("TESSERA_DEV_LOGIND_SESSION")
    if managed and (prior != session or managed != session):
        raise RuntimeError("managed test VT is no longer active")
    if prior != session and loginctl("show-session", session, "-p", "IdleHint", "--value") != "yes":
        raise RuntimeError("refusing to switch to a busy VT")
    started = time.monotonic()
    try:
        if prior != session:
            loginctl("activate", session)
        wait_for(lambda: ACTIVE_TTY.read_text().strip() == target, 3, f"{target} did not activate")
        yield
    finally:
        # Respect a user who switched to another VT during the capture.
        if prior != session and active_session() == session:
            loginctl("activate", prior)
            wait_for(lambda: active_session() == prior, 3, "previous session did not reactivate")
        report_path.write_text(json.dumps(dict(
            original=prior, capture=session, final=active_session(), tty=ACTIVE_TTY.read_text().strip(),
            occupied_s=round(time.monotonic() - started, 3),
        )) + "\n")


def workload(runs, frames, reload_wallpaper, control):
    if not 2 <= frames < 2**20 or runs < 1:
        raise ValueError("invalid run or frame count")
    windows = [(f"normal-{i+1}", None) for i in range(runs)]
    if reload_wallpaper:
        windows.append(("wallpaper-change", None))
    if control:
        windows.append(("stall", max(2, frames // 2)))
    return windows


def capture(args):
    compositor, client = (args.bin_dir.resolve() / name for name in ("tessera", "tessera-window-pace"))
    for binary in (compositor, client, compositor.with_name("tessera-shell")):
        if not os.access(binary, os.X_OK):
            raise RuntimeError(f"build {binary} before taking the VT")
    session = tty_session(args.vt)
    dest = args.capture_dir.resolve()
    target = f"tty{args.vt}"
    wallpaper = args.wallpaper.resolve(strict=True) if args.wallpaper else None
    reload_wallpaper = args.reload_wallpaper.resolve(strict=True) if args.reload_wallpaper else None
    if reload_wallpaper and reload_wallpaper == wallpaper:
        raise ValueError("use a different path for the live wallpaper change")
    launches = {}
    manifest = dict(format="tessera-window-pace-run-v2", vt=args.vt, frames=args.frames,
                    runs=args.runs, control=args.control, detail=args.detail, connector=args.connector,
                    refresh_mhz=args.refresh_mhz, kernel=os.uname().release,
                    boot_id=Path("/proc/sys/kernel/random/boot_id").read_text().strip(),
                    wallpaper=str(wallpaper) if wallpaper else None,
                    reload_wallpaper=str(reload_wallpaper) if reload_wallpaper else None)
    (dest / "run.json").write_text(json.dumps(manifest, indent=2) + "\n")
    with tempfile.TemporaryDirectory(prefix="twp-") as scratch, ExitStack() as cleanup:
        # Hold the executable inodes across the run. Reading them to compute a
        # hash before exec would warm the page cache under a cold-start test.
        files = {name: cleanup.enter_context(path.open("rb")) for name, path in (
            ("compositor", compositor), ("client", client), ("shell", compositor.with_name("tessera-shell")))}
        native = {}
        def fingerprints():
            for key, f in files.items():
                manifest[key + "_sha256"] = hashlib.file_digest(f, "sha256").hexdigest()
            manifest["native_libraries"] = {path: hashlib.file_digest(f, "sha256").hexdigest()
                                            for path, f in native.items()}
            (dest / "run.json").write_text(json.dumps(manifest, indent=2) + "\n")
        # Fingerprint after VT restoration, while all retained handles are live.
        with_native = cleanup.enter_context(ExitStack())
        cleanup.callback(fingerprints)
        cleanup.callback(lambda: (dest / "launches.json").write_text(json.dumps(launches, indent=2) + "\n"))
        env = os.environ.copy()
        for key in ("WAYLAND_DISPLAY", "WAYLAND_SOCKET", "DISPLAY", "DBUS_SESSION_BUS_ADDRESS",
                    "TESSERA_PREVIEW", "TESSERA_WALLPAPER", "TESSERA_WALLPAPER_MODEL",
                    "LD_PRELOAD", "NOTIFY_SOCKET", "LISTEN_FDS", "LISTEN_PID"):
            env.pop(key, None)
        for kind in ("RUNTIME", "CONFIG", "DATA", "STATE", "CACHE"):
            directory = Path(scratch) / kind.lower()
            directory.mkdir(mode=0o700)
            env["XDG_RUNTIME_DIR" if kind == "RUNTIME" else f"XDG_{kind}_HOME"] = str(directory)
        runtime = Path(env["XDG_RUNTIME_DIR"])
        config = Path(env["XDG_CONFIG_HOME"]) / "tessera"
        config.mkdir()
        def set_wallpaper(source):
            temp = config / "config.next"
            temp.write_text('schema_version = 2\n[ipc.scope_executables]\ntessera-owner-admin = ['
                            + json.dumps(str(compositor)) + ']\n'
                            + ('[wallpaper]\nsource = ' + json.dumps(str(source)) + '\n' if source else ''))
            temp.replace(config / "config.toml")
        set_wallpaper(wallpaper)
        env.update(XDG_SESSION_ID=session, XDG_SEAT="seat0", XDG_VTNR=str(args.vt),
                   XDG_SESSION_TYPE="tty", LIBSEAT_BACKEND="logind", TESSERA_BACKEND="drm",
                   TESSERA_IPC_SOCKET=str(runtime / "tessera.sock"), TESSERA_LOG_FORMAT="json",
                   RUST_LOG="info,tessera::app_frame=trace,tessera::scanout=trace,tessera::wallpaper=trace",
                   PATH=str(compositor.parent) + os.pathsep + env["PATH"])
        if args.detail:
            env["RUST_LOG"] += (",tessera::cpu_frame=trace,tessera::gpu_frame=trace,tessera.damage.upload=trace,"
                                "tessera::shell_frame=trace,tessera::runtime::wallpaper_loader=debug,"
                                "tessera::runtime::event_loop=debug")
        cleanup.enter_context(active_vt(session, target, dest / "seat.json"))
        with (dest / "compositor.log").open("w") as log:
            launches["desktop"] = time.monotonic_ns()
            desktop = subprocess.Popen(["dbus-run-session", "--", compositor], env=env,
                                       stdout=log, stderr=subprocess.STDOUT, start_new_session=True)
        cleanup.callback(stop_group, desktop)

        def check_desktop():
            if desktop.poll() is not None or ACTIVE_TTY.read_text().strip() != target:
                raise RuntimeError(f"lost the test compositor or {target}; see {dest}/compositor.log")

        def socket_ready():
            check_desktop()
            return next((p for p in runtime.glob("wayland-*") if p.is_socket()), None)

        env["WAYLAND_DISPLAY"] = wait_for(socket_ready, 5, "no isolated Wayland socket").name
        runs = workload(args.runs, args.frames, reload_wallpaper, args.control)
        for name, stall in runs:
            cmd = [client, "--frames", str(args.frames)]
            if stall:
                cmd.extend(["--stall-at", str(stall)])
            with (dest / f"{name}.jsonl").open("w") as out, (dest / f"{name}.stderr").open("w") as err:
                launches[name] = time.monotonic_ns()
                process = subprocess.Popen(cmd, env=env, stdout=out, stderr=err, start_new_session=True)
                try:
                    def finished():
                        check_desktop()
                        if (name == "wallpaper-change" and "reload" not in launches
                                and time.monotonic_ns() - launches[name] >= 100_000_000):
                            launches["reload"] = time.monotonic_ns()
                            set_wallpaper(reload_wallpaper)
                        return process.poll() is not None
                    wait_for(finished, 5 + 1.5 * args.frames * 1000 / args.refresh_mhz,
                             f"{name} timed out before final feedback")
                    if process.returncode:
                        raise RuntimeError(f"{name} exited {process.returncode}; see {dest}/{name}.stderr")
                finally:
                    if process.poll() is None:
                        # Disconnect the private display first so the probe can
                        # dump submitted frames and any outstanding feedback.
                        stop_group(desktop)
                        try:
                            process.wait(timeout=1)
                        except subprocess.TimeoutExpired:
                            stop_group(process)
        # Client feedback can precede scanout. Leave the compositor alive to
        # drain the final DRM event; the offline check requires its exact flip.
        time.sleep(max(0.1, 2_000 / args.refresh_mhz))
        check_desktop()
        # Read the production IPC snapshot after the workload so querying host
        # metrics cannot change any measured interval.
        with (dest / "frame-stats.json").open("w") as out, (dest / "frame-stats.stderr").open("w") as err:
            subprocess.run([compositor, "--json", "system", "frame-stats"], env=env, stdout=out,
                           stderr=err, check=True, timeout=4)
        # SO_PEERCRED identifies the compositor that served the private IPC
        # endpoint. Record its actual mapped graphics stack, including local
        # builds with the same soname, after the last measured frame.
        with socket.socket(socket.AF_UNIX, socket.SOCK_STREAM) as peer:
            peer.connect(env["TESSERA_IPC_SOCKET"])
            pid, _, _ = struct.unpack("3i", peer.getsockopt(socket.SOL_SOCKET, socket.SO_PEERCRED, struct.calcsize("3i")))
        for line in Path(f"/proc/{pid}/maps").read_text().splitlines():
            fields_ = line.split(None, 5)
            if len(fields_) == 6 and fields_[2] == "00000000":
                path = fields_[5]
                if path not in native and Path(path).name.startswith(("liboptics_", "libvulkan")):
                    native[path] = with_native.enter_context(Path(path).open("rb"))
        check_desktop()
    return dest


def evidence_path(dest, name):
    raw = dest / name
    return raw if raw.is_file() else dest / (name + ".gz")


def snapshot_matches(log, output, crtc):
    if output["crtc"] != crtc or output.get("flip_mono_us") is None:
        return False
    previous = retained_gap = None
    with (gzip.open(log, "rt") if log.suffix == ".gz" else log.open()) as stream:
        for message in messages(stream, "tessera::scanout"):
            data = fields(message)
            if (data.get("connector") != output["connector"] or data.get("clock") != "monotonic"
                    or data.get("crtc") != str(crtc) or "flip_time_us" not in data):
                continue
            seq, time_us = int(data["flip_sequence"]), int(data["flip_time_us"])
            if previous is not None:
                distance = (seq - previous[0]) % 2**32
                elapsed = time_us - previous[1]
                if elapsed <= 0 or not 0 < distance < 2**31 or data.get("interval_us") == "None":
                    retained_gap = None
                elif distance > 1:
                    retained_gap = dict(sequence=seq, vblanks=distance, interval_us=elapsed, flip_mono_us=time_us)
            if (seq, time_us) == (output["sequence"], output["flip_mono_us"]):
                return "last_vblank_gap" in output and output["last_vblank_gap"] == retained_gap
            previous = seq, time_us
    return False


def evaluate_capture(dest, *, save):
    manifest = json.loads((dest / "run.json").read_text())
    launches = json.loads((dest / "launches.json").read_text())
    version = manifest.get("format")
    if version != "tessera-window-pace-run-v2":
        raise ValueError(f"unknown capture format {version}")
    connector, refresh = manifest["connector"], manifest["refresh_mhz"]
    runs = workload(manifest["runs"], manifest["frames"], manifest["reload_wallpaper"], manifest["control"])
    log = evidence_path(dest, "compositor.log")
    observed = {}
    errors = [(dest / "capture-error.txt").read_text().strip()] if (dest / "capture-error.txt").exists() else []
    regressions = []
    for name, stall in runs:
        cmd = [
            sys.executable, str(ROOT / "scripts/analyze-window-pace.py"), log,
            "--reference", evidence_path(dest, name + ".jsonl"), "--connector", connector,
            "--refresh-mhz", str(refresh),
        ]
        if manifest.get("detail"):
            cmd.append("--check-budgets")
            if name == "wallpaper-change":
                cmd.append("--allow-full-repaints")
        result = subprocess.run(cmd, capture_output=True, text=True)
        if result.returncode not in (0, 1) or not result.stdout:
            errors.append(f"{name}: {result.stderr.strip() or 'missing analysis'}")
            continue
        report = json.loads(result.stdout)
        launch = launches.get(name)
        if report["frames"] != manifest["frames"] or report["stall_at"] != stall:
            errors.append(f"{name}: client frame count or injection differs from the requested workload")
        if launch is None or not launches["desktop"] <= launch <= report["first_flip_ns"]:
            errors.append(f"{name}: missing or inconsistent launch timestamp")
        else:
            report["client_launch_to_first_flip_ns"] = report["first_flip_ns"] - launch
        if name == "normal-1":
            report["desktop_launch_to_first_window_flip_ns"] = report["first_flip_ns"] - launches["desktop"]
        if name == "wallpaper-change":
            requested = launches.get("reload")
            installed = any(event.get("installed") and event.get("source") == manifest["reload_wallpaper"]
                            and requested is not None and launch is not None and requested >= launch
                            and max(requested, report["first_flip_ns"]) <= event["start_ns"]
                            <= event["end_ns"] < report["last_flip_ns"] for event in report["wallpaper"])
            report["reload_observed"] = installed
            if not installed:
                errors.append(f"{name}: missing successful wallpaper change during measured flips")
        if any(prev["window"] == report["window"] or prev["last_flip_ns"] >= report["first_flip_ns"]
               for prev in observed.values()):
            errors.append(f"{name}: duplicated window or overlapping physical captures")
        observed[name] = report
        if stall:
            gaps = report["gaps"]
            met = (
                len(gaps) == 1
                and gaps[0]["serial"] == stall
                and gaps[0].get("injection_covers_missed_slots", False)
                and not report.get("budget_violations")
            )
        else:
            met = report["passed"]
        report["expectation_met"] = met
        if not met:
            regressions.append(name)
        if save:
            (dest / f"{name}-report.json").write_text(json.dumps(report, indent=2) + "\n")
    cold = observed.get("normal-1")
    if cold and not cold["shell_panel_frames"]:
        errors.append("no shell panel was presented with the cold window")
    if cold and manifest.get("detail") and not cold["shell_stage_records"]:
        errors.append("detail capture lacks shell stage spans")
    if cold:
        expected = manifest["wallpaper"] or "Image"
        if (cold["wallpaper_at_first_flip"] != expected
                and not any(e.get("installed") and e.get("source") == expected for e in cold["wallpaper"])):
            errors.append("cold window lacks the configured initial wallpaper")

    try:
        snapshot = json.loads((dest / "frame-stats.json").read_text())["frame"]
        outputs = [out for out in snapshot["output_flips"] if out["connector"] == connector]
        crtcs = {r["crtc"] for r in observed.values()}
        if len(outputs) != 1 or len(crtcs) != 1 or not snapshot_matches(log, outputs[0], crtcs.pop()):
            errors.append("live frame-stats do not match the recorded physical flip history")
    except (OSError, ValueError, KeyError, TypeError) as e:
        errors.append(f"incomplete frame-stats: {e}")
    status = "incomplete" if errors else "regression" if regressions else "passed"
    return dict(status=status, errors=errors, regressions=regressions, runs=observed)


def analyze_capture(dest, *, save):
    try:
        summary = evaluate_capture(dest, save=save)
    except (OSError, EOFError, ValueError, KeyError, TypeError) as error:
        failure = dest / "capture-error.txt"
        reasons = [failure.read_text().strip()] if failure.is_file() else []
        summary = dict(status="incomplete", errors=[*reasons, str(error)], regressions=[], runs={})
    status = summary["status"]
    if save:
        (dest / "summary.json").write_text(json.dumps(summary, indent=2) + "\n")
    print(json.dumps(summary, indent=2))
    return {"passed": 0, "regression": 1, "incomplete": 2}[status]


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--bin-dir", type=Path, help="override the session binary directory")
    mode = parser.add_mutually_exclusive_group(required=True)
    mode.add_argument("--capture-dir", type=Path, help="new directory for raw evidence")
    mode.add_argument("--replay", type=Path, help="verify a complete capture directory offline")
    parser.add_argument("--connector", help="physical output, e.g. eDP-1")
    parser.add_argument("--refresh-mhz", type=int)
    parser.add_argument("--vt", type=int, default=2)
    parser.add_argument("--frames", type=int, default=241)
    parser.add_argument("--runs", type=int, default=2)
    parser.add_argument("--control", action="store_true", help="also delay one commit by 25 ms")
    parser.add_argument("--detail", action="store_true", help="also trace CPU, GPU, shell and wallpaper work")
    parser.add_argument("--wallpaper", type=Path, help="image for a controlled desktop-startup comparison")
    parser.add_argument("--reload-wallpaper", type=Path, help="also switch the private desktop to this image while a window updates")
    args = parser.parse_args()
    if args.replay:
        return analyze_capture(args.replay, save=False)
    if (args.vt < 2 or not args.connector or not args.refresh_mhz or args.refresh_mhz <= 0
            or not 2 <= args.frames < 2**20 or args.runs < 1):
        parser.error("capture requires a connector, positive refresh and valid VT, frame and run counts")
    signal.signal(signal.SIGTERM, lambda *_: sys.exit(143))
    dest = args.capture_dir.resolve()
    dest.mkdir(mode=0o700, parents=True, exist_ok=False)
    try:
        args.bin_dir = args.bin_dir or build.session_dir(None, no_build=True)
        capture(args)
    except (OSError, ValueError, RuntimeError, subprocess.SubprocessError) as error:
        (dest / "capture-error.txt").write_text(str(error) + "\n")
    return analyze_capture(dest, save=True)


if __name__ == "__main__":
    try:
        sys.exit(main())
    except (OSError, ValueError, KeyError, TypeError, RuntimeError, subprocess.SubprocessError) as error:
        print(error, file=sys.stderr)
        sys.exit(2)
