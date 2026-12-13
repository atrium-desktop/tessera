#!/usr/bin/env python3
"""Select Tessera verification workloads. Cargo and nextest own Rust test discovery."""

import argparse
from contextlib import contextmanager
from copy import copy
import json
import os
import platform
from pathlib import Path
import shlex
import shutil
import sqlite3
import subprocess
import sys
import tempfile
import time

import benchmark
import perf_history
from wayland_toolchain import prepare, require_tools

ROOT = Path(__file__).resolve().parents[1]
CORE = (
    "desktop", "primitives", "authority", "audit", "config", "ipc", "protocol",
    "launch-services", "env", "control", "mcp", "idle", "wayland",
)


SUITES = {
    "core": "Python, Rust, integration and reference Wayland client",
    "composition": "Native compositor and damage checks",
    "computer-use": "MCP protocol, bridge, takeover and Qt save (optional --chrome)",
    "window-pacing": "Optics application on a private Wayland server",
    "physical-pacing": "Numbered windows verified against DRM flips on an idle VT",
    "performance": "Covered video (offscreen, nested or drm)",
    "compatibility": "Chrome playback and Foot (nested or drm)",
}


def options(argv):
    parser = argparse.ArgumentParser(prog="cargo xtask test", description=__doc__,
                                     epilog="Use test history --help or test bisect --help for regression analysis.")
    parser.add_argument("--suite", choices=SUITES,
                        help="default: core, or performance with a backend")
    parser.add_argument("--backend", choices=("offscreen", "nested", "drm"),
                        help="performance defaults to offscreen, compatibility to nested")
    parser.add_argument("--vt", type=int, help="temporarily activate this logged-in VT (implies drm)")
    parser.add_argument("--connector", help="physical pacing connector, e.g. eDP-1")
    parser.add_argument("--refresh-mhz", type=int, help="physical pacing refresh in millihertz")
    parser.add_argument("--config", type=Path, help="test compositor configuration")
    parser.add_argument("--clip", type=Path, help="compatibility MP4 (default: generate with FFmpeg)")
    parser.add_argument("--compare", type=Path, help="second prebuilt checkout for three VT pairs")
    parser.add_argument("--output", type=Path, help="new capture directory (default: under target/)")
    parser.add_argument("--trace", action="store_true", help="capture per-frame diagnostics")
    parser.add_argument("--ci", action="store_true", help="use nextest's CI profile")
    parser.add_argument("--check", action="store_true", help="check prerequisites without building or switching VT")
    parser.add_argument("--list", action="store_true", help="list available suites")
    parser.add_argument("--history", type=Path, help="append performance or window timing results to a local SQLite database")
    parser.add_argument("--wait-idle", type=int, metavar="SECONDS",
                        help="wait for two seconds below 1 percent CPU pressure before each timing process")
    parser.add_argument("--timing", action="store_true", help="also sample 240 virtual refresh deadlines on a quiet worker")
    parser.add_argument("--chrome", action="store_true", help="include disposable Flatpak Chrome in computer-use")
    parser.add_argument("--repeat", type=int, help="offscreen or timing process runs (1-20)")
    parser.add_argument("--baseline", type=Path, help="compare with a previous report or directory on this backend")
    parser.add_argument("--max-budget-misses", type=int, help="live SHM compositor miss budget over all phases")
    parser.add_argument("--max-regression-pct", type=float, help="fail on significant slowdowns above this percentage")
    args = parser.parse_args(argv)
    if args.vt is not None:
        if args.vt < 1 or args.backend not in (None, "drm"):
            parser.error("--vt requires a positive VT number and the drm backend")
        args.backend = "drm"
    if args.suite is None:
        args.suite = "performance" if args.backend else "core"
    args.physical = args.suite == "physical-pacing"
    if args.physical:
        if (not args.vt or args.vt < 2 or not args.connector or not args.refresh_mhz or args.refresh_mhz <= 0
                or not args.output or args.config or args.compare):
            parser.error("physical-pacing requires --vt, --connector, --refresh-mhz and --output with no config or compare")
    elif args.connector is not None or args.refresh_mhz is not None:
        parser.error("connector and refresh require --suite physical-pacing")
    if args.suite not in ("performance", "compatibility", "physical-pacing"):
        if args.backend:
            parser.error("use --suite performance or compatibility to select a backend")
    elif args.suite == "compatibility":
        args.backend = args.backend or "nested"
        if args.backend == "offscreen":
            parser.error("compatibility needs a nested or DRM session")
    else:
        args.backend = args.backend or "offscreen"
    if args.clip and args.suite != "compatibility":
        parser.error("--clip requires --suite compatibility")
    if args.compare and not args.vt:
        parser.error("--compare needs an explicit --vt")
    if args.timing and (args.suite != "window-pacing" or args.ci or not args.output):
        parser.error("--timing requires --suite window-pacing and --output outside CI")
    if args.wait_idle is not None and (not (args.timing or args.physical) or not 2 <= args.wait_idle <= 600):
        parser.error("--wait-idle requires a timing plan and 2 to 600 seconds")
    args.scene = args.suite == "performance" and args.backend in ("nested", "drm") and not args.compare
    if args.max_budget_misses is not None and (not args.scene or args.max_budget_misses < 0 or not args.output):
        parser.error("--max-budget-misses needs a nonnegative budget, live SHM and --output")
    if args.scene and args.baseline and not args.output:
        parser.error("live baseline comparison requires --output")
    if args.history and args.output and args.history.absolute().is_relative_to(args.output.absolute()):
        parser.error("store the history database outside the new archive")
    if args.history and (not args.output or not (args.timing or args.backend == "offscreen" or args.scene or args.physical)):
        parser.error("--history requires --output and a single SHM, offscreen or timing plan")
    if args.chrome and args.suite != "computer-use":
        parser.error("--chrome requires --suite computer-use")
    if (args.repeat is not None and not args.timing) or (args.baseline and not args.scene) or args.max_regression_pct is not None:
        if args.backend != "offscreen" or not args.output:
            parser.error("benchmark options require --backend offscreen and --output")
        if args.max_regression_pct is not None and (
                not args.baseline or not 0 <= args.max_regression_pct < float("inf")):
            parser.error("--max-regression-pct requires a baseline and a finite nonnegative value")
    minimum = benchmark.MIN_RUNS if args.baseline and not args.scene else 1
    if args.repeat is None:
        args.repeat = minimum
    if not minimum <= args.repeat <= benchmark.MAX_RUNS:
        parser.error(f"--repeat must be between {minimum} and {benchmark.MAX_RUNS}")
    args.report = {}
    if args.backend not in ("drm", "nested") and (args.config or (args.trace and not args.timing)):
        parser.error("use --config with a live backend and --trace with live capture or --timing")
    if args.ci and args.backend in ("drm", "nested"):
        parser.error("--ci never takes a display")
    return args


