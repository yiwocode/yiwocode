"""Check the source identity required by automatic tag builds."""

import unittest
from tools import tagged


class TagTests(unittest.TestCase):
    def test_matching_versions(self):
        for version in ("1.0.2", "0.1.0-rc.1", "12.10.11-rc.20"):
            self.assertEqual(tagged.validate("refs/tags/v" + version, version, version), version)

    def test_unsupported_refs(self):
        for value in ("", "0.1.0-rc.0", "1.2", "1.2.3-rc.01", "01.2.3", "1.2.3/extra", "1.2.3\n"):
            with self.assertRaises(ValueError):
                tagged.validate("refs/tags/v" + value, value, value)
        with self.assertRaises(ValueError):
            tagged.validate("refs/heads/v1.0.0", "1.0.0", "1.0.0")

    def test_mismatch(self):
        for rust, web in (("1.2.3", "1.2.4"), ("1.2.4", "1.2.3"), ("1.2.4", "1.2.4")):
            with self.assertRaises(ValueError):
                tagged.validate("refs/tags/v1.2.3", rust, web)

    def test_tag_inventory(self):
        from pathlib import Path
        import tempfile

        version, target, tree = "1.2.3", "x86_64-unknown-linux-gnu", "b" * 40
        tagged.bootstrap.BUILD.mkdir(exist_ok=True)
        with tempfile.TemporaryDirectory(dir=tagged.bootstrap.BUILD) as tmp:
            directory = Path(tmp)
            files = {}
            for name in ("yiwo", "yiwocoded"):
                filename = f"{name}-{version}-{target}.zip"
                (directory / filename).write_bytes(b"fixture")
                files[filename] = tagged.packages.identity(b"fixture")
            record = dict(version=version, target=target, tree=tree, packages=files)
            (directory / "packages.json").write_bytes(tagged.packages.encode(record))
            tagged.inspect(directory, version, target, tree)
            with self.assertRaises(ValueError):
                tagged.inspect(directory, version, target, "c" * 40)
            (directory / filename).write_bytes(b"bad")
            with self.assertRaises(ValueError):
                tagged.inspect(directory, version, target, tree)

    def test_public_archives(self):
        import io
        import tarfile
        import zipfile
        from tools import bundle

        for target in tagged.verification.TARGETS:
            for version in ("0.1.0-rc.1", "1.2.3"):
                info = dict(target=target, tree="c" * 40, version=version, embeddedWeb=True)
                windows = "windows" in target
                suffix = ".exe" if windows else ""
                files = {n + suffix: b"fixture" for n in ("yiwo", "yiwocoded")}
                sources = {k.split(".")[0]: tagged.packages.archive(k, v, b"license", b"notice", info)
                           for k, v in files.items()}
                name, data = bundle.combine(info, sources, "a" * 40)
                self.assertEqual((name, data), bundle.combine(info, sources, "a" * 40))
                self.assertTrue(name.endswith(".zip" if windows else ".tar.gz"))
                prefix = name.removesuffix(".zip" if windows else ".tar.gz") + "/"
                expected = {prefix + k for k in (*files, "inventory.json", "LICENSE", "THIRD-PARTY.txt")}
                if windows:
                    with zipfile.ZipFile(io.BytesIO(data)) as archive:
                        self.assertEqual(set(archive.namelist()), expected)
                        for key, value in files.items():
                            self.assertEqual(archive.read(prefix + key), value)
                else:
                    with tarfile.open(fileobj=io.BytesIO(data), mode="r:gz") as archive:
                        self.assertEqual(set(archive.getnames()), expected)
                        for key, value in files.items():
                            self.assertEqual(archive.getmember(prefix + key).mode, 0o755)
                            self.assertEqual(archive.extractfile(prefix + key).read(), value)
                with self.assertRaises(ValueError):
                    bundle.combine(dict(info, tree="d" * 40), sources, "a" * 40)
