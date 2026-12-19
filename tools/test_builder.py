"""Offline regression tests for the bootstrap boundary."""

import hashlib
import io
import os
from pathlib import Path
import subprocess
import tarfile
import tempfile
import unittest
from unittest.mock import Mock, patch

from tools import bootstrap as boot


class BootstrapTests(unittest.TestCase):
    def setUp(self):
        temp = tempfile.TemporaryDirectory(dir=boot.BUILD / "tmp", prefix="test 构建 ")
        self.addCleanup(temp.cleanup)
        self.base = Path(temp.name)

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
