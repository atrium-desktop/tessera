"""Shared entry point for the shell launchers, Git hook and CI."""

import os
from pathlib import Path
import subprocess
import sys

from lib import build, optics, session


def main(command="", *args):
    if command in ("drm", "nested"):
        session.launch(command, list(args))
    elif command == "compare":
        backend, directory = args
        if backend not in ("nested", "drm"):
            raise ValueError("unknown comparison backend")
        session.check_session(backend)
        binaries = Path(directory).resolve()
        dirs = session.paths(backend, None, binaries)
        with session.instance_lock(dirs["IPC_SOCKET"].parent):
            session.exec_session(backend, binaries, dirs, [])
    elif command == "systemd":
        profile, no_build = args
        print(build.session_dir(profile, no_build == "1"))
    elif command == "mode":
        print("local" if optics.local_checkout() else "release")
    elif command == "verify-release":
        build.verify_binaries(build.profile_dir(build.target_dir(), "release"), local=None)
    elif command == "ci-optics":
        src = Path(args[0]).resolve()
        tag, revision = optics.resolve_optics(None)
        optics.compile_release(src, src / "build", Path("/usr/local"), tag, revision, os.environ)
    elif command == "exec" and args:
        env = optics.build_env(optics.local_checkout(), for_command=True)
        env["TESSERA_OPTICS_READY"] = "1"
        os.execvpe(args[0], args, env)
    else:
        raise ValueError("use a session launcher or with-optics.sh COMMAND [ARGS...]")


if __name__ == "__main__":
    try:
        main(*sys.argv[1:])
    except subprocess.CalledProcessError as error:
        print(error, file=sys.stderr)
        sys.exit(error.returncode)
    except (OSError, ValueError) as error:
        sys.exit(f"tessera: {error}")
