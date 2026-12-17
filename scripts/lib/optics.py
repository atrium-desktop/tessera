"""Select the Cargo Optics graph and prepare matching native libraries."""

import fcntl
import hashlib
import json
import os
from pathlib import Path
import re
import subprocess
import sys
import tempfile

try:
    import tomllib
except ModuleNotFoundError:
    sys.exit("Session launchers require Python 3.11 or newer (tomllib)")

ROOT = Path(__file__).resolve().parents[2]
OPTICS = "https://github.com/ming2k/optics"
# The pacing probe uses optics-app and optics-window in addition to the desktop stack.
COMPONENTS = ("gfx", "text", "ui", "window", "app")
MODULES = tuple(f"optics-{name}" for name in COMPONENTS) + ("optics-gfx-shaders",)


def run(*cmd, env=None, capture=False):
    result = subprocess.run(cmd, cwd=ROOT, env=env, check=True, text=True,
                            stdout=subprocess.PIPE if capture else sys.stderr)
    return result.stdout.strip() if capture else None


def read_toml(path):
    with path.open("rb") as file:
        return tomllib.load(file)


def cargo_config():
    config = ROOT / ".cargo/config"
    for path in (config, config.with_suffix(".toml")):
        if path.is_symlink() or (path.exists() and not path.is_file()):
            raise ValueError("Expected a regular Cargo configuration file")
    if config.exists() and config.with_suffix(".toml").exists():
        raise ValueError("both Cargo config files exist; keep only one")
    if not config.exists():
        config = config.with_suffix(".toml")
    return config


def bindings():
    deps = read_toml(ROOT / "Cargo.toml")["workspace"]["dependencies"]
    return {name: dep.get("tag") for name, dep in deps.items()
            if isinstance(dep, dict) and dep.get("git") == OPTICS}


def local_checkout():
    config = cargo_config()
    config_data = read_toml(config) if config.exists() else {}
    patches = config_data.get("patch", {})
    if OPTICS in patches and OPTICS + ".git" in patches:
        raise ValueError("duplicate Optics patch sources")
    patch = patches.get(OPTICS, patches.get(OPTICS + ".git"))
    if (ROOT / ".git").exists():
        branch = run("git", "branch", "--show-current", capture=True)
        if (branch == "local") != (patch is not None):
            raise ValueError("Only the local branch uses the Optics patch. Check the worktree configuration.")
    if patch is None:
        for key in config_data.get("env", {}):
            if not key.startswith("OPTICS_") or key in ("OPTICS_SLANGC", "OPTICS_SPIRV_VAL"):
                continue
            raise ValueError(f"remove {key} from {config} to build the locked release")
        return None
    binding = patch.get("optics-build") if isinstance(patch, dict) else None
    path = binding.get("path") if isinstance(binding, dict) else None
    if not isinstance(path, str) or not path:
        raise ValueError(f"incomplete Optics patch in {config}, see .cargo/optics-local.toml")
    local = (ROOT / path).resolve().parent.parent
    # Reject partial patches before unlocked metadata can rewrite Cargo.lock.
    for name in bindings():
        entry = patch.get(name)
        path = entry.get("path") if isinstance(entry, dict) else None
        if not isinstance(path, str) or (ROOT / path).resolve() != local / "crates" / name:
            raise ValueError(f"incomplete Optics patch in {config}, expected {local / 'crates' / name}")
    env = config_data.get("env", {})
    for key, expected in (("OPTICS_SOURCE_DIR", local), ("OPTICS_BUILD_DIR", local / "build")):
        if key in env:
            value = env[key]
            if not isinstance(value, dict) or value.get("relative") is not True or (
                ROOT / value.get("value", "")
            ).resolve() != expected:
                raise ValueError(f"{key} does not match the patched Optics checkout")
    return local


