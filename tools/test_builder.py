"""Offline regression tests for the bootstrap boundary."""

import hashlib
import io
import os
from pathlib import Path
import shutil
import subprocess
import sys
import tarfile
import tempfile
import unittest
from unittest.mock import Mock, patch

from tools import bootstrap as boot, web


class BootstrapTests(unittest.TestCase):
    def setUp(self):
        temp = tempfile.TemporaryDirectory(dir=boot.BUILD / "tmp", prefix="test 构建 ")
        self.addCleanup(temp.cleanup)
        self.base = Path(temp.name)

    def test_windows_workspace_is_scoped_to_manual_hosted_builds(self):
        from tools import windows_workspace as workspace

        job = dict(GITHUB_ACTIONS="true", RUNNER_ENVIRONMENT="github-hosted",
                   GITHUB_REPOSITORY="yiwocode/yiwocode", GITHUB_EVENT_NAME="workflow_dispatch",
                   GITHUB_JOB="build")
        with patch.object(workspace, "owner_for_build") as owner, patch.object(subprocess, "run") as run:
            for key in job:
                with patch.dict(os.environ, {**job, key: "unexpected"}), patch("sys.platform", "win32"), self.assertRaises(ValueError):
                    workspace.main()
            owner.assert_not_called()
            with patch.dict(os.environ, job, clear=True), patch("sys.platform", "win32"):
                workspace.main()
                owner.return_value.__enter__.assert_called_once()
                run.assert_called_once()
                self.assertEqual(run.call_args.args[0][1:], ["-B", "build.py", "ci", "--provision"])
                owner.return_value.__exit__.assert_called_once()

    def test_windows_fixture_owner_restored_on_failure(self):
        import ctypes
        from tools import windows_workspace as workspace

        api = Mock()
        current = {1: 11, 4: 22}

        def read(handle, kind, buf, length, size):
            ctypes.c_void_p.from_buffer(buf).value = current[kind]
            return True

        def write(handle, kind, ptr, size):
            self.assertEqual(kind, 4)
            current[kind] = ctypes.cast(ptr, ctypes.POINTER(ctypes.c_void_p))[0]
            return True

        api.GetTokenInformation.side_effect = read
        api.SetTokenInformation.side_effect = write
        api.EqualSid.side_effect = lambda a, b: a.value == b.value
        with patch.object(ctypes, "WinDLL", return_value=api, create=True), patch("builtins.print"):
            with self.assertRaisesRegex(RuntimeError, "fixture"):
                with workspace.owner_for_build():
                    self.assertEqual(current[4], current[1])
                    raise RuntimeError("fixture")
            self.assertEqual(current[4], 22)
            api.CloseHandle.assert_called_once()
            current[4] = current[1]
            api.SetTokenInformation.reset_mock()
            with workspace.owner_for_build():
                api.SetTokenInformation.assert_not_called()

    def test_embedded_web_inventory(self):
        for name in ("app.js", "app.css", "index.html"):
            (self.base / name).write_bytes(b"content")
        manifest = web.inventory(self.base, "0.1.0")
        self.assertIn("0.1.0", manifest)
        self.assertEqual(manifest.count(hashlib.sha256(b"content").hexdigest()), 3)
        for unsupported in ("app.js.map", ".env", "config.json"):
            path = self.base / unsupported
            path.write_bytes(b"private")
            with self.assertRaises(ValueError):
                web.inventory(self.base, "0.1.0")
            path.unlink()
        for name in ("app.js", "app.css"):
            path = self.base / name
            path.write_bytes(b"/*# sourceMappingURL=data:application/json;base64,AAAA */")
            with self.assertRaises(ValueError):
                web.inventory(self.base, "0.1.0")
            path.write_bytes(b"content")
        with self.assertRaises(ValueError):
            web.inventory(self.base, "0.1.0\ninvalid")

    def test_embedded_web_build_rejects_drift(self):
        # Exercise the actual build script against a private copy of the verified distribution.
        server = self.base / "crates/server"
        (server / "src").mkdir(parents=True)
        (server / "src/lib.rs").touch()
        (server / "Cargo.toml").write_text(
            '[package]\nname = "web-probe"\nversion.workspace = true\nedition.workspace = true\n'
            '[build-dependencies]\nsha2.workspace = true\ndata-encoding.workspace = true\n')
        shutil.copyfile(boot.ROOT / "crates/server/build.rs", server / "build.rs")
        workspace = (boot.ROOT / "Cargo.toml").read_text(encoding="utf-8")
        (self.base / "Cargo.toml").write_text(
            '[workspace]\nmembers = ["crates/server"]\nresolver = "3"\n'
            + workspace[workspace.index("[workspace.package]"):], encoding="utf-8")
        shutil.copyfile(boot.ROOT / "Cargo.lock", self.base / "Cargo.lock")
        dist = self.base / "build/web/dist"
        shutil.copytree(boot.BUILD / "web/dist", dist)
        env = dict(os.environ, CARGO_TARGET_DIR=str(self.base / "target"),
                   CARGO_BUILD_BUILD_DIR=str(self.base / "target"), YIWOCODE_EMBED_WEB="1")
        command = ["cargo", "check", "--offline"]
        subprocess.run(command, cwd=self.base, env=env, check=True, timeout=180)
        for name, data in (("inventory.txt", b"yiwocode-web 0.0.0-invalid\n" +
                            (dist / "inventory.txt").read_bytes().split(b"\n", 1)[1]),
                           ("app.js", b"changed"), ("app.js.map", b"private")):
            with self.subTest(name=name):
                path = dist / name
                original = path.read_bytes() if path.exists() else None
                path.write_bytes(data)
                failed = subprocess.run([*command, "--locked"], cwd=self.base, env=env,
                                        capture_output=True, timeout=90)
                self.assertNotEqual(failed.returncode, 0)
                self.assertIn(b"Web inventory or version mismatch", failed.stderr)
                if original is None:
                    path.unlink()
                else:
                    path.write_bytes(original)
        subprocess.run([*command, "--locked"], cwd=self.base, env=env, check=True, timeout=90)

    def test_environment_is_private(self):
        with patch.dict(os.environ, CARGO_BUILD_BUILD_DIR="outside", RUSTC_WRAPPER="outside"):
            before = dict(os.environ)
            env = boot.environment(self.base)
            self.assertEqual(before, dict(os.environ))
            self.assertEqual(env["RUSTC_WRAPPER"], "")
            self.assertEqual(env["RUSTC_WORKSPACE_WRAPPER"], "")
            self.assertEqual(env["CARGO_BUILD_TARGET"], boot.host())
            for key in ("HOME", "TEMP", "CARGO_HOME", "CARGO_TARGET_DIR",
                        "CARGO_BUILD_BUILD_DIR", "RUSTUP_HOME", "XDG_CACHE_HOME"):
                self.assertTrue(Path(env[key]).resolve().is_relative_to(self.base))

    def test_checksum_failure_never_extracts(self):
        with patch("urllib.request.urlopen", return_value=io.BytesIO(b"broken")):
            with self.assertRaisesRegex(ValueError, "SHA-256"):
                boot.download("https://invalid/tool.tgz", "0" * 64, self.base)
        self.assertEqual(list(self.base.iterdir()), [])

    def test_missing_mismatched_and_new_tool(self):
        data = b"test tool"
        digest = hashlib.sha256(data).hexdigest()
        with patch("urllib.request.urlopen", return_value=io.BytesIO(data)):
            archive = boot.download("https://invalid/tool.tgz", digest, self.base)
        self.assertEqual(archive.read_bytes(), data)
        self.assertFalse(boot.matches(self.base / "missing", "cargo 1.0"))
        with patch("subprocess.check_output", return_value="cargo 1.10 (abc)"):
            self.assertFalse(boot.matches(archive, "cargo 1.1"))
            self.assertTrue(boot.matches(archive, "cargo 1.10"))

    def test_archive_traversal(self):
        archive = self.base / "component.tar"
        with tarfile.open(archive, "w") as tar:
            tar.addfile(tarfile.TarInfo("release/tool/bin/../../escape"))
        with self.assertRaisesRegex(ValueError, "escapes"):
            boot.unpack(archive, self.base / "stage")
        self.assertFalse((self.base / "escape").exists())

    def test_locked_dependency_change(self):
        # Exercise a new path dependency without a registry or external packages.
        manifest = self.base / "Cargo.toml"
        template = '[package]\nname = "{}"\nversion = "0.1.0"\nedition = "2024"\n'
        for name, root in (("sample", self.base), ("extra", self.base / "extra")):
            (root / "src").mkdir(parents=True)
            (root / "src/lib.rs").touch()
            (root / "Cargo.toml").write_text(template.format(name))
        with manifest.open("a") as stream:
            stream.write("[workspace]\n")
        env = boot.environment(self.base / "build")
        env.update(RUSTC=os.environ["RUSTC"], RUSTDOC=os.environ["RUSTDOC"])
        cargo = ["cargo", "fetch", "--offline"]
        subprocess.run(cargo, cwd=self.base, env=env, check=True)
        lock = self.base / "Cargo.lock"
        old = lock.read_bytes()
        with manifest.open("a") as stream:
            stream.write('[dependencies]\nextra = { path = "extra" }\n')
        failed = subprocess.run([*cargo, "--locked"], cwd=self.base, env=env, capture_output=True)
        self.assertNotEqual(failed.returncode, 0)
        self.assertIn(b"--locked", failed.stderr)
        self.assertEqual(old, lock.read_bytes())
        subprocess.run(cargo, cwd=self.base, env=env, check=True)
        subprocess.run([*cargo, "--locked"], cwd=self.base, env=env, check=True)

    def test_reject_redirected_cache(self):
        cache = self.base / "build" / "cache"
        cache.mkdir(parents=True)
        try:
            (cache / "cargo").symlink_to(self.base, target_is_directory=True)
        except OSError as exc:
            self.skipTest(str(exc))
        with self.assertRaisesRegex(ValueError, "link"):
            boot.environment(cache.parent)

    def test_ancestor_cargo_settings(self):
        config = self.base / ".cargo"
        config.mkdir()
        (config / "config.toml").write_text(
            '[build]\nrustc = "missing-rustc"\nrustdoc = "missing-rustdoc"\n'
            'rustc-wrapper = "missing-wrapper"\nrustc-workspace-wrapper = "missing-wrapper"\n'
            'target = "wasm32-unknown-unknown"\n')
        sample = self.base / "sample"
        (sample / "src").mkdir(parents=True)
        (sample / "src/lib.rs").touch()
        (sample / "Cargo.toml").write_text(
            '[workspace]\n[package]\nname = "probe"\nversion = "0.1.0"\nedition = "2024"\n')
        env = dict(os.environ, CARGO_TARGET_DIR=str(sample / "target"),
                   CARGO_BUILD_BUILD_DIR=str(sample / "target"))
        subprocess.run(["cargo", "build", "--offline"], cwd=sample, env=env, check=True)
        self.assertTrue((sample / "target" / boot.host() / "debug/libprobe.rlib").is_file())

    def test_windows_tool_rename_retries_without_revalidating(self):
        (self.base / "tools").mkdir()
        (self.base / "tmp").mkdir()
        busy = PermissionError("busy")
        busy.winerror = 5
        rename = type(self.base).rename
        attempts = []

        def move(stage, target):
            attempts.append(stage)
            if len(attempts) == 1:
                raise busy
            return rename(stage, target)

        with patch.object(boot, "BUILD", self.base), patch.object(type(self.base), "rename", move):
            valid = Mock(return_value=True)
            with patch("time.sleep"):
                result = boot.provision("sample", [], valid)
                valid.assert_called_once()
        self.assertTrue(result.is_dir())
        self.assertEqual(attempts, [attempts[0]] * 2)

    def test_tool_rename_stops_on_permanent_or_unrelated_errors(self):
        for code, expected in ((32, 6), (17, 1)):
            error = OSError("rename failed")
            error.winerror = code
            with patch.object(type(self.base), "rename", side_effect=error) as rename:
                with patch("time.sleep"), self.assertRaises(OSError) as failure:
                    boot.install_tool(self.base, self.base / "unused")
                self.assertIs(failure.exception, error)
                self.assertEqual(rename.call_count, expected)

    def test_unicode_msvc_assembler(self):
        target = "x86_64-pc-windows-msvc"
        name = "AWS_LC_SYS_PREBUILT_NASM"
        paths = [self.base / str(i) for i in range(3)]
        for path in paths:
            path.mkdir()
        for index in (0, 2):
            (paths[index] / "nasm.exe").touch()
        original = os.pathsep.join([str(paths[0]), str(paths[1]), f'"{paths[2]}"'])
        env = {"PATH": original, "OTHER": "keep"}
        with patch.object(boot, "ROOT", self.base):
            child = boot.cargo_environment(target, env)
            self.assertEqual(child, {"PATH": str(paths[1]), "OTHER": "keep"})
            self.assertEqual(env, {"PATH": original, "OTHER": "keep"})
            self.assertEqual(boot.cargo_environment("x86_64-unknown-linux-gnu", env), env)
            for key in (name, name + "_x86_64_pc_windows_msvc"):
                restricted = {**env, key.lower(): "0"}
                self.assertEqual(boot.cargo_environment(target, restricted), restricted)
        with patch.object(boot, "ROOT", Path("ascii path")):
            self.assertEqual(boot.cargo_environment(target, env), env)

    def test_unicode_cargo_preserves_release_flags(self):
        flags = "--remap-path-prefix=C:/Yiwo 构建=/yiwocode"
        env = {"PATH": str(self.base), "CARGO_ENCODED_RUSTFLAGS": flags}
        with patch.object(boot, "ROOT", self.base):
            child = boot.cargo_environment("x86_64-pc-windows-msvc", env)
            self.assertEqual(child["CARGO_ENCODED_RUSTFLAGS"], flags)
            self.assertNotIn("AWS_LC_SYS_PREBUILT_NASM", child)
            self.assertEqual(child["PATH"], env["PATH"])


