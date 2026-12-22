"""Offline upgrade transaction tests on synthetic, signed program pairs."""

from dataclasses import replace
import os
from pathlib import Path
import tempfile
import unittest
from unittest.mock import patch

from tools import bootstrap, install, packages, signing, upgrade, verification


class UpgradeTests(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        try:
            verification.require_openssl()
        except verification.Unavailable as error:
            raise unittest.SkipTest(str(error)) from error

    def issue(self, selection):
        channel = self.root / ("download-" + selection.version)
        channel.mkdir()
        files = {}
        for name, product in zip(selection.names(), install.PROGRAMS):
            info = dict(version=selection.version, tree=selection.tree, target=selection.target)
            files[name] = packages.archive(product, selection.version.encode(), b"terms", b"text", info)
        records = []
        for name, data in signing.issue(selection, files, records.append).items():
            (channel / name).write_bytes(data)
        return channel, records[0]

    def setUp(self):
        temp = tempfile.TemporaryDirectory(dir=bootstrap.BUILD)
        self.addCleanup(temp.cleanup)
        self.root = Path(temp.name)
        self.old = verification.Selection("0.1.0-rc.1", "a" * 40, "b" * 40, bootstrap.host())
        self.new = replace(self.old, version="0.1.0-rc.2", commit="c" * 40, tree="d" * 40)
        old = self.root / self.old.version
        old.mkdir(mode=0o700)
        download, key = self.issue(self.old)
        install.manual(old, download, self.old, key)
        self.data = old / ".yiwocode"
        self.data.mkdir(mode=0o700)
        (self.data / "server.lock").touch()
        (self.data / "yiwocode.sqlite3").write_bytes(b"history")
        self.channel, self.key = self.issue(self.new)
        upgrade.initialize(self.root, self.old)
        self.active = self.root / "active.json"
        self.original = self.active.read_bytes()

    def apply(self):
        upgrade.promote(self.root, self.old, self.new, self.channel, self.key)

    def test_failed_download(self):
        (self.channel / self.new.names()[0]).unlink()
        with patch.object(upgrade, "probe") as probe, self.assertRaises(ValueError):
            self.apply()
        probe.assert_not_called()
        self.assertEqual(self.active.read_bytes(), self.original)

    def test_failed_probe(self):
        def fail(home, selection, trust):
            (home / ".yiwocode/yiwocode.sqlite3").write_bytes(b"broken")
            raise ValueError("failed migration")

        with patch.object(upgrade, "probe", fail), self.assertRaises(ValueError):
            self.apply()
        self.assertEqual(self.active.read_bytes(), self.original)
        self.assertEqual((self.data / "yiwocode.sqlite3").read_bytes(), b"history")

    def test_switch_and_revert(self):
        with patch.object(upgrade, "probe"):
            self.apply()
        self.assertNotEqual(self.active.read_bytes(), self.original)
        upgrade.rollback(self.root, self.new, self.old)
        self.assertEqual(self.active.read_bytes(), self.original)

    def test_no_rollback_after_writes(self):
        with patch.object(upgrade, "probe"):
            self.apply()
        state = self.active.read_bytes()
        (self.root / self.new.version / ".yiwocode/yiwocode.sqlite3").write_bytes(b"later")
        with self.assertRaises(ValueError):
            upgrade.rollback(self.root, self.new, self.old)
        self.assertEqual(self.active.read_bytes(), state)

    @unittest.skipUnless(os.name == "posix", "Requires flock")
    def test_active_writer(self):
        import fcntl
        with (self.data / "server.lock").open("rb") as lock:
            fcntl.flock(lock, fcntl.LOCK_EX)
            with self.assertRaises(BlockingIOError):
                self.apply()
        self.assertEqual(self.active.read_bytes(), self.original)

    def test_expiry_during_snapshot(self):
        original = upgrade.shutil.copytree
        with patch.object(verification.time, "time", return_value=self.key.valid_from) as now:
            def copy(*args, **kwargs):
                result = original(*args, **kwargs)
                now.return_value = self.key.expires
                return result

            with patch.object(upgrade.shutil, "copytree", copy), \
                    patch.object(upgrade.subprocess, "Popen", wraps=upgrade.subprocess.Popen) as start, \
                    self.assertRaisesRegex(ValueError, "Independent test trust required"):
                self.apply()
            self.assertFalse(any("yiwocoded" in str(call.args[0][0]) for call in start.call_args_list))
        self.assertEqual(self.active.read_bytes(), self.original)
        self.assertEqual((self.data / "yiwocode.sqlite3").read_bytes(), b"history")
        self.assertFalse((self.root / self.new.version).exists())

    def test_health_response(self):
        import io
        for body in (b'{"ready":1}', b'{"ready":1.0}', b'{"ready":true,"extra":true}',
                     b'{"ready":false,"ready":true}', b'{"ready":true}' + b' ' * 1024 + b'x'):
            with self.subTest(body=body[:32]), self.assertRaises(ValueError):
                upgrade.check_health(io.BytesIO(body))
        upgrade.check_health(io.BytesIO(b'{"ready":true}'))