def resolve_optics(local, *, refresh=False):
    # Check what Cargo actually resolved, including inherited config and unused patches.
    flags = [] if local and refresh else ["--locked"]
    graph = json.loads(run("cargo", "metadata", "--format-version=1", *flags, capture=True))
    pins = bindings()
    packages = [p for p in graph["packages"] if p["name"].startswith("optics-")]
    if not pins or sorted(p["name"] for p in packages) != sorted(pins):
        raise ValueError("missing or duplicate Optics bindings in the Cargo dependency graph")
    if local:
        for package in packages:
            expected = local / "crates" / package["name"] / "Cargo.toml"
            if package["source"] or Path(package["manifest_path"]).resolve() != expected:
                raise ValueError(f"Optics patch did not resolve to {expected}")
        return None
    sources = {p["source"] for p in packages}
    if len(sources) != 1 or len(set(pins.values())) != 1:
        raise ValueError("Optics bindings must share one release tag and commit")
    tag = next(iter(pins.values()))
    source = sources.pop() or ""
    revision = source.rsplit("#", 1)[-1]
    if (not re.fullmatch(r"v\d+\.\d+\.\d+", tag or "")
            or not re.fullmatch(r"[0-9a-f]{40}", revision)
            or source != f"git+{OPTICS}?tag={tag}#{revision}"):
        raise ValueError(f"expected locked Optics Git release {tag}, got {source!r}")
    return tag, revision


def digest(path):
    with path.open("rb") as stream:
        return hashlib.file_digest(stream, "sha256").hexdigest()


MANIFEST = ".tessera-optics.json"


def installation_record(prefix, tag, revision):
    files = {}
    for path in sorted(prefix.rglob("*")):
        if path == prefix / MANIFEST:
            continue
        name = str(path.relative_to(prefix))
        if path.is_symlink():
            files[name] = {"link": str(path.readlink())}
        elif path.is_file():
            files[name] = digest(path)
    return {"version": 1, "tag": tag, "revision": revision,
            "architecture": os.uname().machine, "files": files}


def cached(prefix, tag, revision):
    try:
        record = json.loads((prefix / MANIFEST).read_text())
        return (record == installation_record(prefix, tag, revision)
                and installed(prefix, tag[1:]))
    except (OSError, ValueError):
        return False


def installed(prefix, version):
    for module in MODULES:
        pc = prefix / f"lib/pkgconfig/{module}.pc"
        if not pc.is_file() or f"Version: {version}" not in pc.read_text().splitlines():
            return False
    for name in COMPONENTS:
        archive = prefix / f"lib/liboptics_{name}.a"
        if not archive.is_file() or not (prefix / f"lib/liboptics_{name}.so").is_file():
            return False
        with archive.open("rb") as stream:
            if stream.read(8) != b"!<arch>\n" or not stream.read(1):
                return False
        header = prefix / f"include/optics/{name}.h"
        if not header.is_file() or not header.stat().st_size:
            return False
    compiler = prefix / "bin/optics-sc"
    return ((prefix / "include/optics/gfx/shaders/optics_gfx_abi.h").is_file()
            and compiler.is_file() and compiler.stat().st_size > 0 and os.access(compiler, os.X_OK))


def compile_release(src, build, prefix, tag, revision, env):
    """Build exactly the revision Cargo resolved, for CI or a private prefix."""
    run("git", "clone", "--depth=1", "--branch", tag, "--single-branch",
        OPTICS + ".git", src, env=env)
    actual = run("git", "-C", src, "rev-parse", "HEAD", capture=True, env=env)
    if actual != revision:
        raise ValueError(f"Optics {tag} resolves to {actual}, Cargo.lock pins {revision}")
    run("meson", "setup", build, src, "--prefix", prefix, "--libdir=lib",
        "--buildtype=release", "-Dexamples=false", "-Dtests=false", env=env)
    run("meson", "compile", "-C", build, env=env)