class SummaryTests(unittest.TestCase):
    def test_private_output_and_status(self):
        from build import summarize
        from contextlib import redirect_stdout
        for status in (0, 7):
            output = io.StringIO()
            command = [sys.executable, "-B", "-c",
                       f"import sys; print('  1) e2e/example.ts:1:2 private fixture', file=sys.stderr); sys.exit({status})"]
            with tempfile.TemporaryDirectory(dir=boot.BUILD / "tmp") as folder:
                with redirect_stdout(output):
                    self.assertEqual(summarize("check", command, Path(folder)), status)
                report, = Path(folder).glob("*.log")
                self.assertIn("private fixture", report.read_text())
                self.assertNotIn("private fixture", output.getvalue())
                self.assertIn(report.name, output.getvalue())
                self.assertEqual("e2e/example.ts:1:2" in output.getvalue(), bool(status))
                self.assertIn("failed" if status else "passed", output.getvalue())

    def test_local_summary_selection(self):
        import build
        for task in ("check", "web"):
            with patch.dict(os.environ, {}, clear=True), patch.object(sys, "argv", ["build.py", task]), \
                    patch.object(build, "summarize", return_value=9) as run:
                with self.assertRaises(SystemExit) as error:
                    build.main()
                self.assertEqual(error.exception.code, 9)
                self.assertIn("--verbose", run.call_args.args[1])
        for args, env in [(["check", "--verbose"], {}), (["check"], {"CI": "true"}), (["ci"], {})]:
            with patch.dict(os.environ, env, clear=True), patch.object(sys, "argv", ["build.py", *args]), \
                    patch.object(boot, "host", side_effect=ValueError("normal path")):
                with self.assertRaisesRegex(ValueError, "normal path"):
                    build.main()