def preflight(args):
    if sys.version_info < (3, 11):
        raise ValueError("test tooling requires Python 3.11+ (tomllib)")
    tools = ["cargo", "pkg-config"]
    live = args.backend in ("nested", "drm")
    if live:
        tools += ["dbus-run-session", "timeout"]
        if args.vt:
            tools += ["loginctl", "systemctl", "systemd-run"]
        if args.suite == "compatibility":
            tools += ["flatpak", "foot"]
            if not args.clip:
                tools.append("ffmpeg")
    else:
        tools.append("cargo-nextest")
    if args.wait_idle:
        pressure()
    if args.suite == "window-pacing":
        manifests = Path("/usr/share/vulkan/icd.d")
        if not any((manifests / name).is_file() for name in ("lvp_icd.json", f"lvp_icd.{platform.machine()}.json")):
            raise ValueError("window pacing requires Mesa lavapipe")
        tools += ["meson", "ninja", *shlex.split(os.getenv("CC", "clang"))[:1]]
    if args.suite == "computer-use":
        tools += ["dbus-run-session", "timeout", "c++", "bash"]
        if args.chrome:
            tools += ["flatpak", "gdbus"]
            if not os.access("/usr/libexec/flatpak-portal", os.X_OK):
                tools.append("flatpak-portal")
    require_tools(tools)
    if args.suite == "computer-use":
        subprocess.run(["pkg-config", "--print-errors", "--exists", "Qt6Widgets"], check=True, timeout=10)
    if args.chrome:
        subprocess.run(["flatpak", "info", "--show-commit", "com.google.Chrome"],
                       check=True, timeout=10, stdout=subprocess.DEVNULL)
    subprocess.run(["pkg-config", "--print-errors", "--exists", "xkbcommon"], check=True, timeout=10)
    if args.output and args.output.exists():
        raise ValueError(f"output already exists: {args.output}")
    if not live:
        return
    for path in (args.config, args.clip):
        if path and not path.is_file():
            raise ValueError(f"missing input: {path}")
    if args.compare and not os.access(args.compare / "target/release-fast/tessera", os.X_OK):
        raise ValueError("comparison needs a prebuilt target/release-fast/tessera")
    if args.backend == "nested":
        display = os.environ.get("WAYLAND_DISPLAY")
        runtime = os.environ.get("XDG_RUNTIME_DIR")
        if not runtime or not display or not (Path(runtime) / display).is_socket():
            raise ValueError("nested needs a Wayland session with a reachable display socket")
    elif args.vt:
        subprocess.run([sys.executable, "-B", ROOT / "scripts/run-video-gpu-vt.py",
                        "--vt", str(args.vt), "--check"], check=True, timeout=30)
    else:
        if not os.isatty(0) or not os.ttyname(0).removeprefix("/dev/tty").isdigit():
            raise ValueError("start on an active getty or specify --vt NUMBER from the desktop")
    if args.suite == "compatibility":
        subprocess.run(["flatpak", "info", "--show-commit", "com.google.Chrome"],
                       check=True, timeout=10, stdout=subprocess.DEVNULL)


