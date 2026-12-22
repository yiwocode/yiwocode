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