def install_release(tag, revision, env):
    cache = Path(env.get("XDG_CACHE_HOME") or Path.home() / ".cache").resolve()
    base = cache / "tessera/optics" / f"{tag}-{revision}" / os.uname().machine
    base.mkdir(parents=True, exist_ok=True)
    prefix = base / "install"
    # Serialize cold builds across worktrees. Meson records the final prefix in
    # .pc files, so stage with DESTDIR and only publish a complete installation.
    with (base / "build.lock").open("a") as lock:
        fcntl.flock(lock, fcntl.LOCK_EX)
        if cached(prefix, tag, revision):
            return prefix
        if env.get("CARGO_NET_OFFLINE", "").lower() in ("1", "true"):
            raise ValueError(f"Optics {tag} cache is missing or invalid and CARGO_NET_OFFLINE is set")
        print(f"Installing Optics {tag} ({revision[:12]}) in {prefix}", file=sys.stderr)
        with tempfile.TemporaryDirectory(dir=base) as tmp:
            src = Path(tmp) / "src"
            build = Path(tmp) / "build"
            stage = Path(tmp) / "stage"
            compile_release(src, build, prefix, tag, revision, env)
            run("meson", "install", "--no-rebuild", "-C", build, "--destdir", stage, env=env)
            staged = stage / prefix.relative_to("/")
            if not installed(staged, tag[1:]):
                raise ValueError(f"incomplete Optics {tag} installation")
            record = installation_record(staged, tag, revision)
            (staged / MANIFEST).write_text(json.dumps(record, indent=2))
            if prefix.exists():
                prefix.rename(Path(tmp) / "incomplete")
            staged.rename(prefix)
    return prefix


def build_env(local, *, for_command=False):
    release = resolve_optics(local)
    env = os.environ.copy()
    # Do not let a previous shell's source, shader or link overrides mix the two modes.
    for key in list(env):
        if key.startswith("OPTICS_") and key not in ("OPTICS_SLANGC", "OPTICS_SPIRV_VAL"):
            del env[key]
    for key in ("PKG_CONFIG_ALL_STATIC", "PKG_CONFIG_ALL_DYNAMIC", "PKG_CONFIG_DISABLE_UNINSTALLED"):
        env.pop(key, None)
    if local:
        build = local / "build"
        # Two launchers can share one sibling Meson tree.
        with (local / "meson.build").open("rb") as lock:
            fcntl.flock(lock, fcntl.LOCK_EX)
            if not (build / "build.ninja").exists():
                run("meson", "setup", build, local, "--buildtype=debugoptimized",
                    "-Dtests=false", "-Dexamples=false", env=env)
            targets = [f"optics_{name}:shared_library" for name in COMPONENTS]
            run("meson", "compile", "-C", build, "optics-sc", *targets, env=env)
        env.update(OPTICS_SOURCE_DIR=str(local), OPTICS_BUILD_DIR=str(build), OPTICS_DYNAMIC="1")
        runtime_libs = [build / "libs" / name for name in COMPONENTS]
    else:
        # Keep unrelated dependency paths, but exclude Optics development trees
        # from both the native build and the downstream installed-library probe.
        paths = [path for path in env.get("PKG_CONFIG_PATH", "").split(os.pathsep)
                 if path and not (Path(path) / "optics-gfx-uninstalled.pc").exists()]
        env["PKG_CONFIG_PATH"] = os.pathsep.join(paths)
        prefix = install_release(*release, env)
        runtime_libs = [prefix / "lib"]
        pc = str(prefix / "lib/pkgconfig")
        env.update(OPTICS_USE_INSTALLED="1", OPTICS_GFX_USE_INSTALLED="1",
                   OPTICS_UI_USE_INSTALLED="1", OPTICS_STATIC="1",
                   PKG_CONFIG_DISABLE_UNINSTALLED="1",
                   PKG_CONFIG_PATH=os.pathsep.join([pc, *paths]))
        for module in MODULES:
            if run("pkg-config", "--variable=prefix", module, env=env, capture=True) != str(prefix):
                raise ValueError(f"pkg-config did not select {module} from {prefix}")
    if for_command:
        # Standalone Meson clients load transitive libraries (app -> UI -> text).
        # The private installation is intentionally outside the system loader cache.
        inherited = env.get("LD_LIBRARY_PATH")
        search = [str(path) for path in runtime_libs]
        if inherited:
            search.append(inherited)
        env["LD_LIBRARY_PATH"] = os.pathsep.join(search)
    return env
