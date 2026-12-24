"""Session launcher tests. No network, real user session or native toolchain required."""

import json
import os
from pathlib import Path
import shutil
import subprocess
import sys
import tempfile
import unittest
from unittest.mock import patch

from lib import build, optics, session

SCRIPTS = Path(__file__).resolve().parents[1]


VERSION = "1.2.3"
REV = "a" * 40
SOURCE = f"git+{optics.OPTICS}?rev={REV}#{REV}"


class LogindSessionTests(unittest.TestCase):
    @patch.dict(os.environ, {"TESSERA_DEV_LOGIND_SESSION": "7"})
    @patch("subprocess.check_output")
    def test_service_only_uses_the_callers_active_local_vt(self, login):
        info = dict(Id="7", User=str(os.getuid()), Class="user", Type="tty",
                    Remote="no", LockedHint="no", Active="yes", VTNr="2", TTY="tty2", Seat="seat0")
        for key, value in dict(Id="8", User="-1", Active="no", LockedHint="yes",
                               Remote="yes", TTY="tty3", Seat="", Type="wayland").items():
            with self.subTest(key=key):
                login.return_value = "\n".join(f"{k}={v}" for k, v in dict(info, **{key: value}).items())
                with self.assertRaises(ValueError):
                    session.vt_name()
        login.return_value = "\n".join(f"{k}={v}" for k, v in info.items())
        self.assertEqual(session.vt_name(), "tty2")
        self.assertEqual(os.environ["XDG_SESSION_ID"], "7")
        self.assertEqual(os.environ["XDG_VTNR"], "2")
        self.assertEqual(os.environ["LIBSEAT_BACKEND"], "logind")


