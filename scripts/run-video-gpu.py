#!/usr/bin/env python3
"""Run a bounded SHM or Chrome composition trial on a fresh Tessera dev session."""

import argparse
from contextlib import ExitStack
import hashlib
import json
import os
from pathlib import Path
import re
import shutil
import signal
import subprocess
import sys
import tempfile
import time

from video_gpu import capture, recorded_frames, validate_phase
from video_workloads import BrowserScene, FIXTURE, PatternScene, wait_for


def stop(process):
    if process.poll() is None:
        os.killpg(process.pid, signal.SIGTERM)
        try:
            process.wait(4)
        except subprocess.TimeoutExpired:
            os.killpg(process.pid, signal.SIGKILL)
            process.wait(3)


def check_phase(windows, video, cover, name, state, width, height):
    by_id = {w["id"]: w for w in windows}
    player = by_id.get(video)
    if not player or player["title"] != state or player["minimized"]:
        raise RuntimeError(f"playback changed during {name}")
    if player["state"]["fullscreen"] != (name == "fullscreen"):
        raise RuntimeError(f"unexpected fullscreen state during {name}")
    if player["size"] != {"w": width, "h": height} or player["position"] != {"x": 0, "y": 0}:
        raise RuntimeError(f"unexpected player bounds during {name}")
    if name != "fullscreen":
        foreground = by_id.get(cover)
        if not foreground or foreground["minimized"] != (name == "exposed"):
            raise RuntimeError(f"unexpected cover during {name}")
        if name != "exposed" and not foreground["state"]["activated"]:
            raise RuntimeError(f"terminal lost focus during {name}")
        if name != "exposed":
            # Allow Foot to round the requested size down to its character grid.
            size = foreground["size"]
            if (foreground["position"] != {"x": 29, "y": 26}
                    or not 0 < size["w"] < width - 29 or not 0 < size["h"] < height - 26):
                raise RuntimeError(f"unexpected cover bounds during {name}")


