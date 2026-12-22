"""Package verification uses the trusted build bytes, never the submitted inventory."""

import hashlib
import io
import json
import os
from pathlib import Path
import subprocess
import tempfile
import unittest
from unittest.mock import patch
import zipfile

import build

from tools import bootstrap, packages, web


class PackageTests(unittest.TestCase):
    def setUp(self):
        self.archive = packages.archive("yiwo", b"executable", b"license", b"notices",
                                        {"version": "0.1.0-rc.1", "target": "test"})
        with zipfile.ZipFile(io.BytesIO(self.archive)) as source:
            self.files = {name: source.read(name) for name in source.namelist()}

    def test_impl_notice_is_versioned_and_complete(self):
        with tempfile.TemporaryDirectory(dir=bootstrap.BUILD) as tmp, patch.object(bootstrap, "BUILD", Path(tmp)):
            root = Path(tmp) / "cache/cargo/registry/src/fixture"
            root.mkdir(parents=True)
            dep = dict(id="helper", name="asn1-rs-impl", version="0.2.0", license="MIT/Apache-2.0",
                       manifest_path=str(root / "Cargo.toml"))
            metadata = dict(workspace_members=["server"],
                            packages=[dict(id="server", name="yiwocode-server"), dep],
                            resolve=dict(nodes=[dict(id="server", deps=[dict(pkg="helper",
                                                                            dep_kinds=[dict(kind=None)])]),
                                                dict(id="helper", deps=[])]))
            notices = packages.rust_notices(metadata)
            self.assertIn(b"Copyright (c) 2017 Pierre Chifflier", notices)
            self.assertIn(b"Permission is hereby granted", notices)
            dep["version"] = "0.2.1"
            with self.assertRaisesRegex(ValueError, "Missing license"):
                packages.rust_notices(metadata)

    def test_sealed_assets(self):
        with tempfile.TemporaryDirectory(dir=bootstrap.BUILD) as root:
            dist = Path(root)
            for name in ("app.css", "app.js", "index.html"):
                (dist / name).write_bytes(b"asset")
            receipt = web.inventory(dist, "0.1.0-rc.1")
            (dist / "inventory.txt").write_bytes(receipt.encode())
            self.assertEqual(web.inventory(dist, "0.1.0-rc.1", sealed=True), receipt)
            with self.assertRaises(ValueError):
                web.inventory(dist, "0.1.0-rc.1")
            (dist / "private.map").touch()
            with self.assertRaises(ValueError):
                web.inventory(dist, "0.1.0-rc.1", sealed=True)

    def test_ignored_source_is_not_in_the_index(self):
        with tempfile.TemporaryDirectory(dir=bootstrap.BUILD) as tmp:
            root = Path(tmp)
            subprocess.run(["git", "init", "--quiet"], cwd=root, timeout=10, check=True)
            (root / ".git/info/exclude").write_text("/build/\n*.local\n")
            (root / "build").mkdir()
            (root / "build/output").touch()
            with patch.object(build, "ROOT", root):
                build.source_tree(os.environ)
                (root / "clients/web").mkdir(parents=True)
                (root / "clients/web/.env.production.local").touch()
                with self.assertRaises(ValueError):
                    build.source_tree(os.environ)

    def test_repeatable(self):
        self.assertEqual(self.archive, packages.archive("yiwo", b"executable", b"license",
                                                        b"notices", {"target": "test",
                                                                     "version": "0.1.0-rc.1"}))
        packages.verify(self.archive, self.archive)
        self.assertEqual(set(self.files), {"yiwo", "LICENSE", "THIRD-PARTY.txt", "inventory.json"})
        info = json.loads(self.files.pop("inventory.json"))
        for name, data in self.files.items():
            self.assertEqual(info["files"][name], packages.identity(data))
        self.assertEqual(info["files"]["yiwo"]["sha256"], hashlib.sha256(b"executable").hexdigest())

    def test_unapproved_payloads(self):
        for name, data in [("THIRD-PARTY.txt", None), ("cache/tool", b"cache"),
                           ("config.json", b"{}"), ("yiwo", b"substitute")]:
            with self.subTest(name=name):
                copy = dict(self.files)
                if data is None:
                    del copy[name]
                else:
                    copy[name] = data
                stream = io.BytesIO()
                with zipfile.ZipFile(stream, "w") as out:
                    for file, content in copy.items():
                        out.writestr(file, content)
                with self.assertRaises(ValueError):
                    packages.verify(stream.getvalue(), self.archive)

    def test_refuse_private_material(self):
        for data in (b"", b"-----BEGIN PRIVATE KEY-----", b"ghp_" + b"a" * 36,
                     b"sk-proj-" + b"a" * 40, b'{"setupToken":"fixture-value"}',
                     b'{"accessToken":"synthetic-secret-value"}'):
            with self.assertRaises(ValueError):
                packages.archive("yiwo", data, b"license", b"notices", {})
        for filename in ("cache", "server.pem", "../yiwo", "yiwo.zip"):
            with self.assertRaises(ValueError):
                packages.archive(filename, b"data", b"license", b"notices", {})
        with self.assertRaises(ValueError):
            packages.archive("yiwo", b"data", b"license", b"", {})