def execute(*command):
    print("+", shlex.join(map(str, command)), flush=True)
    subprocess.run(command, check=True)


@contextmanager
def private_session(*, native=False):
    # libwayland needs a short, private runtime directory even in a container
    # with no login. Do not let tests discover the developer's active display.
    saved = os.environ.copy()
    with tempfile.TemporaryDirectory(prefix="tessera-") as work:
        try:
            for key in ("DISPLAY", "WAYLAND_DISPLAY", "WAYLAND_SOCKET", "TESSERA_IPC_SOCKET",
                        "DBUS_SESSION_BUS_ADDRESS", "TESSERA_TARGET_DIR"):
                os.environ.pop(key, None)
            os.environ["XDG_RUNTIME_DIR"] = work
            for name in ("CONFIG", "DATA", "STATE", "CACHE"):
                os.environ[f"XDG_{name}_HOME"] = str(Path(work) / name.lower())
            # Vulkan discovers system ICD manifests via XDG_DATA_DIRS.
            # Only the core suite needs an empty system application catalog.
            if not native:
                os.environ["XDG_DATA_DIRS"] = str(Path(work) / "system")
            os.environ["XDG_CONFIG_DIRS"] = str(Path(work) / "defaults")
            yield
        finally:
            os.environ.clear()
            os.environ.update(saved)


def native_environment():
    # Resolve while the user's Cargo and cache directories are still visible.
    if os.environ.get("TESSERA_OPTICS_READY") == "1":
        return
    from lib import optics
    env = optics.build_env(optics.local_checkout(), for_command=True)
    os.environ.clear()
    os.environ.update(env)


def pressure():
    for line in Path("/proc/pressure/cpu").read_text().splitlines():
        if line.startswith("some "):
            return int(line.split("total=")[1])
    raise ValueError("Linux CPU pressure counters unavailable")


def optional_pressure():
    try:
        return pressure()
    except (OSError, ValueError, IndexError):
        return None


def wait_idle(seconds):
    # PSI totals are microseconds of runnable work stalled for CPU time.
    # Decide before starting the process. Never discard a measured result.
    start = time.monotonic()
    previous = pressure()
    then = start
    quiet = 0
    while then - start < seconds:
        time.sleep(1)
        current = pressure()
        now = time.monotonic()
        elapsed = now - then
        if 0 <= current - previous < elapsed * 10_000:
            quiet += elapsed
            if quiet >= 2:
                return round(now - start, 3)
        else:
            quiet = 0
        previous, then = current, now
    raise ValueError("CPU pressure did not settle before the timing deadline")


def step(args, label, *command):
    entry = dict(name=label, status="failed")
    if label == "virtual-deadlines" and args.wait_idle:
        entry["waited_s"] = wait_idle(args.wait_idle)
    initial_pressure = None
    if label in ("offscreen", "virtual-deadlines", "capture"):
        initial_pressure = optional_pressure()
        entry["load_1m"] = os.getloadavg()[0]
        entry["available_cpus"] = len(os.sched_getaffinity(0))
    args.report.setdefault("steps", []).append(entry)
    start = time.monotonic()
    try:
        execute(*command)
        entry["status"] = "passed"
    finally:
        duration = time.monotonic() - start
        entry["duration_s"] = round(duration, 3)
        if initial_pressure is not None and duration > 0:
            end_pressure = optional_pressure()
            if end_pressure is not None and end_pressure >= initial_pressure:
                entry["cpu_pressure_some_pct"] = round((end_pressure - initial_pressure) / (duration * 10_000), 3)