class SessionBuildTests(unittest.TestCase):
    def setUp(self):
        tmp = tempfile.TemporaryDirectory()
        self.addCleanup(tmp.cleanup)
        self.root = Path(tmp.name) / "checkout"
        self.config = self.root / ".cargo/config.toml"
        self.config.parent.mkdir(parents=True)
        self.local = self.root.parent / "optics"
        self.local.mkdir()
        (self.local / "meson.build").touch()
        self.lib = self.local / "build/libs/gfx/liboptics_gfx.so.1.2.3"
        self.lib.parent.mkdir(parents=True)
        self.lib.touch()
        self.ui = self.local / "build/libs/ui/liboptics_ui.so.1.2.3"
        self.text = self.local / "build/libs/text/liboptics_text.so.1.2.3"
        for lib in (self.ui, self.text):
            lib.parent.mkdir(parents=True)
            lib.touch()
        self.search = f"{self.lib.parent}:{self.ui.parent}:{self.text.parent}"
        self.enterContext(patch.object(optics, "ROOT", self.root))
        self.enterContext(patch.dict(os.environ, {"XDG_CACHE_HOME": tmp.name}, clear=True))
        self.env = dict(os.environ)
        (self.root / "Cargo.toml").write_text(
            f'[workspace.dependencies]\noptics-build = {{git="{optics.OPTICS}",rev="{REV}"}}\n'
        )
        (self.root / "Cargo.lock").write_text(f'[[package]]\nsource = "{SOURCE}"\n')
        self.calls = []
        self.source = SOURCE
        self.dynamic = False
        self.enterContext(patch.object(optics, "run", self.command))

    def test_launchers_reject_mismatched_worktrees(self):
        (self.root / ".git").touch()
        with patch.object(optics, "run", return_value="local"), self.assertRaisesRegex(ValueError, "local branch"):
            optics.local_checkout()
        self.config.write_text(f'[patch."{optics.OPTICS}"]\n')
        with patch.object(optics, "run", return_value="main"), self.assertRaisesRegex(ValueError, "local branch"):
            optics.local_checkout()

    def command(self, *args, env=None, capture=False):
        self.calls.append((args, env))
        if args[:2] == ("cargo", "metadata"):
            return json.dumps({"packages": [{
                "name": "optics-build", "version": VERSION, "source": self.source,
                "manifest_path": str(self.local / "crates/optics-build/Cargo.toml"),
            }]})
        if args[0] == "git" and "rev-parse" in args:
            return REV
        if args[:2] == ("meson", "install"):
            setup = next(cmd for cmd, _ in self.calls if cmd[:2] == ("meson", "setup"))
            prefix = setup[setup.index("--prefix") + 1]
            staged = args[-1] / prefix.relative_to("/")
            for module in optics.MODULES:
                pc = staged / f"lib/pkgconfig/{module}.pc"
                pc.parent.mkdir(parents=True, exist_ok=True)
                pc.write_text("Version: 1.2.3\n")
            for name in optics.COMPONENTS:
                (staged / f"lib/liboptics_{name}.a").write_bytes(b"!<arch>\nfixture")
                (staged / f"lib/liboptics_{name}.so").write_bytes(b"library")
                header = staged / f"include/optics/{name}.h"
                header.parent.mkdir(parents=True, exist_ok=True)
                header.write_text("/* fixture */")
            shader_abi = staged / "include/optics/gfx/shader_abi.h"
            shader_abi.parent.mkdir(parents=True)
            shader_abi.touch()
        if args[0] == "pkg-config":
            return str(Path(env["PKG_CONFIG_PATH"].split(os.pathsep)[0]).parents[1])
        if args[0] == "readelf":
            if args[-1] == self.ui:
                return f"(NEEDED) [{self.text.name}]\n(RUNPATH) [$ORIGIN/../text]"
            if self.dynamic and args[-1].name in build.OPTICS_CLIENTS:
                return (f"(NEEDED) [{self.lib.name}]\n(NEEDED) [{self.ui.name}]\n"
                        f"(RPATH) [{self.search}]")
            return ""

    def binaries(self, profile):
        directory = self.root / "target" / profile
        directory.mkdir(parents=True)
        for name in build.BINARIES:
            (directory / name).touch(mode=0o755)
        return directory

    def enable_patch(self):
        self.config.write_text(
            f"[patch.'{optics.OPTICS}'] # developer checkout\n"
            'optics-build = { path = "../optics/crates/optics-build" }\n'
        )
        self.source = None
        self.dynamic = True

    def test_canonical_ignores_sibling_and_shell_overrides(self):
        os.environ.update(OPTICS_BUILD_DIR="stale", OPTICS_DYNAMIC="1", OPTICS_SOURCE_DIR="stale")
        sibling_pc = self.local / "build/meson-uninstalled"
        sibling_pc.mkdir()
        (sibling_pc / "optics-gfx-uninstalled.pc").touch()
        os.environ["PKG_CONFIG_PATH"] = f"{sibling_pc}:/other/pc"
        self.config.write_text('[alias]\nx = "check"\n')
        expected = self.binaries("release")
        self.assertEqual(build.session_dir("", False), expected)
        cargo = [(cmd, env) for cmd, env in self.calls if cmd[0] == "cargo"]
        self.assertTrue(all("--locked" in cmd for cmd, _ in cargo))
        cmd, env = cargo[-1]
        self.assertIn("release", cmd)
        self.assertIn("tessera-shell-client", cmd)
        self.assertEqual(env["OPTICS_STATIC"], "1")
        self.assertIn(REV, env["PKG_CONFIG_PATH"])
        self.assertNotIn(str(sibling_pc), env["PKG_CONFIG_PATH"])
        self.assertTrue(env["PKG_CONFIG_PATH"].endswith(":/other/pc"))
        for key in ("OPTICS_BUILD_DIR", "OPTICS_DYNAMIC", "OPTICS_SOURCE_DIR"):
            self.assertNotIn(key, env)
        self.assertTrue(any("fetch" in cmd and REV in cmd for cmd, _ in self.calls))

    def test_local_uses_locked_graph_and_builds_dynamic(self):
        self.enable_patch()
        os.environ.update(PKG_CONFIG_ALL_STATIC="1", PKG_CONFIG_DISABLE_UNINSTALLED="1")
        expected = self.binaries("release-fast")
        self.assertEqual(build.session_dir("", False), expected)
        self.assertFalse(any(cmd[0] == "git" for cmd, _ in self.calls))
        cmd, env = next(call for call in self.calls if call[0][:2] == ("cargo", "build"))
        metadata = next(cmd for cmd, _ in self.calls if cmd[:2] == ("cargo", "metadata"))
        self.assertIn("--locked", metadata)
        self.assertIn("--locked", cmd)
        self.assertEqual(env["OPTICS_BUILD_DIR"], str(self.local / "build"))
        self.assertEqual(env["OPTICS_DYNAMIC"], "1")
        self.assertNotIn("PKG_CONFIG_ALL_STATIC", env)
        self.assertNotIn("PKG_CONFIG_DISABLE_UNINSTALLED", env)
        compile_cmd = next(cmd for cmd, _ in self.calls if cmd[:2] == ("meson", "compile"))
        self.assertIn("optics_app:shared_library", compile_cmd)
        self.assertIn("optics_window:shared_library", compile_cmd)

    def test_private_library_search_path_is_scoped_to_commands(self):
        os.environ["LD_LIBRARY_PATH"] = "/third-party"
        session_env = optics.build_env(None)
        env = optics.build_env(None, for_command=True)
        lib = Path(env["PKG_CONFIG_PATH"].split(":")[0]).parent
        self.assertEqual(env["LD_LIBRARY_PATH"], f"{lib}:/third-party")
        self.enable_patch()
        env = optics.build_env(self.local, for_command=True)
        self.assertIn(str(self.local / "build/libs/app"), env["LD_LIBRARY_PATH"].split(":"))
        self.assertEqual(session_env["LD_LIBRARY_PATH"], "/third-party")
        self.assertEqual(os.environ["LD_LIBRARY_PATH"], "/third-party")

    def test_profile_override_does_not_change_source(self):
        expected = self.binaries("debug")
        self.assertEqual(build.session_dir("debug", False), expected)
        cmd, env = next(call for call in self.calls if call[0][:2] == ("cargo", "build"))
        self.assertIn("dev", cmd)
        self.assertIn("--locked", cmd)
        self.assertEqual(env["OPTICS_STATIC"], "1")

    def test_warm_cache_works_offline_and_incomplete_cache_is_repaired(self):
        prefix = optics.install_release(VERSION, REV, self.env)
        self.calls.clear()
        offline = dict(self.env, CARGO_NET_OFFLINE="true")
        self.assertEqual(optics.install_release(VERSION, REV, offline), prefix)
        self.assertEqual(self.calls, [])
        (prefix / "lib/liboptics_ui.a").unlink()
        with self.assertRaisesRegex(ValueError, "OFFLINE"):
            optics.install_release(VERSION, REV, offline)
        self.assertEqual(optics.install_release(VERSION, REV, self.env), prefix)
        self.assertTrue(optics.installed(prefix, "1.2.3"))

    def test_cache_detects_corruption_and_manifest_substitution(self):
        prefix = optics.install_release(VERSION, REV, self.env)
        offline = dict(self.env, CARGO_NET_OFFLINE="true")
        for path in ("lib/liboptics_gfx.a", "include/optics/ui.h", "include/optics/gfx/shader_abi.h", optics.MANIFEST):
            with self.subTest(path=path):
                (prefix / path).write_bytes(b"corrupt")
                with self.assertRaisesRegex(ValueError, "OFFLINE"):
                    optics.install_release(VERSION, REV, offline)
                optics.install_release(VERSION, REV, self.env)
                self.assertTrue(optics.cached(prefix, VERSION, REV))
        self.assertFalse(optics.cached(prefix, VERSION, "b" * 40))

    def test_invalid_install_is_never_published(self):
        def corrupt_staging(*args, **kwargs):
            result = self.command(*args, **kwargs)
            if args[:2] == ("meson", "install"):
                next(args[-1].rglob("liboptics_ui.a")).write_bytes(b"")
            return result
        with patch.object(optics, "run", corrupt_staging):
            with self.assertRaisesRegex(ValueError, "incomplete Optics"):
                optics.install_release(VERSION, REV, self.env)
        self.assertFalse(list(self.root.parent.rglob(optics.MANIFEST)))

    def test_locked_source_must_match_the_manifest_commit(self):
        self.assertEqual(optics.resolve_optics(None), (VERSION, REV))
        for source in (SOURCE[:-1] + "b", SOURCE.replace(REV, "b" * 40)):
            with self.subTest(source=source), self.assertRaisesRegex(ValueError, "locked Optics"):
                self.source = source
                optics.resolve_optics(None)

    def test_native_build_preserves_existing_source_tree(self):
        with self.assertRaises(FileExistsError):
            optics.compile_release(self.local, self.local / "build", self.root, VERSION, REV, self.env)
        self.assertFalse(self.calls)

    def test_wrong_checkout_stops_before_meson(self):
        with self.assertRaisesRegex(ValueError, "Cargo.lock pins"):
            optics.install_release(VERSION, "b" * 40, self.env)
        self.assertFalse(any(cmd[0] == "meson" for cmd, _ in self.calls))

    def test_unused_patch_or_unexpected_path_dependency_fails(self):
        self.source = None
        with self.assertRaisesRegex(ValueError, "locked Optics"):
            build.session_dir("", False)
        self.enable_patch()
        self.source = SOURCE
        with self.assertRaisesRegex(ValueError, "did not resolve"):
            build.session_dir("", False)

    def test_no_build_checks_existing_binaries_without_preparing_dependencies(self):
        expected = self.binaries("release")
        build.session_dir("", False)
        self.calls.clear()
        self.assertEqual(build.session_dir("", True), expected)
        self.dynamic = True
        with self.assertRaisesRegex(ValueError, "--build-only"):
            build.session_dir("", True)
        self.assertTrue(all(cmd[0] == "readelf" for cmd, _ in self.calls))

    def test_only_explicit_setup_refreshes_local_resolution(self):
        self.enable_patch()
        optics.resolve_optics(self.local, refresh=True)
        self.assertNotIn("--locked", self.calls[-1][0])
        self.source = SOURCE
        optics.resolve_optics(None, refresh=True)
        self.assertIn("--locked", self.calls[-1][0])

    def test_config_must_be_a_regular_file(self):
        self.config.symlink_to(self.root / "missing")
        with self.assertRaisesRegex(ValueError, "regular Cargo"):
            optics.cargo_config()

    def test_reject_shadowed_config_and_mismatched_native_source(self):
        self.enable_patch()
        shadow = self.config.with_suffix("")
        shadow.touch()
        with self.assertRaisesRegex(ValueError, "both Cargo"):
            optics.local_checkout()
        shadow.unlink()
        with self.config.open("a") as file:
            file.write('[env]\nOPTICS_BUILD_DIR = {value="../other/build",relative=true}\n')
        with self.assertRaisesRegex(ValueError, "OPTICS_BUILD_DIR"):
            optics.local_checkout()
        self.assertEqual(self.calls, [])

    def test_partial_patch_is_not_a_release_build(self):
        self.config.write_text(f"[patch.'{optics.OPTICS}']\noptics-ui = {{path='x'}}\n")
        with self.assertRaisesRegex(ValueError, "incomplete Optics patch"):
            build.session_dir("", False)
        self.assertEqual(self.calls, [])

    def test_partial_or_mixed_patch_cannot_rewrite_lock(self):
        self.enable_patch()
        with (self.root / "Cargo.toml").open("a") as file:
            file.write(f'optics-ui = {{git="{optics.OPTICS}",rev="{REV}"}}\n')
        for extra in ("", 'optics-ui = {path="../other/crates/optics-ui"}\n'):
            with self.config.open("a") as file:
                file.write(extra)
            with self.assertRaisesRegex(ValueError, "incomplete Optics patch"):
                build.session_dir(None, False)
        self.assertEqual(self.calls, [])

    def test_no_build_rejects_changed_shared_libraries_and_shadowed_rpath(self):
        self.enable_patch()
        self.binaries("release-fast")
        build.session_dir("", False)
        for lib in (self.lib, self.ui, self.text):
            lib.write_bytes(b"changed")
            with self.assertRaisesRegex(ValueError, "binaries changed"):
                build.session_dir("", True)
            lib.write_bytes(b"")
        shadow = self.lib.parent.with_name("gfx-old")
        shadow.mkdir()
        (shadow / self.lib.name).touch()
        self.search = f"{shadow}:{self.search}"
        with self.assertRaisesRegex(ValueError, "needs .*liboptics_gfx"):
            build.session_dir("", True)

    def test_no_build_rejects_changed_local_headers(self):
        self.enable_patch()
        self.binaries("release-fast")
        build.session_dir("", False)
        (self.local / "include").mkdir()
        (self.local / "include/optics.h").touch()
        with self.assertRaisesRegex(ValueError, "sources or Optics"):
            build.session_dir("", True)

    def test_no_build_checks_companions_in_custom_target_dir(self):
        expected = self.binaries("release")
        target = self.root / "build directory"
        expected.parent.rename(target)
        os.environ["CARGO_TARGET_DIR"] = target.name
        build.session_dir("", False)
        self.assertEqual(build.session_dir("", True), target / "release")
        (target / "release/tessera-shell").unlink()
        with self.assertRaisesRegex(ValueError, "missing .*tessera-shell"):
            build.session_dir("", True)

    def test_no_build_rejects_outdated_local_soname(self):
        self.enable_patch()
        self.binaries("release-fast")
        build.session_dir("", False)
        self.lib.unlink()
        with self.assertRaisesRegex(ValueError, "needs .*liboptics_gfx"):
            build.session_dir("", True)

    def test_no_build_rejects_unrecorded_outputs_and_changed_inputs(self):
        binaries = self.binaries("release")
        original = set(binaries.iterdir())
        with self.assertRaisesRegex(ValueError, "build record"):
            build.session_dir("", True)
        self.assertEqual(set(binaries.iterdir()), original)
        build.session_dir("", False)
        (binaries / "tessera-idle").write_bytes(b"replaced")
        with self.assertRaisesRegex(ValueError, "binaries changed"):
            build.session_dir("", True)
        (binaries / "tessera-idle").write_bytes(b"")
        (self.root / "crates").mkdir()
        (self.root / "crates/file.rs").write_text("changed")
        with self.assertRaisesRegex(ValueError, "sources or Optics"):
            build.session_dir("", True)
        (self.root / "crates/file.rs").unlink()
        (self.root / "Cargo.lock").write_text(f'[[package]]\nsource = "{SOURCE[:-1]}b"\n')
        with self.assertRaisesRegex(ValueError, "sources or Optics"):
            build.session_dir("", True)

    def test_paths_isolate_worktrees_instances_backends_and_targets(self):
        os.environ["XDG_RUNTIME_DIR"] = str(self.root)
        paths = session.paths("nested", None, build.bin_dir())
        other = []
        for backend, instance in [("nested", "two"), ("drm", "default")]:
            other.append(session.paths(backend, instance, build.bin_dir()))
        with patch.object(optics, "ROOT", self.local):
            other.append(session.paths("nested", None, build.bin_dir()))
        with patch.dict(os.environ, CARGO_TARGET_DIR="other"):
            other.append(session.paths("nested", None, build.bin_dir()))
        for key in paths:
            self.assertEqual(len({paths[key], *(entry[key] for entry in other)}), 5)
        for bad in ("..", "a/b", "."):
            with self.assertRaisesRegex(ValueError, "invalid instance"):
                session.paths("nested", bad, build.bin_dir())

    def test_cargo_config_target_dir_and_env_precedence(self):
        self.config.write_text('[build]\ntarget-dir = "outputs"\n')
        self.assertEqual(build.bin_dir(), self.root / "outputs/release")
        os.environ["CARGO_TARGET_DIR"] = "custom"
        self.assertEqual(build.bin_dir(), self.root / "custom/release")

    def test_capture_directory_honors_patch_and_profile_without_building(self):
        self.assertEqual(build.bin_dir(), self.root / "target/release")
        self.enable_patch()
        self.assertEqual(build.bin_dir(), self.root / "target/release-fast")
        os.environ.update(TESSERA_DEV_PROFILE="debug", CARGO_TARGET_DIR="custom")
        self.assertEqual(build.bin_dir(), self.root / "custom/debug")
        self.assertEqual(build.bin_dir("release"), self.root / "custom/release")
        self.assertEqual(self.calls, [])

    def test_nested_isolation_preview_and_argument_forwarding(self):
        binaries = self.binaries("release")
        os.environ.update(HOME=str(self.root), WAYLAND_DISPLAY="test",
                          XDG_RUNTIME_DIR=str(self.root))
        build.session_dir("", False)
        with patch("os.execvpe") as launch, patch("os.chdir"), patch("os.umask"):
            session.launch("nested", ["--no-build", "--", "--version"])
        program, command, env = launch.call_args.args
        self.assertEqual(command, [program, "--version"])
        self.assertEqual(env["TESSERA_BACKEND"], "nested")
        self.assertEqual(env["TESSERA_PREVIEW"], "control-center")
        config = Path(env["XDG_CONFIG_HOME"]) / "tessera/config.toml"
        settings = optics.read_toml(config)["ipc"]["scope_executables"]
        self.assertEqual(settings["tessera-settings"], [str(binaries / "tessera-settings")])
        self.assertFalse((self.root / ".config/tessera/config.toml").exists())
        config.write_text("schema_version = 2\n")
        with patch.dict(os.environ, TESSERA_PREVIEW=""):
            env = session.environment("nested", binaries, session.paths("nested", None, binaries))
        self.assertNotIn("TESSERA_PREVIEW", env)
        self.assertEqual(config.read_text(), "schema_version = 2\n")

    def test_instance_lock_excludes_another_process_in_same_ipc_directory(self):
        def attempt(directory):
            return subprocess.run(
                [sys.executable, "-B", "-c",
                 "import sys, pathlib; from lib.session import instance_lock\n"
                 "with instance_lock(pathlib.Path(sys.argv[1])): pass", directory],
                cwd=SCRIPTS, capture_output=True, text=True, timeout=10)

        with session.instance_lock(self.root):
            duplicate = attempt(self.root)
            self.assertNotEqual(duplicate.returncode, 0)
            self.assertIn("already running", duplicate.stderr)
            self.assertEqual(attempt(self.root / "other").returncode, 0)
        self.assertEqual(attempt(self.root).returncode, 0)

    def test_drm_guards_and_environment(self):
        with patch("os.getuid", return_value=0), self.assertRaisesRegex(ValueError, "root"):
            session.check_session("drm")
        with patch("os.getuid", return_value=1000), patch("os.isatty", return_value=False):
            with self.assertRaisesRegex(ValueError, "spare Linux VT"):
                session.check_session("drm")
        os.environ.update(XDG_RUNTIME_DIR=str(self.root), WAYLAND_DISPLAY="test",
                          DISPLAY=":0", WAYLAND_SOCKET="3", HOME=str(self.root))
        dirs = session.paths("drm", "tty3", build.bin_dir())
        env = session.environment("drm", build.bin_dir(), dirs)
        self.assertEqual(env["TESSERA_BACKEND"], "drm")
        self.assertFalse(set(env) & {"WAYLAND_DISPLAY", "WAYLAND_SOCKET", "DISPLAY"})

    def test_launchers_forward_options_and_propagate_failures(self):
        scripts = self.root / "scripts"
        scripts.mkdir()
        for backend in ("nested", "drm"):
            launcher = scripts / f"run-{backend}-session.sh"
            shutil.copy(SCRIPTS / launcher.name, launcher)
            helper = scripts / "dev.py"
            helper.write_text("import sys\nprint(' '.join(sys.argv[1:]))\n")
            result = subprocess.run(["sh", launcher, "--build-only", "--profile=debug"],
                                    capture_output=True, text=True, check=True)
            self.assertEqual(result.stdout.strip(), f"{backend} --build-only --profile=debug")
            helper.write_text("raise SystemExit(17)\n")
            result = subprocess.run(["sh", launcher, "--build-only"], capture_output=True)
            self.assertEqual(result.returncode, 17)

    def test_systemd_override_reuses_build_and_preserves_previous_on_failure(self):
        binaries = self.binaries("release")
        build.session_dir("", False)
        original = SCRIPTS
        scripts = self.root / "scripts"
        shutil.copytree(original / "lib", scripts / "lib")
        for name in ("dev.py", "use-systemd-session.sh"):
            shutil.copy(original / name, scripts)
        for name, body in (("systemctl", "exit 0"), ("readelf", "exit 0"), ("id", "echo 1000")):
            tool = scripts / name
            tool.write_text(f"#!/bin/sh\n{body}\n")
            tool.chmod(0o755)
        env = dict(os.environ, PATH=f"{scripts}:{Path(sys.executable).parent}:{os.defpath}",
                   XDG_CONFIG_HOME=str(self.root / "config"), XDG_RUNTIME_DIR=str(self.root / "run"))

        def invoke(*args, check=True):
            return subprocess.run(["sh", scripts / "use-systemd-session.sh", *args],
                                  env=env, capture_output=True, text=True, check=check)

        override = Path("systemd/user/tessera.service.d/99-tessera-dev.conf")
        runtime = self.root / "run" / override
        persistent = self.root / "config" / override
        invoke("--no-build")
        self.assertIn(f"ExecStart={binaries}/tessera", persistent.read_text())
        (binaries / "tessera-lock").write_bytes(b"stale")
        self.assertNotEqual(invoke("--no-build", "--runtime", check=False).returncode, 0)
        self.assertTrue(persistent.exists())
        self.assertFalse(runtime.exists())
        (binaries / "tessera-lock").write_bytes(b"")
        invoke("--no-build", "--runtime")
        self.assertFalse(persistent.exists())
        self.assertTrue(runtime.exists())
        invoke("--revert")
        self.assertFalse(runtime.exists())

    def test_hook_and_launcher_agree_on_patch_with_comments(self):
        self.enable_patch()
        scripts = self.root / "scripts"
        scripts.mkdir()
        original = SCRIPTS
        shutil.copytree(original / "lib", scripts / "lib")
        shutil.copy(original / "dev.py", scripts)
        subprocess.run(["git", "init", "-q", "-b", "local"], cwd=self.root, check=True)
        subprocess.run(["git", "add", "Cargo.lock"], cwd=self.root, check=True)
        hook = original.parent / ".githooks/pre-commit"
        result = subprocess.run(["sh", hook], cwd=self.root, capture_output=True, text=True)
        self.assertNotEqual(result.returncode, 0)
        self.assertIn("refusing to commit a locally patched Cargo.lock", result.stderr)
