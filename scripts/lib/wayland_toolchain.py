"""Resolve one compatible Wayland server, client, scanner and protocol set for Tessera."""

import fcntl
import hashlib
import os
from pathlib import Path
import shutil
import subprocess
import sys
import tempfile

# Upstream release tarballs. Keep the protocol tables and core runtime together.
WAYLAND = "1.25.0"
PROTOCOLS = "1.49"
RELEASES = (
    ("wayland", WAYLAND, "c065f040afdff3177680600f249727e41a1afc22fccf27222f15f5306faa1f03"),
    ("wayland-protocols", PROTOCOLS, "ec4c8f74942d6dff7ace8b4ce4764f0ef9ff618a935d974ea77edee2ad240b14"),
)
REQUIRED = [f"wayland-{part} >= {WAYLAND}" for part in ("client", "server", "scanner")]
REQUIRED.append(f"wayland-protocols >= {PROTOCOLS}")


def require_tools(tools):
    missing = [name for name in tools if not shutil.which(name)]
    if missing:
        raise ValueError("missing tools: " + ", ".join(missing))


def run(*command, **kwargs):
    subprocess.run(command, check=True, stdout=sys.stderr, **kwargs)


def archive(directory, name, version, digest, check):
    filename = f"{name}-{version}.tar.xz"
    path = directory / filename
    if source := os.environ.get("TESSERA_WAYLAND_ARCHIVES"):
        path = Path(source).resolve() / filename
    elif not path.is_file():
        if os.environ.get("CARGO_NET_OFFLINE") == "true":
            raise ValueError(f"offline: supply {filename} via TESSERA_WAYLAND_ARCHIVES")
        require_tools(["curl"])
        if check:
            return
        url = f"https://gitlab.freedesktop.org/wayland/{name}/-/releases/{version}/downloads/{filename}"
        partial = path.with_suffix(".part")
        run("curl", "--proto", "=https", "--fail", "--location", "--retry", "2",
            "--max-time", "90", "--output", partial, url)
        path = partial
    if hashlib.sha256(path.read_bytes()).hexdigest() != digest:
        raise ValueError(f"SHA-256 mismatch for {path}")
    if not source and path.name != filename:
        path = path.replace(directory / filename)
    return path


def prepare(target, check=False):
    require_tools(["pkg-config"])
    if (shutil.which("wayland-scanner") and
            subprocess.run(["pkg-config", "--exists", *REQUIRED], timeout=10).returncode == 0):
        return {}
    prefix = target.resolve() / f"wayland-{WAYLAND}-{PROTOCOLS}"
    print(f"Using private Wayland {WAYLAND} and wayland-protocols {PROTOCOLS} in {prefix}",
          file=sys.stderr)
    paths = {"PATH": prefix / "bin", "LD_LIBRARY_PATH": prefix / "lib",
             "PKG_CONFIG_PATH": os.pathsep.join(str(prefix / p) for p in ("lib/pkgconfig", "share/pkgconfig"))}
    env = {key: str(path) + (os.pathsep + old if (old := os.getenv(key)) else "")
           for key, path in paths.items()}
    ready = prefix / ".installed"
    if not ready.is_file():
        require_tools(["meson", "ninja", "tar", "xz", "cc"])
        run("pkg-config", "--print-errors", "--exists", "libffi", "expat", timeout=10)
        if check:
            for release in RELEASES:
                archive(prefix, *release, check=True)
            return {}
        prefix.mkdir(parents=True, exist_ok=True)
        with (prefix / ".lock").open("w") as lock:
            fcntl.flock(lock, fcntl.LOCK_EX)
            if not ready.is_file():
                build_env = dict(os.environ, **env)
                with tempfile.TemporaryDirectory(dir=prefix) as tmp:
                    for name, version, digest in RELEASES:
                        source = archive(prefix, name, version, digest, check=False)
                        run("tar", "-xf", source, "-C", tmp)
                        build = Path(tmp) / f"build-{name}"
                        options = ["-Ddocumentation=false", "-Ddtd_validation=false"] if name == "wayland" else []
                        run("meson", "setup", build, Path(tmp) / f"{name}-{version}",
                            "--prefix", prefix, "--libdir", "lib", "--buildtype", "release",
                            "--wrap-mode", "nodownload", "-Dtests=false", *options, env=build_env)
                        run("meson", "install", "-C", build, env=build_env)
                run("pkg-config", "--print-errors", "--exists", *REQUIRED, env=build_env)
                ready.touch()
    return env


if __name__ == "__main__":
    # Append the toolchain paths to GITHUB_ENV (and PATH to GITHUB_PATH in GHA,
    # since container jobs ignore PATH written to GITHUB_ENV).
    env = prepare(Path(os.environ.get("CARGO_TARGET_DIR", "target")))
    github_path = os.environ.get("GITHUB_PATH")
    if github_path and "PATH" in env:
        bin_dir = env.pop("PATH").split(os.pathsep, 1)[0]
        with open(github_path, "a", encoding="utf-8") as stream:
            stream.write(f"{bin_dir}\n")
    for key, value in env.items():
        print(f"{key}={value}")
