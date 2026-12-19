"""Exercise project registration through the local HTTP service."""

from contextlib import closing
import os
from pathlib import Path
import sqlite3
import subprocess
import sys
import tempfile
import unittest

import test_http
import test_server


class ProjectTests(unittest.TestCase):
    request = test_http.HttpTests.request
    instance = test_http.HttpTests.instance

    def login(self, address, name):
        data, _ = self.request(address, "auth/login", 200, {},
                               dict(username=name, password="fixture-password", clientKind="cli"))
        return {"Authorization": "Bearer " + data["accessToken"]}

    def setUp(self):
        tmp = tempfile.TemporaryDirectory(dir=os.environ["TMP"])
        self.addCleanup(tmp.cleanup)
        self.parent = Path(tmp.name) / "allowed"
        self.parent.mkdir()
        self.address, self.db = self.instance("--project-root", self.parent)
        self.admin = self.login(self.address, "admin")
        self.member = self.login(self.address, "member")

    def register(self, root, key, status=201, actor=None, name="example"):
        headers = {**(actor or self.admin), "Idempotency-Key": key}
        return self.request(self.address, "projects", status, headers, dict(root=root, name=name))[0]

    def test_registration(self):
        plain = self.parent / "plain"
        plain.mkdir()
        (plain / "untouched").write_bytes(b"private-fixture")
        repo = self.parent / "repo"
        subprocess.run(["git", "init", "--quiet", "--template=", str(repo)],
                       env={k: v for k, v in os.environ.items() if not k.startswith("GIT_")},
                       check=True, timeout=5)
        (repo / "untracked").write_bytes(b"local changes")
        outside = self.parent.parent / "outside"
        outside.mkdir()

        def snapshot():
            return {f: f.read_bytes() for f in self.parent.parent.rglob("*") if f.is_file()}

        if os.name != "nt":
            (self.parent / "alias").symlink_to(plain)
            (self.parent / "escape").symlink_to(outside)
        original = snapshot()
        self.register("plain", "no-admin", 403, self.member)
        self.request(self.address, "projects", 400, self.admin, dict(root="plain", name="a"))
        for index, root in enumerate(("../outside", str(outside), "plain/../repo", "C:/windows",
                                      "plain//sub", ".", "plain/untouched", "alias", "escape")):
            self.register(root, f"bad-{index}", 400)
        project = self.register("plain", "first")
        self.assertEqual(project, self.register("plain", "first"))
        self.assertEqual(self.register("repo", "first", 409)["code"], "IDEMPOTENCY_CONFLICT")
        self.register("plain", "duplicate", 409)
        plain.rename(self.parent / "moved")
        try:
            self.register("moved", "same-inode", 409)
            self.register("missing", "first", 409)
        finally:
            (self.parent / "moved").rename(plain)
        second = self.register("repo", "second", name="repository")
        self.assertNotEqual(project["workspaceId"], second["workspaceId"])
        self.assertNotIn("root", project)
        path = "projects/" + project["id"]
        workspaces = path + "/workspaces"
        ws, _ = self.request(self.address, workspaces, 200, self.admin)
        self.assertEqual(ws["items"], [{"id": project["workspaceId"], "default": True}])
        self.request(self.address, workspaces, 404, self.member)
        self.assertEqual(self.request(self.address, "projects", 200, self.member)[0]["items"], [])
        self.assertEqual(len(self.request(self.address, "projects", 200, self.admin)[0]["items"]), 2)
        first, _ = self.request(self.address, "projects?limit=1", 200, self.admin)
        next_page, _ = self.request(self.address, "projects?cursor=" + first["nextCursor"], 200, self.admin)
        self.assertEqual({p["id"] for p in first["items"] + next_page["items"]},
                         {project["id"], second["id"]})
        self.request(self.address, "projects?limit=1&limit=2", 400, self.admin)
        remove = {"If-Match": '"1"', "Idempotency-Key": "remove"}
        self.request(self.address, path, 403, {**remove, **self.member}, method="DELETE")
        self.request(self.address, path, 409, {**remove, **self.admin, "If-Match": '"2"'}, method="DELETE")
        for _ in range(2):
            self.request(self.address, path, 204, {**remove, **self.admin}, method="DELETE")
        self.request(self.address, workspaces, 404, self.admin)
        self.register("plain", "first", 409)
        self.assertEqual(self.request(self.address, "projects", 200, self.admin)[0]["items"], [second])
        self.assertTrue(original == snapshot())
        with closing(sqlite3.connect(self.db)) as db:
            self.assertEqual(db.execute("SELECT count(*) FROM workspaces").fetchone()[0], 2)
            self.assertEqual(db.execute("PRAGMA foreign_key_check").fetchall(), [])
            self.assertEqual(db.execute("SELECT count(*) FROM project_audit").fetchone()[0], 3)

    def test_browser_registration_requires_current_csrf(self):
        origin = {"Origin": f"http://{self.address[0]}:{self.address[1]}"}
        pre, jar = self.request(self.address, "auth/csrf", 200, origin)
        headers = {**origin, "Cookie": "yiwo_pre=" + jar["yiwo_pre"], "X-CSRF-Token": pre["csrfToken"]}
        _, jar = self.request(self.address, "auth/login", 200, headers,
                              dict(username="admin", password="fixture-password", clientKind="web"))
        browser = {**origin, "Cookie": "yiwo_session=" + jar["yiwo_session"]}
        (self.parent / "web").mkdir()
        self.register("web", "browser", 403, browser)
        token, _ = self.request(self.address, "auth/csrf", 200, browser)
        self.register("web", "browser", 201, {**browser, "X-CSRF-Token": token["csrfToken"]})
        self.assertEqual(len(self.request(self.address, "projects", 200, self.admin)[0]["items"]), 1)


if __name__ == "__main__":
    test_server.SERVER = Path(sys.argv.pop(1))
    unittest.main()
