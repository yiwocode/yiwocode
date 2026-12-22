"""Exercise the manual RC installer only in a disposable user profile."""

from dataclasses import replace
from pathlib import Path
import os
import tempfile
import unittest
from unittest.mock import patch

from tools import bootstrap, install, packages, signing, verification as check


class InstallTests(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        try:
            check.require_openssl()
        except check.Unavailable as error:
            raise unittest.SkipTest(str(error)) from error

    def setUp(self):
        temp = tempfile.TemporaryDirectory(dir=bootstrap.BUILD)
        self.addCleanup(temp.cleanup)
        self.home = Path(temp.name) / "Test 用户"
        self.home.mkdir(mode=0o700)
        self.data = self.home / ".yiwocode"
        self.data.mkdir(mode=0o700)
        self.sentinel = self.data / "sentinel"
        self.sentinel.write_bytes(b"retained")
        self.channel = Path(temp.name) / "download"
        self.channel.mkdir()
        self.selection = check.Selection("0.1.0-rc.1", "a" * 40, "b" * 40, bootstrap.host())
        self.archives = {}
        for name in self.selection.names():
            exe = name.split("-")[0] + bootstrap.EXE
            self.archives[name] = packages.archive(exe, b"fixture executable", b"license", b"notice",
                                                  dict(version=self.selection.version,
                                                       tree=self.selection.tree, target=bootstrap.host()))
        self.sign()

    def sign(self):
        trust = []
        for name, data in signing.issue(self.selection, self.archives, trust.append).items():
            (self.channel / name).write_bytes(data)
        self.trust, = trust

    def apply(self):
        return install.manual(self.home, self.channel, self.selection, self.trust)

    def tearDown(self):
        self.assertEqual(self.sentinel.read_bytes(), b"retained")
        for path in (".config", "Library", "AppData"):
            self.assertFalse((self.home / path).exists())

    def test_repeat_and_remove(self):
        first = self.apply()
        before = {p.name: p.stat().st_mtime_ns for p in first.iterdir()}
        self.assertEqual(self.apply(), first)
        self.assertEqual(before, {p.name: p.stat().st_mtime_ns for p in first.iterdir()})
        self.assertTrue((first / ("yiwocoded" + bootstrap.EXE)).is_file())
        self.assertIn(b'"startup": false', (first / "receipt.json").read_bytes())
        install.remove(self.home, self.selection)
        self.assertFalse(first.exists())

    def test_corrupt_download_before_writes(self):
        (self.channel / self.selection.names()[0]).write_bytes(b"corrupt")
        with self.assertRaises(ValueError):
            self.apply()
        self.assertEqual(list(self.home.iterdir()), [self.data])

    def test_foreign_target_or_embedded_identity(self):
        original = self.selection
        self.selection = replace(original, target=next(t for t in check.TARGETS if t != original.target))
        with self.assertRaises(ValueError):
            self.apply()
        self.selection = original
        self.archives[original.names()[0]] = self.archives[original.names()[1]]
        self.sign()
        with self.assertRaises(ValueError):
            self.apply()
        self.assertEqual(list(self.home.iterdir()), [self.data])

    def test_preserve_unmanaged_and_modified_files(self):
        version = self.apply()
        foreign = version / "other"
        foreign.write_bytes(b"manual")
        for operation in (self.apply, lambda: install.remove(self.home, self.selection)):
            with self.assertRaises(ValueError):
                operation()
        self.assertEqual(foreign.read_bytes(), b"manual")
        foreign.unlink()
        (version / ("yiwo" + bootstrap.EXE)).write_bytes(b"edited")
        with self.assertRaises(ValueError):
            install.remove(self.home, self.selection)
        self.assertTrue(version.exists())

    @unittest.skipUnless(os.name == "posix", "requires POSIX symlinks")
    def test_redirected_root(self):
        (self.home / install.DIRECTORY).symlink_to(self.data)
        with self.assertRaises(ValueError):
            self.apply()
        self.assertEqual(list(self.data.iterdir()), [self.sentinel])

    def test_stage_failure_before_activation(self):
        with patch.object(install, "write_file", side_effect=OSError("disk full")):
            with self.assertRaises(OSError):
                self.apply()
        self.assertFalse(list((self.home / install.DIRECTORY).iterdir()))
