"""Exercise disposable test channels. No installer or candidate is executed."""

from dataclasses import replace
import hashlib
import json
from pathlib import Path
import subprocess
import tempfile
import time
import unittest
from unittest.mock import patch

from tools import bootstrap, signing, verification as check


class PrerequisiteTests(unittest.TestCase):
    def test_missing_tool(self):
        with patch.object(check.shutil, "which", return_value=None):
            with self.assertRaisesRegex(ValueError, "OpenSSL 3"):
                check.require_openssl()

    def test_incompatible_tool(self):
        for version in (b"LibreSSL 3.3.6", b"OpenSSL 1.1.1"):
            with patch.object(check.shutil, "which", return_value="openssl"), patch.object(
                    check, "_invoke", return_value=version) as invoke:
                with self.assertRaisesRegex(ValueError, "OpenSSL 3"):
                    check.require_openssl()
                self.assertEqual(invoke.call_count, 1)

    def test_missing_channel_or_status(self):
        for args in ((), ("test",)):
            with self.assertRaises(TypeError):
                check.Trust(b"public", "fingerprint", 1, 2, *args)


class SigningTests(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        try:
            check.require_openssl()
        except check.Unavailable as error:
            raise unittest.SkipTest(str(error)) from error

    def setUp(self):
        temp = tempfile.TemporaryDirectory(dir=bootstrap.BUILD)
        self.addCleanup(temp.cleanup)
        root = Path(temp.name)
        self.origin = root / "downloads"
        self.origin.mkdir()
        self.selection = check.Selection("0.1.0-rc.1", "a" * 40, "b" * 40, bootstrap.host())
        self.files = {name: (name + " fixture").encode() for name in self.selection.names()}
        self.trust = None

        def register(record):
            self.assertFalse(list(self.origin.iterdir()))
            self.trust = record

        self.bundle = signing.issue(self.selection, self.files, register)
        for name, data in self.bundle.items():
            (self.origin / name).write_bytes(data)

    def verify(self, selection=None, trust=None):
        return check.verify(self.origin, selection or self.selection, trust or self.trust)

    def test_complete_verified_snapshot(self):
        self.assertEqual(set(self.bundle), {*self.files, "manifest.json", "manifest.json.sig"})
        self.assertNotIn(self.trust.public_key, b"".join(self.bundle.values()))
        result = self.verify()
        self.assertEqual(result, self.files)
        (self.origin / next(iter(result))).write_bytes(b"changed later")
        self.assertEqual(result, self.files)
        with self.assertRaises(ValueError):
            self.verify()

    def test_substitutions(self):
        with patch("subprocess.Popen", wraps=subprocess.Popen) as run:
            for name in self.bundle:
                with self.subTest(name=name):
                    path = self.origin / name
                    path.write_bytes(bytes([self.bundle[name][0] ^ 1]) + self.bundle[name][1:])
                    with self.assertRaises(ValueError):
                        self.verify()
                    path.write_bytes(self.bundle[name])
            for changes in (dict(version="0.1.0-rc.2"), dict(commit="c" * 40),
                            dict(tree="d" * 40), dict(target="foreign"),
                            dict(version="0.1.0")):
                with self.assertRaises(ValueError):
                    self.verify(replace(self.selection, **changes))
            for call in run.call_args_list:
                self.assertEqual(Path(call.args[0][0]).name.lower(), "openssl" + bootstrap.EXE)
        value = json.loads(self.bundle["manifest.json"])
        self.assertEqual(value["channel"], "test")
        self.assertEqual(value["tag"], "v0.1.0-rc.1")
        for entry in value["files"]:
            self.assertEqual(entry["target"], self.selection.target)
            self.assertEqual(entry["path"], self.selection.version + "/" + entry["name"])

    def test_wrong_actual_platform(self):
        other = next(t for t in check.TARGETS if t != self.selection.target)
        with self.assertRaises(ValueError):
            self.verify(replace(self.selection, target=other))

    def test_untrusted_record_and_signature(self):
        for changes in (dict(fingerprint="0" * 64), dict(active=False),
                        dict(active=None), dict(channel=None),
                        dict(channel="stable"), dict(expires=int(time.time()) - 1),
                        dict(valid_from=int(time.time()) + 60), dict(public_key=b"invalid")):
            with self.assertRaises(ValueError):
                self.verify(trust=replace(self.trust, **changes))
        other = []
        signed = signing.issue(self.selection, self.files, other.append)
        with self.assertRaises(ValueError):
            self.verify(trust=other[0])
        (self.origin / "manifest.json.sig").write_bytes(signed["manifest.json.sig"])
        with self.assertRaises(ValueError):
            self.verify()

    def test_missing_or_invalid_proof_never_reads_package(self):
        path = self.origin / "manifest.json.sig"
        with patch.object(check, "read", wraps=check.read) as reader:
            for content in (None, b"", b"x" * 64, b"x" * 65):
                if content is None:
                    path.unlink()
                else:
                    path.write_bytes(content)
                with self.assertRaises(ValueError):
                    self.verify()
            self.assertTrue(all(c.args[0].name.startswith("manifest.json")
                                for c in reader.call_args_list))

    def test_inventory_must_be_independently_pinned(self):
        def freeze(files):
            return json.dumps(dict(tree=self.selection.tree, target=self.selection.target,
                                   version=self.selection.version, packages={
                name: {"sha256": hashlib.sha256(data).hexdigest(), "bytes": len(data)}
                for name, data in files.items()})).encode()
        source = self.origin / "packages.json"
        receipt = freeze(self.files)
        source.write_bytes(receipt)
        pin = hashlib.sha256(receipt).hexdigest()
        self.assertEqual(signing.approved(self.origin, self.selection, pin), self.files)
        name = next(iter(self.files))
        (self.origin / name).write_bytes(b"unreviewed")
        with self.assertRaises(ValueError):
            signing.approved(self.origin, self.selection, pin)
        source.write_bytes(freeze({**self.files, name: b"unreviewed"}))
        with self.assertRaises(ValueError):
            signing.approved(self.origin, self.selection, pin)


class PortableSigningTests(unittest.TestCase):
    def test_unicode_checkout(self):
        try:
            check.require_openssl()
        except check.Unavailable as error:
            self.skipTest(str(error))
        original = subprocess.run
        observed = set()

        def inspect(args, **kwargs):
            cwd = Path(kwargs["cwd"])
            for option in ("-out", "-in", "-inkey", "-sigfile"):
                if option in args:
                    name = Path(args[args.index(option) + 1])
                    self.assertTrue(str(name).isascii() and not name.is_absolute())
                    self.assertEqual((cwd / name).resolve().parent.parent, bootstrap.BUILD)
                    observed.add(option)
            return original(args, **kwargs)

        with tempfile.TemporaryDirectory(prefix="Test 构建 ", dir=bootstrap.BUILD) as tmp, \
                patch.object(bootstrap, "BUILD", Path(tmp)), patch.object(subprocess, "run", inspect):
            case = SigningTests("test_complete_verified_snapshot")
            try:
                case.setUp()
                case.test_complete_verified_snapshot()
            finally:
                case.doCleanups()
            self.assertEqual(list(Path(tmp).iterdir()), [])
            self.assertEqual(observed, {"-out", "-in", "-inkey", "-sigfile"})

    def test_no_raw_error(self):
        result = subprocess.CompletedProcess([], 1, b"", b"private failure details")
        with patch.object(subprocess, "run", return_value=result), \
                self.assertRaisesRegex(ValueError, "^Signature operation rejected$"):
            check._invoke("openssl", "version")

    def test_reject_invalid_scratch_paths(self):
        with patch.object(subprocess, "run") as run:
            for path in (Path("key"), bootstrap.ROOT / "key", bootstrap.BUILD / "临时" / "key"):
                with self.assertRaises(ValueError):
                    check._invoke("openssl", "pkey", "-in", path)
            run.assert_not_called()
