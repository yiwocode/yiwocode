"""Exercise the release decision without granting a test any GitHub access."""

from pathlib import Path
import tempfile
import unittest
from unittest.mock import patch

from tools import publish_rc as rc


class ReleaseTests(unittest.TestCase):
    tag = "v1.2.3-rc.4"
    sha = "a" * 40

    def setUp(self):
        self.run = dict(id=17, event="push", head_branch=self.tag, head_sha=self.sha,
                        repository=dict(full_name=rc.REPO), head_repository=dict(full_name=rc.REPO),
                        status="completed", conclusion="success", path=".github/workflows/tag.yml")
        self.records = [dict(id=i, name=name, expired=False, size_in_bytes=4,
                             digest="sha256:" + rc.digest(b"data"),
                             workflow_run=dict(id=17, head_sha=self.sha))
                        for i, name in enumerate(rc.names(self.tag), 1)]
        self.assets = [dict(name=x["name"], size=4, digest=x["digest"], state="uploaded")
                       for x in self.records]
        self.release = dict(id=12, draft=False, prerelease=True, tag_name=self.tag, assets=self.assets)

    def test_only_successful_rc(self):
        self.assertEqual(rc.source(self.run, 17), (self.tag, self.sha))
        for invalid in (dict(event="pull_request"), dict(head_branch="v1.2.3"),
                        dict(head_branch="v1.2.3-rc.0"), dict(path="build.yml"), dict(id=11),
                        dict(head_repository=dict(full_name="fork")), dict(conclusion="failure")):
            with self.assertRaises(ValueError):
                rc.source(self.run | invalid, 17)

    def test_native_runners_and_archive(self):
        platforms = ["ubuntu-latest", "ubuntu-arm64", "windows-latest", "macos-latest"]
        jobs = [dict(name=f"build ({os_name})", conclusion="success") for os_name in platforms]
        jobs.insert(0, dict(name="ubuntu", conclusion="success"))
        responses = [self.run, {"status": "identical"}, dict(total_count=5, jobs=jobs),
                     dict(total_count=4, artifacts=self.records)]

        def collect(directory):
            with patch.object(rc, "check_tag"), patch.object(rc, "api", side_effect=responses), \
                    patch.object(rc, "gh", return_value=b"data"):
                return rc.collect(17, Path(directory))

        Path("build").mkdir(exist_ok=True)
        with tempfile.TemporaryDirectory(dir="build") as directory:
            self.assertEqual(set(collect(directory)[2]), rc.names(self.tag))
            jobs[0]["conclusion"] = "failure"
            with self.assertRaises(ValueError):
                collect(directory)
            jobs[0]["conclusion"] = "success"
            jobs[2]["name"] = "build (ubuntu-latest)"
            with self.assertRaises(ValueError):
                collect(directory)
            jobs[2]["name"] = "build (ubuntu-arm64)"
            jobs[-1]["name"] = "build (macos-15)"
            with self.assertRaises(ValueError):
                collect(directory)
            jobs[-1]["name"] = "build (macos-latest)"
            mac = next(a for a in self.records if "macos-arm64" in a["name"])
            mac["name"] = mac["name"].replace("arm64", "x64")
            with self.assertRaises(ValueError):
                collect(directory)

    def test_exact_artifacts(self):
        for records in (self.records[:-1], self.records * 2, self.records[1:] + [self.records[1]],
                        [self.records[0] | dict(expired=True), *self.records[1:]]):
            with self.assertRaises(ValueError):
                rc.inventory(self.tag, self.sha, 17, records)
        self.assertEqual(len(rc.inventory(self.tag, self.sha, 17, self.records)), 4)

    def test_reject_release_conflicts(self):
        expected = rc.inventory(self.tag, self.sha, 17, self.records)
        rc.verify(self.release, self.tag, expected, draft=False)
        for bad in (dict(prerelease=False), dict(draft=True), dict(assets=self.assets[:-1]),
                    dict(assets=self.assets + self.assets), dict(tag_name="v2.0.0-rc.1"),
                    dict(assets=[self.assets[0] | dict(digest="changed"), *self.assets[1:]])):
            with self.assertRaises(ValueError):
                rc.verify(self.release | bad, self.tag, expected, draft=False)

    def test_create_then_replay(self):
        expected = rc.inventory(self.tag, self.sha, 17, self.records)
        Path("build").mkdir(exist_ok=True)
        with tempfile.TemporaryDirectory(dir="build") as tmp, patch.object(rc, "gh") as gh, \
                patch.object(rc, "lookup") as lookup, patch.object(rc, "check_tag"):
            lookup.side_effect = [None, self.release | dict(draft=True), self.release, self.release]
            rc.publish(self.tag, self.sha, 17, expected, Path(tmp))
            create, edit = gh.call_args_list
            self.assertIn("--draft", create.args)
            self.assertIn("--prerelease", create.args)
            self.assertIn("--latest=false", edit.args)
            self.assertEqual({Path(a).name for a in create.args if isinstance(a, Path)}, set(expected))
            gh.reset_mock()
            rc.publish(self.tag, self.sha, 17, expected, Path(tmp))
            gh.assert_not_called()


    def test_rc1_refresh_and_interrupted_retry(self):
        tag = "v0.1.0-rc.1"
        hashes = [
            (920648800, "7d9ae113795ffd632a160c2f81725bc79e490771e5bee2ec7070dada3eab2def"),
            (920649107, "14454aca6e4c0696c6bc172bae58595d0b428bb2e8619151eb33aed042d8034f"),
            (920649475, "878f5f3fe30658090c78f616f3b1d5369bcc661209e8e5685a146cad8b191d53"),
            (920649765, "3e6c3e1a060189ff69d479e3b5b0d8e7c36ebc5e893fc115f2c65c180e88ced9"),
        ]
        original = "95b5e4b0eeaffbd3db5e01f1628e0fe61323acf5ce771602e42e5a372b54a1de"
        assets = [dict(name=n, id=i, size=12, state="uploaded", digest="sha256:" + d)
                  for n, (i, d) in zip(sorted(rc.names(tag)), hashes)]
        release = self.release | dict(id=492245438, tag_name=tag, body="old", immutable=False,
                                      draft=True, assets=assets)
        sha = "eb6cf595b949b37c0a5a9da480d03754f636dff7"
        run = 51044993011
        expected = {n: (4, "sha256:" + rc.digest(b"data")) for n in rc.names(tag)}
        deleted = []
        uploads = []

        def api(path, *args):
            self.assertEqual(path, "releases/492245438")
            if not args:
                return release
            self.assertIn("tag_name=" + tag, args)
            if release["body"] == "old":
                release["tag_name"] = "untagged-0123456789abcdefabcd"
            else:
                release["tag_name"] = tag
            self.assertTrue(release["draft"])
            if "draft=false" in args:
                rc.verify(release, tag, expected, draft=True)
                self.assertIn("prerelease=true", args)
                self.assertIn("make_latest=false", args)
                release["draft"] = False
            release["body"] = args[-1].removeprefix("body=")
            return release

        def upload(*args):
            self.assertTrue(release["draft"])
            if "DELETE" in args:
                identifier = int(args[-1].split("/")[-1])
                deleted.append(identifier)
                assets[:] = [a for a in assets if a["id"] != identifier]
            else:
                self.assertEqual(args[:3], ("release", "upload", tag))
                uploads.append(args[3].name)
                if len(uploads) == 2:
                    raise OSError("interrupted")
                assets.append(dict(name=args[3].name, size=4, id=len(uploads), state="uploaded",
                                   digest=expected[args[3].name][1]))

        def refresh():
            rc.publish(tag, sha, run, expected, Path("build"))

        with patch.object(rc, "api", side_effect=api), patch.object(rc, "gh", side_effect=upload), \
                patch.object(rc, "lookup", side_effect=lambda t: release if release["tag_name"] == t else None), patch.object(rc, "check_tag"), \
                patch.object(rc, "digest", return_value=original):
            for bad_sha in ["b" * 40, "165f74514cd24bbad7f7a8ebed22176cae98902b", "1931350606a51fbe636eb0b0b4463405ba4db9aa"]:
                with self.assertRaises(ValueError):
                    rc.publish(tag, bad_sha, run, expected, Path("build"))
            for change in (dict(id=1), dict(draft=False), dict(immutable=True), dict(prerelease=False),
                           dict(assets=assets[:-1]), dict(assets=assets[:-1] + [assets[-1] | dict(id=1)])):
                with self.assertRaises(ValueError):
                    rc.refresh_rc1(release | change, tag, sha, run, expected, Path("build"))
            self.assertFalse(deleted)
            pending = (f"RC1 refresh from {sha} via [Tagged packages {run}](https://github.com/{rc.REPO}/actions/runs/{run})."
                       "\n\nInstallation paused while the four test archives are being replaced.")
            release.update(tag_name="untagged-other", body=pending)
            with self.assertRaises(ValueError):
                rc.refresh_rc1(None, tag, sha, run, expected, Path("build"))
            release["tag_name"] = "untagged-fa5989cdc9529481e4e8"
            release["body"] = "unexpected"
            with self.assertRaises(ValueError):
                rc.refresh_rc1(None, tag, sha, run, expected, Path("build"))
            release["body"] = pending
            with self.assertRaises(ValueError):
                assets[0]["id"] += 1
                rc.refresh_rc1(None, tag, sha, run, expected, Path("build"))
            assets[0]["id"] -= 1
            release.update(tag_name=tag, body="old")
            self.assertFalse(deleted)
            with self.assertRaises(OSError):
                refresh()
            self.assertEqual(release["tag_name"], tag)
            self.assertTrue(release["draft"])
            with self.assertRaises(ValueError):
                rc.publish(tag, sha, run + 1, expected, Path("build"))
            refresh()
            refresh()
            self.assertEqual(deleted, [i for i, _ in hashes])
            self.assertEqual(len(uploads), 5)
            rc.verify(release, tag, expected, draft=False)