def deterministic(args):
    nextest = ["cargo", "nextest", "run", "--locked", "--no-tests", "fail"]
    if args.ci:
        nextest.extend(["--profile", "ci"])
    if args.suite == "core":
        step(args, "python", sys.executable, "-B", "-m", "unittest", "discover", "-s", "scripts")
        step(args, "core", *nextest, "-p", "xtask", *(f"-ptessera-{p}" for p in CORE))
        step(args, "integration", *nextest, "-p", "tessera-tests", "--no-default-features",
                "--test", "integration")
        step(args, "reference-window", *nextest, "-p", "tessera-tests", "--no-default-features",
                "--features", "window-pacing", "--test", "e2e", "-E", "test(reference_window_pace::)")
    elif args.suite == "computer-use":
        os.environ.pop("TESSERA_MCP_VISION_PICKER", None)
        step(args, "computer-use-tools", sys.executable, "-B", "-m", "unittest", "discover", "-s", "scripts", "-p", "test_computer_use.py")
        step(args, "mcp", *nextest, "-p", "tessera-mcp")
        step(args, "mcp-bridge", *nextest, "-p", "tessera-tests", "--no-default-features", "--test", "integration",
                "-E", "test(mcp_bridge::)")
        os.environ["TESSERA_OPTICS_READY"] = "1"
        step(args, "applications", ROOT / "scripts/test-computer-use-apps.sh", *([] if args.chrome else ["--qt-only"]))
    elif args.suite == "window-pacing":
        # Each probe has a different HOME. Share Mesa's compiled shaders only
        # within this private session so startup JIT does not delay callbacks.
        # The tiny Lavapipe surface costs less to draw synchronously than
        # to hand off to a raster worker. Keep explicit overrides for A/B.
        os.environ.setdefault("LP_NUM_THREADS", "0" if args.timing else "1")
        os.environ["MESA_SHADER_CACHE_DIR"] = os.environ["XDG_CACHE_HOME"]
        client = [*nextest, "-p", "tessera-tests", "--no-default-features",
                  "--features", "optics-window-pacing", "--test", "e2e"]
        step(args, "optics-window", *client, "-E", "test(/^window_pace::/)")
        if args.timing:
            path = args.output / "pacing.json"
            os.environ["TESSERA_PACE_JSON"] = str(path)
            os.environ.pop("OPTICS_TRACE_PACE", None)
            if args.trace:
                os.environ["OPTICS_TRACE_PACE"] = "1"
                os.environ["OPTICS_TRACE_PACE_FILE"] = str(args.output / "optics.trace")
            step(args, "virtual-deadlines", *client, "--run-ignored", "only", "--no-capture",
                 "-E", "test(window_pace::live_optics_motion_onset_at_fixed_refresh_deadlines)")
            if not path.is_file():
                raise ValueError("missing virtual deadline measurements")
    elif args.suite == "composition":
        step(args, "reference-damage", *nextest, "-p", "tessera-tests", "--test", "e2e", "-E", "test(reference_window_pace::)")
        step(args, "compositor", *nextest, "-p", "tessera-composite")
    else:
        os.environ.pop("TESSERA_OFFSCREEN_CSV", None)
        trials = args.report["trials"] = []
        for index in range(args.repeat):
            if args.output:
                name = "offscreen.csv" if not index else f"offscreen-{index + 1}.csv"
                path = args.output / name
                os.environ["TESSERA_OFFSCREEN_CSV"] = str(path)
            step(args, "offscreen", *nextest, "-p", "tessera-composite", "--run-ignored", "only", "--no-capture",
                    "-E", "test(measure_covered_video_composition)")
            if args.output:
                trials.append(benchmark.trial(path))
                print(f"Offscreen measurements: {path}")
        if args.baseline:
            limit = args.max_regression_pct
            comparison = benchmark.compare(args.previous, trials, limit if limit is not None else 0)
            args.report.update(comparison=comparison, max_regression_pct=limit,
                               baseline_sha256=args.baseline_sha256)
            print(json.dumps(comparison, indent=2))
            if limit is not None and any(row["regression"] for row in comparison.values()):
                raise ValueError("significant offscreen regression exceeds configured limit")


