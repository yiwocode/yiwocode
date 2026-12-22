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


    def test_migration_refuses_changed_files_or_unexpected_dispatch(self):
        release = self.release | dict(id=492245438, tag_name="v0.1.0-rc.1", immutable=False,
                                      assets=self.assets + [dict(name="test-key.der", id=919501719, digest="bad")])
        expected = rc.inventory(self.tag, self.sha, 17, self.records)
        for event in ("workflow_run", "workflow_dispatch"):
            with patch.dict(rc.os.environ, GITHUB_EVENT_NAME=event), patch.object(rc, "gh") as gh:
                with self.assertRaises(ValueError):
                    rc.migrate_rc1(release, release["tag_name"], "252d61c135e8e23450620e7c2a657c8d08cefdcb", expected)
                gh.assert_not_called()

    @patch.dict(rc.os.environ, GITHUB_EVENT_NAME="workflow_dispatch")
    @patch.object(rc, "check_tag")
    @patch.object(rc, "lookup")
    @patch.object(rc, "gh")
    def test_original_rc_requires_existing_release_and_current_notes(self, gh, lookup, check_tag):
        tag, sha, run = "v0.1.0-rc.1", "252d61c135e8e23450620e7c2a657c8d08cefdcb", 50969776923
        notes = Path(".github/releases/v0.1.0-rc.1.md").read_text()
        assets = [asset | dict(name=asset["name"].replace(self.tag[1:], tag[1:])) for asset in self.assets]
        current = self.release | dict(id=492245438, tag_name=tag, body=notes, immutable=False, assets=assets)
        expected = {a["name"]: (a["size"], a["digest"]) for a in assets}
        for initial, final, number in (
                (None, current, run), (current | dict(id=10), current, run),
                (current | dict(body="unexpected"), current, run), (current, current, run + 1),
                (current, current | dict(id=10), run), (current, current | dict(body="stale"), run)):
            lookup.side_effect = [initial, final]
            with self.assertRaises(ValueError):
                rc.publish(tag, sha, number, expected, Path("build"))
        gh.assert_not_called()
        lookup.side_effect = [current, current]
        rc.publish(tag, sha, run, expected, Path("build"))
        gh.assert_not_called()
        remaining = dict(name="test-key.der", id=919501719,
                         digest="sha256:6be240ca77606ca43e5393b7db4a0e9a3ce580b4fc2e771a74544b5cbe83f714")
        lookup.side_effect = [current | dict(assets=assets + [remaining]), current]
        rc.publish(tag, sha, run, expected, Path("build"))
        gh.assert_called_once_with("api", "-X", "DELETE", "repos/yiwocode/yiwocode/releases/assets/919501719")