def run(args, stack, work):
    output = args.output.resolve()
    output.mkdir(mode=0o700)
    root = args.root.resolve()
    launcher = root / "scripts" / f"run-{args.backend}-session.sh"
    binary = root / "target/release-fast/tessera"
    ipc = work / "ipc" / "tessera.sock"
    env = dict(os.environ, TESSERA_IPC_SOCKET=str(ipc), TESSERA_DEV_IPC_SOCKET=str(ipc),
               TESSERA_PREVIEW="", TESSERA_DEV_DBUS_RUN_SESSION="0", RUST_LOG="info")
    env.pop("CARGO_TARGET_DIR", None)
    env.pop("TESSERA_LOG_FORMAT", None)
    for name in ("CONFIG", "DATA", "STATE"):
        env[f"TESSERA_DEV_{name}_HOME"] = str(work / name.lower())
    if args.trace:
        env["RUST_LOG"] += (",tessera.damage.assess=trace,tessera::cpu_frame=trace,"
                            "tessera::gpu_frame=trace,tessera::scanout=trace")
    if args.config:
        (work / "config/tessera").mkdir(parents=True)
        shutil.copyfile(args.config, work / "config/tessera/config.toml")
        shutil.copyfile(args.config, output / "config.toml")
    def launch(name, command, environment=env):
        log = stack.enter_context((output / f"{name}.log").open("w"))
        proc = subprocess.Popen(command, env=environment, start_new_session=True,
                                stdout=log, stderr=subprocess.STDOUT)
        stack.callback(stop, proc)
        return proc

    def cli(*args):
        return subprocess.check_output([binary, "--json", *map(str, args)], env=env, timeout=4)

    def windows():
        return json.loads(cli("window", "list"))

    def ready():
        if compositor.poll() is not None:
            raise RuntimeError("compositor exited, see compositor.log")
        if ipc.is_socket():
            return re.search(r"server: listening on WAYLAND_DISPLAY=(\S+)",
                             (output / "compositor.log").read_text(errors="replace"))

    runtime = work / "runtime"
    runtime.mkdir(mode=0o700)
    dev = dict(env, XDG_RUNTIME_DIR=str(runtime))
    if args.backend == "nested":
        dev["WAYLAND_DISPLAY"] = str(Path(env["XDG_RUNTIME_DIR"]) / env["WAYLAND_DISPLAY"])
    dev["CARGO_TARGET_DIR"] = str(root / "target")
    command = [launcher, "--no-build", "--profile", "release-fast"]
    if not launcher.exists() and root != Path(__file__).resolve().parents[1]:
        # Old comparison checkouts predate session build records. Run their
        # prebuilt binaries with the current isolation and VT checks.
        command = [sys.executable, "-B", Path(__file__).with_name("dev.py"),
                   "compare", args.backend, binary.parent]
    compositor = launch("compositor", ["dbus-run-session", "--", *command], dev)
    socket = runtime / wait_for(ready)[1]
    env["WAYLAND_DISPLAY"] = str(socket)
    pid = wait_for(lambda: json.loads(cli("system", "frame-stats"))["frame"]["compositor_pid"])
    if not socket.is_socket() or not binary.samefile(f"/proc/{pid}/exe"):
        raise RuntimeError("test socket or compositor identity mismatch")
    display, = json.loads(cli("display", "list"))
    geo = display["geometry"]
    width, height = (round(geo["mode"][k] / geo["scale"]) for k in ("width", "height"))
    if (geo["transform"] != "Normal" or geo["logical_origin"] != {"x": 0, "y": 0}
            or width < 600 or height < 400):
        raise ValueError("expected a single upright output of at least 600 x 400 logical pixels")

    def digest(path):
        with path.open("rb") as stream:
            return hashlib.file_digest(stream, "sha256").hexdigest()

    if args.clip:
        scene = BrowserScene(launch, work, args.clip, args.backend, digest)
    else:
        scene = PatternScene(launch, stack, work, width, height, digest)
    metadata = dict(display=display, backend=args.backend, trace=args.trace, binary=str(binary),
                    fullscreen_settle_seconds=1 + scene.warmup, **scene.metadata,
                    kernel=os.uname().release, started_unix_ns=time.time_ns(), sha256=digest(binary),
                    version=subprocess.check_output([binary, "--version"], text=True).strip(),
                    libraries=sorted({line.split()[-1] for line in Path(f"/proc/{pid}/maps").read_text()
                                      .splitlines() if "liboptics" in line}))
    metadata["config_sha256"] = digest(output / "config.toml") if args.config else None
    metadata["library_sha256"] = {path: digest(Path(path)) for path in metadata["libraries"]}
    (output / "metadata.json").write_text(json.dumps(metadata, indent=2))
    video = wait_for(lambda: next((w["id"] for w in windows() if w["title"] == scene.title), None))
    results = {}
    cover = None

    def phase(name):
        state = scene.begin(name, windows, video)
        seconds = 4 if name == "idle" else 6
        time.sleep(1)
        before = windows()
        check_phase(before, video, cover, name, state, width, height)
        result = capture(binary, scene.roots, output / f"{name}.jsonl", seconds,
                         expected_pid=pid, env=env)
        after = windows()
        check_phase(after, video, cover, name, state, width, height)
        if before != after:
            raise RuntimeError(f"window state changed during {name}")
        results[name] = dict(result, before=before, after=after, **scene.end(name))
        (output / "results.json").write_text(json.dumps(results, indent=2))
        print(name, result, flush=True)
        validate_phase(name, result)

    cli("window", "fullscreen", video, "on")
    time.sleep(scene.warmup)
    phase("fullscreen")
    cli("window", "fullscreen", video, "off")

    def place_player():
        # A late configure ack when leaving fullscreen can restore Chrome's
        # initial floating size after the geometry command has returned.
        window = next(w for w in windows() if w["id"] == video)
        if window["state"]["fullscreen"] or window["transition"]:
            return False
        cli("window", "geometry", video, 0, 0, width, height)
        time.sleep(0.4)
        window = next(w for w in windows() if w["id"] == video)
        return window["size"] == {"w": width, "h": height} and window["position"] == {"x": 0, "y": 0}

    wait_for(place_player, 3)
    scene.add_cover(width - 69, height - 63)
    cover = wait_for(lambda: next((w["id"] for w in windows() if w["app_id"] == scene.cover_id), None))
    time.sleep(0.5)
    cli("window", "geometry", cover, 29, 26, width - 69, height - 63)
    cli("window", "focus", cover)
    for name in scene.phases[1:-1]:
        phase(name)
    cli("window", "minimize", cover)
    phase("exposed")
    if args.clip:
        cli("window", "close", video)
    scene.finish()


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--backend", choices=["nested", "drm"], required=True)
    parser.add_argument("--root", type=Path, default=Path(__file__).resolve().parents[1])
    parser.add_argument("--clip", type=Path, help="opt into Chrome and Foot with a local H.264 MP4")
    parser.add_argument("--config", type=Path, help="test session config.toml")
    parser.add_argument("--trace", action="store_true")
    parser.add_argument("output", type=Path, help="new directory for this run")
    args = parser.parse_args()
    if not args.clip and not os.access(FIXTURE, os.X_OK):
        parser.error(f"build the scene client first: {FIXTURE}")
    signal.signal(signal.SIGTERM, lambda *_: sys.exit(143))
    with tempfile.TemporaryDirectory(prefix="video-") as directory, ExitStack() as stack:
        run(args, stack, Path(directory))
    if args.trace:
        with (args.output / "compositor.log").open(errors="replace") as trace, (
                args.output / "frames.jsonl").open("x") as frames:
            for frame in recorded_frames(trace):
                print(json.dumps(frame), file=frames)
