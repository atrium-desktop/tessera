"""Isolated development sessions. The installed systemd session has its own entry point."""

import argparse
from contextlib import contextmanager
import fcntl
import hashlib
import json
import os
from pathlib import Path
import re
import shutil
import subprocess
import sys
import tempfile

from . import build, optics


def vt_name():
    identifier = os.getenv("TESSERA_DEV_LOGIND_SESSION")
    if identifier:
        # A user service launched against an explicit VT session has no controlling terminal.
        raw = subprocess.check_output(
            ["loginctl", "--no-ask-password", "show-session", "--", identifier],
            text=True, timeout=5)
        info = dict(line.split("=", 1) for line in raw.splitlines() if "=" in line)
        required = dict(Id=identifier, User=str(os.getuid()), Class="user", Type="tty",
                        Remote="no", LockedHint="no", Active="yes")
        number = info.get("VTNr", "")
        if (any(info.get(k) != v for k, v in required.items()) or not info.get("Seat")
                or not re.fullmatch("[1-9][0-9]*", number) or info.get("TTY") != "tty" + number):
            raise ValueError("expected the caller's active local getty session")
        os.environ.update(XDG_SESSION_ID=identifier, XDG_SEAT=info["Seat"],
                          XDG_VTNR=number, LIBSEAT_BACKEND="logind")
        return info["TTY"]
    tty = os.ttyname(0) if os.isatty(0) else ""
    if not re.fullmatch(r"/dev/tty[0-9]+", tty):
        raise ValueError("log in on a spare Linux VT (Ctrl+Alt+F3) or use --build-only")
    return Path(tty).name


def check_session(backend):
    if backend == "nested":
        if not os.getenv("WAYLAND_DISPLAY"):
            raise ValueError("WAYLAND_DISPLAY is unset, start inside a Wayland session")
        return
    if os.getuid() == 0:
        raise ValueError("refusing to run the DRM backend as root, log in as the seat user")
    vt_name()
    session = os.getenv("XDG_SESSION_ID")
    if session and shutil.which("loginctl"):
        active = subprocess.run(["loginctl", "show-session", session, "--property=Active", "--value"],
                                capture_output=True, text=True)
        if active.stdout.strip() == "no":
            raise ValueError(f"session {session} is inactive, switch to its VT first")


def paths(backend, instance, binaries):
    runtime = Path(os.getenv("XDG_RUNTIME_DIR", ""))
    if not runtime.is_absolute() or not runtime.is_dir():
        raise ValueError("XDG_RUNTIME_DIR is unset or missing, log in through the session manager")
    instance = instance or ("default" if backend == "nested" else vt_name())
    if not re.fullmatch(r"[a-zA-Z0-9_-][a-zA-Z0-9_.-]*", instance):
        raise ValueError("invalid instance name, use letters, numbers, '.', '_' or '-'")
    # Bound the socket path even for long checkout paths and instance names.
    identity = [os.getuid(), str(optics.ROOT), str(binaries), backend, instance]
    key = hashlib.sha256(json.dumps(identity).encode()).hexdigest()[:20]
    root = runtime / f"tessera-{backend}-{key}"
    defaults = {"CONFIG_HOME": root / "config", "DATA_HOME": root / "data",
                "STATE_HOME": root / "state", "IPC_SOCKET": root / "tessera.sock"}
    for name, path in defaults.items():
        override = os.getenv("TESSERA_DEV_" + name)
        if override:
            if not Path(override).is_absolute():
                raise ValueError(f"TESSERA_DEV_{name} must be an absolute path")
            defaults[name] = Path(override)
    socket = defaults["IPC_SOCKET"]
    if max(len(os.fsencode(path)) for path in (socket, socket.with_name("tessera-settings.sock"))) >= 108:
        raise ValueError("session socket path too long, set a shorter TESSERA_DEV_IPC_SOCKET")
    return defaults


@contextmanager
def instance_lock(directory):
    # Settings and idle share the IPC parent even with different socket names.
    directory.mkdir(mode=0o700, parents=True, exist_ok=True)
    fd = os.open(directory / ".tessera-session.lock", os.O_WRONLY | os.O_CREAT | os.O_NOFOLLOW, 0o600)
    try:
        try:
            # POSIX record locks survive exec but are not inherited by child apps.
            fcntl.lockf(fd, fcntl.LOCK_EX | fcntl.LOCK_NB)
        except BlockingIOError as error:
            raise ValueError(f"session already running in {directory}, use a separate --instance "
                             "and IPC directory") from error
        os.set_inheritable(fd, True)
        yield
    finally:
        os.close(fd)


