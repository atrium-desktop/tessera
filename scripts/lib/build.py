"""Select a profile once and verify each session build as a unit."""

import fcntl
import hashlib
import json
import os
from pathlib import Path
import re
import sys
import tempfile

from . import optics

# Cargo package names and their installed session executables.
# Optional Miracast binaries (`tessera-cast`, `tessera-cast-capture`) are
# excluded from default session builds (ADR-0338).
PACKAGES = {
    "tessera": "tessera",
    "tessera-idle": "tessera-idle",
    "tessera-lock": "tessera-lock",
    "tessera-settings": "tessera-settings",
    "tessera-shell-client": "tessera-shell",
    "tessera-network-system": "tessera-networkd",
    "tessera-bluetooth-system": "tessera-bluetoothd",
    "tessera-mcp": "tessera-mcp",
    "tessera-nora": "tessera-nora",
}
BINARIES = tuple(PACKAGES.values())
OPTICS_CLIENTS = {"tessera", "tessera-shell", "tessera-lock", "tessera-settings"}


def profile_name(profile, local):
    profile = profile or os.getenv("TESSERA_DEV_PROFILE") or ("release-fast" if local else "release")
    if not re.fullmatch(r"[a-zA-Z0-9_][a-zA-Z0-9_-]*", profile):
        raise ValueError(f"invalid Cargo profile {profile!r}")
    return "dev" if profile == "debug" else profile


def target_dir():
    target = os.getenv("CARGO_TARGET_DIR") or os.getenv("CARGO_BUILD_TARGET_DIR")
    config = optics.cargo_config()
    if not target and config.is_file():
        target = optics.read_toml(config).get("build", {}).get("target-dir")
    return (optics.ROOT / (target or "target")).resolve()


def bin_dir(profile=None):
    """Resolve paths only. Offline replay and explicit measurements need no compiler."""
    return profile_dir(target_dir(), profile_name(profile, optics.local_checkout()))


def profile_dir(target, name):
    return target / ("debug" if name == "dev" else name)


def source_digest(root, inputs):
    # Include uncommitted work, even in an exported source tree without Git metadata.
    h = hashlib.sha256()
    for item in inputs:
        path = root / item
        for file in sorted(path.rglob("*")) if path.is_dir() else [path]:
            if file.is_file():
                h.update(os.fsencode(file.relative_to(root)) + b"\0")
                h.update(bytes.fromhex(optics.digest(file)))
    return h.hexdigest()


def inputs(profile, local):
    root = optics.ROOT
    lock = optics.read_toml(root / "Cargo.lock")
    sources = sorted({pkg["source"] for pkg in lock.get("package", [])
                      if pkg.get("source", "").startswith(f"git+{optics.OPTICS}?")})
    if local:
        native = {"checkout": str(local), "sources": source_digest(
            local, ["Cargo.toml", "crates", "include", "libs", "tools", "meson.build",
                    "meson_options.txt"])}
    else:
        if len(sources) != 1:
            raise ValueError("expected one locked Optics Git revision in Cargo.lock")
        native = {"source": sources[0]}
    return {
        "worktree": str(root), "profile": profile, "optics": native,
        "sources": source_digest(root, ["Cargo.toml", "Cargo.lock", "rust-toolchain.toml",
                                        optics.cargo_config(), "crates"]),
    }


def session_dir(profile, no_build):
    local = optics.local_checkout()
    profile = profile_name(profile, local)
    target = target_dir()
    binaries = profile_dir(target, profile)
    mode = f"dynamic Optics from {local}" if local else "static Optics from locked Git release"
    print(f"Session profile {profile}, {mode}", file=sys.stderr)
    stamp = binaries / ".tessera-session.json"
    if not no_build:
        binaries.mkdir(parents=True, exist_ok=True)
    if not binaries.is_dir():
        raise ValueError(f"missing {binaries}, run the launcher with --build-only")
    # Serialize publication and validation for wrappers sharing a target directory.
    lock_path = binaries / ".tessera-session.lock"
    if no_build and not lock_path.is_file():
        raise ValueError("missing session build record, rebuild with --build-only")
    with lock_path.open("rb" if no_build else "a") as lock:
        fcntl.flock(lock, fcntl.LOCK_SH if no_build else fcntl.LOCK_EX)
        if no_build:
            if not stamp.is_file():
                raise ValueError("missing session build record, rebuild with --build-only")
            try:
                record = json.loads(stamp.read_text())
            except ValueError as error:
                raise ValueError("invalid session build record, rebuild with --build-only") from error
            if not isinstance(record, dict) or record.get("inputs") != inputs(profile, local):
                raise ValueError("session sources or Optics changed, rebuild with --build-only")
        else:
            env = optics.build_env(local)
            before = inputs(profile, local)
            packages = [arg for package in PACKAGES for arg in ("-p", package)]
            optics.run("cargo", "build", "--locked", "--profile", profile, "--target-dir", target,
                       *packages, env=env)
            if before != inputs(profile, local):
                raise ValueError("sources changed during compilation, rerun the build")
        libraries = verify_binaries(binaries, local)
        hashes = {name: optics.digest(binaries / name) for name in BINARIES}
        hashes.update({str(lib): optics.digest(lib) for lib in sorted(libraries)})
        if no_build:
            if record.get("binaries") != hashes:
                raise ValueError("session binaries changed, rebuild with --build-only")
        else:
            with tempfile.TemporaryDirectory(dir=binaries) as temp:
                pending = Path(temp) / stamp.name
                pending.write_text(json.dumps({"inputs": before, "binaries": hashes}, indent=2))
                pending.replace(stamp)
    return binaries


def verify_binaries(binaries, local):
    libraries = set()
    pending = [binaries / name for name in BINARIES]
    while pending:
        binary = pending.pop()
        if not binary.is_file() or (binary.parent == binaries and not os.access(binary, os.X_OK)):
            raise ValueError(f"missing {binary}, run the launcher with --build-only first")
        section = optics.run("readelf", "-d", "--wide", binary, capture=True)
        needed = re.findall(r"\(NEEDED\).*?\[((?:.*/)?liboptics_[a-z0-9_]+\.so[^\]]*)\]", section)
        components = {Path(lib).name.removeprefix("liboptics_").split(".")[0] for lib in needed}
        if (not local and needed) or (local and binary.name in OPTICS_CLIENTS
                                     and not {"gfx", "ui"} <= components):
            raise ValueError(f"wrong Optics linkage in {binary}, rebuild with --build-only")
        paths = re.findall(r"\((?:RUNPATH|RPATH)\).*?\[([^\]]*)\]", section)
        search = [Path(entry.replace("$ORIGIN", str(binary.parent))).resolve()
                  for path in paths for entry in path.split(os.pathsep) if entry]
        for library in needed:
            component = Path(library).name.removeprefix("liboptics_").split(".")[0]
            expected = local / "build/libs" / component / Path(library).name
            found = next((path / library for path in search if (path / library).is_file()), None)
            if found != expected:
                raise ValueError(f"{binary} needs {expected}, rebuild with --build-only")
            if expected not in libraries:
                # Meson libraries carry their own $ORIGIN paths for transitive dependencies.
                libraries.add(expected)
                pending.append(expected)
    return libraries