def live(args):
    # Keep both launches and the observer on the same binaries, including
    # when a developer's default Cargo target directory is elsewhere.
    target = ROOT / "target"
    os.environ["CARGO_TARGET_DIR"] = str(target)
    step(args, "build-compositor", ROOT / "scripts" / f"run-{args.backend}-session.sh", "--build-only", "--profile", "release-fast")
    if args.suite == "performance" or args.physical:
        step(args, "build-client", "cargo", "build", "--locked", "-p", "tessera-tests", "--no-default-features",
                "--features", "window-pacing", "--profile", "release-fast", "--bin", "tessera-window-pace")
    output = args.output or Path(tempfile.mkdtemp(prefix="composition-", dir=target)) / "capture"
    print(f"Capture directory: {output}", flush=True)
    python = [sys.executable, "-B"]
    if args.vt:
        command = [*python, ROOT / "scripts/run-video-gpu-vt.py", "--vt", str(args.vt)]
    else:
        command = ["timeout", "-k", "10", "95", *python, ROOT / "scripts/run-video-gpu.py", "--backend", args.backend]
    if args.physical:
        command.extend(["--pace-connector", args.connector, "--refresh-mhz", str(args.refresh_mhz)])
        if args.wait_idle:
            args.report["waited_s"] = wait_idle(args.wait_idle)
    if args.trace:
        command.append("--trace")
    if args.config:
        command.extend(["--config", args.config])
    if args.compare:
        command.extend(["--compare", args.compare])
    if args.suite == "compatibility":
        clip = args.clip
        if not clip:
            clip = Path(tempfile.mkdtemp(prefix="h264-", dir=target)) / "clip.mp4"
            step(args, "encode-clip", "ffmpeg", "-nostdin", "-loglevel", "error", "-f", "lavfi", "-i",
                    "testsrc2=size=1920x1080:rate=60", "-t", "10", "-threads", "4",
                    "-c:v", "libx264", "-preset", "veryfast", "-crf", "22",
                    "-pix_fmt", "yuv420p", "-movflags", "+faststart", clip)
        command.extend(["--clip", clip])
    step(args, "capture", *command, output)


@contextmanager
def archive(args):
    if not args.output:
        yield
        return
    if args.backend not in ("nested", "drm"):
        args.output.mkdir(mode=0o700)
    start = time.monotonic()
    report = args.report
    report.update(schema=1, suite=args.suite, backend=args.backend or "private",
                  ci=args.ci, chrome=args.chrome, timing=args.timing, status="failed", started_at=time.time())
    if args.timing:
        report.update(trace=args.trace, require_every_slot=os.getenv("TESSERA_PACE_REQUIRE_EVERY_SLOT") == "1",
                      inject_delay=os.getenv("TESSERA_PACE_INJECT_DELAY") == "1")
    try:
        if (ROOT / ".git").exists() and shutil.which("git"):
            report.update(perf_history.source(ROOT))
            if getattr(args, "source", None) == "local" and (args.local / ".git").exists():
                report["optics_source"] = perf_history.source(args.local)
        if args.timing:
            report.update(machine=benchmark.machine(args.source), workload="virtual-120-v2",
                          lp_num_threads=os.getenv("LP_NUM_THREADS", "0"), wait_idle_s=args.wait_idle)
        if args.suite != "core":
            report["optics"] = args.source
        if args.backend == "offscreen":
            report.update(workload="covered-video-v1", machine=benchmark.machine(args.source))
            if args.baseline:
                args.previous, args.baseline_sha256 = benchmark.baseline(args.baseline, report["machine"])
        if args.physical:
            report.update(machine=benchmark.machine(args.source), workload="numbered-drm-v1",
                          connector=args.connector, refresh_mhz=args.refresh_mhz, trace=args.trace)
        if args.scene:
            report.update(machine=benchmark.machine(args.source), workload="shm-six-v1",
                          trace=args.trace, max_budget_misses=args.max_budget_misses)
        yield
        if args.physical:
            import perf_live
            report["physical"] = perf_live.physical(args.output / "run", dict(report, status="passed"))
        if args.scene:
            import perf_live
            scene = report["scene"] = perf_live.capture(args.output, args.backend)
            if args.baseline:
                previous, digest, machine = args.live_baseline
                report.update(baseline_sha256=digest, machine_verified=machine is not None,
                              phase_deltas=perf_live.compare(previous, scene))
            if args.max_budget_misses is not None and scene["misses"] > args.max_budget_misses:
                raise ValueError(f"live frame budget exceeded: {scene['misses']} misses")
        report["status"] = "passed"
    except BaseException as error:
        report["error"] = type(error).__name__
        if isinstance(error, ValueError):
            report["reason"] = str(error)
        if isinstance(error, subprocess.CalledProcessError):
            report["exit_code"] = error.returncode
        raise
    finally:
        report["duration_s"] = round(time.monotonic() - start, 3)
        args.output.mkdir(mode=0o700, exist_ok=True)
        with (args.output / "report.json").open("x") as stream:
            json.dump(report, stream, indent=2, allow_nan=False)
            stream.write("\n")
        print(f"Report: {args.output / 'report.json'}")
        if args.history:
            try:
                perf_history.store(args.history, [perf_history.read(args.output)], load=False)
            except (sqlite3.Error, ValueError, OSError) as error:
                if report["status"] == "passed":
                    raise
                print(f"Could not index failed run: {error}", file=sys.stderr)