def environment(backend, binaries, dirs):
    env = os.environ.copy()
    for key in ("CONFIG_HOME", "DATA_HOME", "STATE_HOME"):
        (dirs[key] / "tessera").mkdir(mode=0o700, parents=True, exist_ok=True)
        env["XDG_" + key] = str(dirs[key])
    socket = dirs["IPC_SOCKET"]
    config = dirs["CONFIG_HOME"] / "tessera/config.toml"
    settings = binaries / "tessera-settings"
    # Publish complete contents without replacing a concurrent writer or user edits.
    if not config.exists():
        with tempfile.TemporaryDirectory(dir=config.parent) as tmp:
            pending = Path(tmp) / config.name
            pending.write_text("schema_version = 2\n\n[ipc.scope_executables]\n"
                               f"tessera-settings = {json.dumps([str(settings)], ensure_ascii=False)}\n",
                               encoding="utf-8")
            try:
                os.link(pending, config)
            except FileExistsError:
                pass
    env.update(TESSERA_BACKEND=backend, TESSERA_IPC_SOCKET=str(socket),
               PATH=f"{binaries}:{os.environ.get('PATH', os.defpath)}",
               XDG_DATA_DIRS=f"{Path.home()}/.local/share:/usr/local/share:/usr/share")
    if backend == "drm":
        for variable in ("DISPLAY", "WAYLAND_DISPLAY", "WAYLAND_SOCKET"):
            env.pop(variable, None)
    else:
        env.setdefault("TESSERA_PREVIEW", "control-center")
    if not env.get("TESSERA_PREVIEW"):
        env.pop("TESSERA_PREVIEW", None)
    print(f"Session config={config} ipc={socket}", file=sys.stderr)
    return env


def launch(backend, argv):
    parser = argparse.ArgumentParser(
        prog=f"run-{backend}-session.sh", allow_abbrev=False,
        description="Run an isolated Wayland window." if backend == "nested" else
                    "Prebuild with --build-only, then use --no-build on a spare Linux VT.",
        epilog="TESSERA_DEV_PROFILE and TESSERA_DEV_INSTANCE supply defaults. "
               "Override paths with TESSERA_DEV_CONFIG_HOME, TESSERA_DEV_DATA_HOME, "
               "TESSERA_DEV_STATE_HOME and TESSERA_DEV_IPC_SOCKET. Set TESSERA_PREVIEW='' "
               "to disable preview. Set TESSERA_DEV_DBUS_RUN_SESSION=0 to use the host bus on DRM. "
               "Pass Tessera arguments after --.")
    group = parser.add_mutually_exclusive_group()
    group.add_argument("--build-only", action="store_true",
                       default=os.getenv("TESSERA_DEV_BUILD_ONLY") == "1",
                       help="build the compositor and companions without starting a session")
    group.add_argument("--no-build", action="store_true",
                       default=os.getenv("TESSERA_DEV_NO_BUILD") == "1",
                       help="verify and use a previous session build")
    group.add_argument("--print-ipc", action="store_true", help="print the session socket and exit")
    group.add_argument("--print-bin-dir", action="store_true", help="print the binary directory and exit")
    parser.add_argument("--profile", help="default release, or release-fast with the local Optics patch")
    parser.add_argument("--instance", default=os.getenv("TESSERA_DEV_INSTANCE"),
                        help="isolation name (default: current VT for DRM, default for nested)")
    # Preserve direct Tessera arguments and stop parsing launcher options at '--'.
    split = argv.index("--") if "--" in argv else len(argv)
    args, extra = parser.parse_known_args(argv[:split])
    extra.extend(argv[split + 1:])
    if args.profile == "" or args.instance == "":
        parser.error("profile and instance names cannot be empty")
    if args.build_only and args.no_build:
        parser.error("--build-only and --no-build cannot be combined")
    binaries = build.bin_dir(args.profile)
    if args.print_bin_dir:
        print(binaries)
        return
    if args.print_ipc:
        print(paths(backend, args.instance, binaries)["IPC_SOCKET"])
        return
    if not args.build_only:
        check_session(backend)
        dirs = paths(backend, args.instance, binaries)
    binaries = build.session_dir(args.profile, args.no_build)
    if args.build_only:
        print(f"{parser.prog} built {binaries / 'tessera'}", file=sys.stderr)
        return
    with instance_lock(dirs["IPC_SOCKET"].parent):
        exec_session(backend, binaries, dirs, extra)


def exec_session(backend, binaries, dirs, extra):
    previous_umask = os.umask(0o077)
    try:
        env = environment(backend, binaries, dirs)
    finally:
        os.umask(previous_umask)
    cmd = [str(binaries / "tessera"), *extra]
    if backend == "nested":
        print("The outer compositor affects pacing. Verify on a spare VT with run-drm-session.sh.",
              file=sys.stderr)
    elif env.get("TESSERA_DEV_DBUS_RUN_SESSION") != "0" and shutil.which("dbus-run-session"):
        cmd = ["dbus-run-session", "--", *cmd]
    os.chdir(optics.ROOT)
    os.execvpe(cmd[0], cmd, env)
