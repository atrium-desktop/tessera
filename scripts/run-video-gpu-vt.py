#!/usr/bin/env python3
"""Run the video trial on a spare, logged-in Linux VT from a user service."""

import argparse
import json
import os
from pathlib import Path
import subprocess
import sys
import time

from video_gpu import compare
from video_workloads import FIXTURE

SCRIPT = Path(__file__).resolve()


def login(*args):
    return subprocess.check_output(["loginctl", "--no-ask-password", *args],
                                   timeout=5, text=True).strip()


def session(identifier):
    return dict(line.split("=", 1) for line in login("show-session", identifier).splitlines())


def active(seat):
    return login("show-seat", seat, "-p", "ActiveSession", "--value")


def session_for_vt(number):
    sessions = json.loads(login("list-sessions", "--json=short"))
    matches = [s["session"] for s in sessions
               if s["uid"] == os.getuid() and s["tty"] == f"tty{number}"]
    if len(matches) != 1:
        raise ValueError(f"expected exactly one login for the caller on tty{number}")
    return matches[0]


def validate(source, target):
    for info in (source, target):
        if (info["User"] != str(os.getuid()) or info["Class"] != "user"
                or info["Remote"] != "no" or info["LockedHint"] != "no"):
            raise ValueError("both sessions must be local, unlocked and owned by the caller")
    if (not source["Seat"] or source["Seat"] != target["Seat"]
            or source["Active"] != "yes" or target["Active"] != "no"
            or target["Type"] != "tty" or target["IdleHint"] != "yes"
            or target["VTNr"] == "0" or target["TTY"] != "tty" + target["VTNr"]):
        raise ValueError("expected an active desktop and an idle, spare getty on the same seat")


def restore(original, spare):
    # ExecStopPost also runs on startup failure, timeout or termination.
    # Leave a user's manual switch to a third session alone.
    source = session(original)
    if active(source["Seat"]) == spare:
        login("activate", original)


def trials(args):
    if args.compare:
        for i, order in enumerate((("A", "B"), ("B", "A"), ("A", "B")), 1):
            for variant in order:
                yield f"{variant}{i}", args.root if variant == "A" else args.compare
    else:
        yield "run", args.root


def run(args):
    source, target = map(session, args.sessions)
    validate(source, target)
    seat = target["Seat"]
    env = dict(os.environ, TESSERA_DEV_LOGIND_SESSION=target["Id"])
    for key in ("DISPLAY", "WAYLAND_DISPLAY", "WAYLAND_SOCKET", "TESSERA_IPC_SOCKET"):
        env.pop(key, None)
    login("activate", target["Id"])
    for _ in range(50):
        if active(seat) == target["Id"]:
            break
        time.sleep(0.1)
    else:
        raise TimeoutError("spare VT did not activate")
    for name, root in trials(args):
        if active(seat) != target["Id"]:
            raise RuntimeError("test VT no longer active")
        command = ["timeout", "-k", "10", "95", sys.executable, "-B",
                   SCRIPT.with_name("run-video-gpu.py"), "--backend", "drm",
                   "--root", root, args.output / name]
        if args.pace_connector:
            command = ["timeout", "-k", "10", "95", sys.executable, "-B",
                       SCRIPT.with_name("run-reference-window-pace.py"), "--bin-dir", root / "target/release-fast",
                       "--capture-dir", args.output / name, "--vt", str(args.vt),
                       "--connector", args.pace_connector, "--refresh-mhz", str(args.refresh_mhz), "--control"]
        if args.config:
            command.extend(["--config", args.config])
        if args.clip:
            command.extend(["--clip", args.clip])
        if args.trace:
            command.append("--detail" if args.pace_connector else "--trace")
        with (args.output / f"{name}.log").open("x") as log:
            subprocess.run(command, env=env, stdin=subprocess.DEVNULL, stdout=log,
                           stderr=subprocess.STDOUT, check=True)
        time.sleep(2)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    select = parser.add_mutually_exclusive_group(required=True)
    select.add_argument("--vt", type=int, help="number of an idle logged-in VT")
    select.add_argument("--session", help="loginctl ID of an idle spare VT")
    parser.add_argument("--root", type=Path, default=SCRIPT.parents[1], help="build A")
    parser.add_argument("--compare", type=Path, help="build B for three alternating pairs")
    parser.add_argument("--pace-connector")
    parser.add_argument("--refresh-mhz", type=int)
    parser.add_argument("--config", type=Path)
    parser.add_argument("--clip", type=Path, help="opt into Chrome and Foot with a local H.264 MP4")
    parser.add_argument("--trace", action="store_true")
    parser.add_argument("--check", action="store_true", help="validate sessions without activating a VT")
    parser.add_argument("output", type=Path, nargs="?")
    parser.add_argument("--sessions", nargs=2, help=argparse.SUPPRESS)
    args = parser.parse_args()
    if args.pace_connector is not None or args.refresh_mhz is not None:
        if (not args.pace_connector or not args.refresh_mhz or args.refresh_mhz <= 0 or not args.vt
                or args.vt < 2 or args.compare or args.clip or args.config):
            parser.error("physical pacing requires a spare VT, connector, refresh and a single unmodified build")
    if args.check and args.sessions:
        parser.error("--check cannot activate a session")
    if not args.check and not args.output:
        parser.error("an output directory is required")
    if args.sessions:
        run(args)
        return
    target = session(args.session or session_for_vt(args.vt))
    original = active(target["Seat"])
    validate(session(original), target)
    if args.check:
        subprocess.run(["systemctl", "--user", "show", "--property=Version"], check=True,
                       stdout=subprocess.DEVNULL, timeout=5)
        return
    for _, root in trials(args):
        for file in (SCRIPT.with_name("run-drm-session.sh"), root / "target/release-fast/tessera"):
            if not os.access(file, os.X_OK):
                parser.error(f"missing launcher or build: {file}")
    if args.pace_connector and not os.access(args.root / "target/release-fast/tessera-shell", os.X_OK):
        parser.error("build the shell before switching VT")
    if not args.clip and not os.access(FIXTURE, os.X_OK):
        parser.error(f"build the scene client before switching VT: {FIXTURE}")
    if (args.clip and not args.clip.is_file()) or (args.config and not args.config.is_file()):
        parser.error("missing clip or output configuration")
    args.output.mkdir(mode=0o700)
    # A transient service owns the entire process group. Its cleanup runs
    # independently of the terminal or agent that started the experiment.
    runtime = os.environ.get("LD_LIBRARY_PATH")
    env_args = [f"--setenv=LD_LIBRARY_PATH={runtime}"] if runtime else []
    subprocess.run(["systemd-run", "--user", "--wait", "--collect", "--same-dir", *env_args,
                    "--unit=tessera-video-vt", "-p", "TimeoutStopSec=15s",
                    "-p", f"RuntimeMaxSec={680 if args.compare else 115}",
                    "-p", f'ExecStopPost="{sys.executable}" -B "{SCRIPT}" restore {original} {target["Id"]}',
                    sys.executable, "-B", SCRIPT, "--sessions", original, target["Id"],
                    *sys.argv[1:]], check=True)
    if args.compare:
        report = args.output / "comparison.json"
        report.write_text(json.dumps(compare(args.output), indent=2) + "\n")
        print(report)


if __name__ == "__main__":
    if len(sys.argv) == 4 and sys.argv[1] == "restore":
        restore(*sys.argv[2:])
    else:
        try:
            main()
        except (ValueError, OSError, subprocess.SubprocessError) as error:
            sys.exit(f"VT trial failed: {error}")