def main(argv):
    if argv and argv[0] == "bisect":
        import perf_bisect
        perf_bisect.main(argv[1:])
        return
    if argv and argv[0] == "history":
        perf_history.main(argv[1:])
        return
    args = options(argv)
    if args.list:
        for name, description in SUITES.items():
            print(f"{name:16} {description}")
        return
    # Resolve user input against the caller's directory, including in a subcrate.
    for key in ("config", "clip", "compare", "output", "baseline", "history"):
        if path := getattr(args, key):
            setattr(args, key, path.absolute())
    os.chdir(ROOT)
    preflight(args)
    target = ROOT / "target" if args.backend in ("nested", "drm") else Path(os.environ.get("CARGO_TARGET_DIR", "target"))
    os.environ.update(prepare(target, args.check))
    print(f"Suite: {args.suite}, backend: {args.backend or 'private'}", flush=True)
    if args.suite != "core":
        from lib import optics
        args.local = local = optics.local_checkout()
        args.source = "prepared" if os.getenv("TESSERA_OPTICS_READY") == "1" else "local" if local else "locked"
        if args.source == "local" and not (local / "meson.build").is_file():
            raise ValueError(f"missing Optics checkout: {local}")
        print(f"Optics: {args.source}")
    if args.scene and args.baseline:
        import perf_live
        args.live_baseline = perf_live.baseline(args.baseline, args.backend)
        machine = args.live_baseline[2]
        if machine is not None and machine != benchmark.machine(args.source):
            raise ValueError("live baseline machine differs")
    if args.check:
        if args.baseline and not args.scene:
            benchmark.baseline(args.baseline, benchmark.machine(args.source))
        return
    if args.timing and args.repeat > 1:
        timing_batch(args)
    else:
        run(args)


def timing_batch(args):
    """Run the predeclared sample count. A passing retry cannot erase a miss."""
    args.output.mkdir(mode=0o700)
    outcomes = []
    complete = False
    try:
        for i in range(args.repeat):
            trial = copy(args)
            trial.report = {}
            trial.output = args.output / f"run-{i + 1:02}"
            try:
                run(trial)
            except subprocess.CalledProcessError:
                if not (trial.output / "pacing.json").is_file():
                    raise
            finally:
                if "status" in trial.report:
                    outcomes.append(dict(directory=trial.output.name, status=trial.report["status"]))
        complete = True
    finally:
        failed = sum(r["status"] != "passed" for r in outcomes)
        with (args.output / "batch.json").open("x") as stream:
            json.dump(dict(schema=1, planned=args.repeat, complete=complete, failed=failed,
                           runs=outcomes), stream, indent=2)
    if failed:
        raise ValueError(f"{failed} of {args.repeat} window pacing runs failed")


def run(args):
    with archive(args):
        if args.backend in ("nested", "drm"):
            live(args)
        else:
            native = args.suite != "core"
            if native:
                native_environment()
            with private_session(native=native):
                deterministic(args)


if __name__ == "__main__":
    try:
        main(sys.argv[1:])
    except (ValueError, OSError, sqlite3.Error, subprocess.SubprocessError) as error:
        sys.exit(f"test failed: {error}")
