"""Optional cold and warm Web builder integration with an isolated Git fixture."""

import hashlib
import json
from pathlib import Path
import shutil
import subprocess
import sys
import tempfile
import unittest

from tools import bootstrap as boot, web
from build import host_state


def inventory(folder):
    return {p.relative_to(folder).as_posix(): hashlib.sha256(p.read_bytes()).hexdigest()
            for p in sorted(folder.rglob("*")) if p.is_file()}


class WebBuild(unittest.TestCase):
    def test_reject_corrupt_browser(self):
        from unittest.mock import patch

        boot.environment(boot.BUILD)
        with tempfile.TemporaryDirectory(dir=boot.BUILD / "tmp") as tmp:
            work = Path(tmp)
            cache = work / "cache"
            cache.mkdir()
            digest = web.PINS["browsers"][boot.host()][1]
            (cache / f"{digest}.zip").write_bytes(b"changed browser archive")
            with patch("zipfile.ZipFile") as extract, patch("subprocess.run") as execute:
                with self.assertRaisesRegex(ValueError, "SHA-256"):
                    web.browser(boot.host(), cache, work)
                extract.assert_not_called()
                execute.assert_not_called()

    def test_clean_warm_and_drift(self):
        env = boot.environment(boot.BUILD)
        original = host_state()
        with tempfile.TemporaryDirectory(dir=boot.BUILD / "tmp") as tmp:
            root = Path(tmp)
            for path in (".gitignore", ".gitattributes", "LICENSE", "build.py"):
                shutil.copy(boot.ROOT / path, root)
            for path in ("tools", "clients/web"):
                shutil.copytree(boot.ROOT / path, root / path)

            for fixture in (Path("crates/protocol/tests/fixtures/adapter-views-v1.json"),
                            Path("crates/protocol/src/native/shortcuts.json")):
                (root / fixture).parent.mkdir(parents=True)
                shutil.copyfile(boot.ROOT / fixture, root / fixture)

            def git(*args):
                return subprocess.check_output(["git", *args], cwd=root, env=env, timeout=30)

            git("init", "-q")
            git("add", "--", ".")
            git("-c", "user.name=Fixture", "-c", "user.email=fixture@example.invalid",
                "commit", "-qm", "test: prepare isolated source fixture")
            self.assertFalse((root / "build").exists())
            cmd = [sys.executable, "-B", "build.py", "web", "--provision"]
            dist = root / "build/web/dist"
            expected = None
            for _ in range(2):
                subprocess.run(cmd, cwd=root, env=env, check=True, timeout=1200)
                files = inventory(dist)
                self.assertEqual(set(files), {"index.html", "app.js", "app.css", "inventory.txt"})
                version = json.loads((root / "clients/web/package.json").read_text(encoding="utf-8"))["version"]
                expected_lines = [f"yiwocode-web {version}"] + [
                    f"{name} {(dist / name).stat().st_size} {files[name]}"
                    for name in ("index.html", "app.js", "app.css")]
                self.assertEqual((dist / "inventory.txt").read_text(encoding="ascii").splitlines(),
                                 expected_lines)
                if expected is not None:
                    self.assertEqual(files, expected)
                expected = files
                print("Artifacts", files, flush=True)
                self.assertEqual(git("status", "--porcelain"), b"")
                self.assertEqual(host_state(), original)

            package = root / "clients/web/package.json"
            data = json.loads(package.read_text(encoding="utf-8"))
            data["dependencies"]["react"] = "0.0.1"
            package.write_text(json.dumps(data), encoding="utf-8")
            before = inventory(package.parent)
            drift = subprocess.run(cmd, cwd=root, env=env, capture_output=True, timeout=120)
            self.assertNotEqual(drift.returncode, 0)
            self.assertIn(b"OUTDATED_LOCKFILE", drift.stdout + drift.stderr)
            self.assertEqual(inventory(package.parent), before)
            self.assertEqual(inventory(dist), expected)
            self.assertEqual(host_state(), original)


if __name__ == "__main__":
    unittest.main()
