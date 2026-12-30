"""Exercise project registration through the local HTTP service."""

from contextlib import closing
from http.client import HTTPConnection
import json
import os
from pathlib import Path
import shlex
import sqlite3
import subprocess
import sys
import tempfile
import time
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

    def membership(self, project, user, scope, rev, key, status=None, actor=None):
        path = f"projects/{project['id']}/members/{user}"
        headers = {**(actor or self.admin), "If-Match": f'"{rev}"', "Idempotency-Key": key}
        return self.request(self.address, path, status or (200 if scope else 204), headers,
                            dict(scope=scope) if scope else None, method="PUT" if scope else "DELETE")[0]

    def test_registration_picker_and_native_visibility(self):
        (self.parent / "repo" / "源码").mkdir(parents=True)
        (self.parent / "repo" / ".git").mkdir()
        (self.parent / "notes").mkdir()
        (self.parent / "secret.txt").write_text("private")
        if os.name == "posix":
            (self.parent / "link").symlink_to(self.parent.parent)
        self.service_settings = {"PATH": str(self.parent / "missing")}
        address, database = self.instance("--project-root", self.parent)
        admin = self.login(address, "admin")
        member = self.login(address, "member")

        def picker(path, status=200, actor=admin):
            return self.request(address, "projects/directories", status, actor, {"path": path}, method="PUT")[0]

        root = picker("")
        self.assertEqual(root["directories"], ["notes", "repo"])
        self.assertTrue(root["host"])
        # Setup is available without selecting or even registering a project.
        host_agent = "projects/agents?provider=rpi"
        self.assertEqual(self.request(address, host_agent, 200, admin)[0],
                         dict(host=root["host"], provider="rpi", status="missing", modelCount=0,
                              login="rpi auth login <provider>"))
        self.request(address, host_agent, 403, member)
        self.request(address, "projects/agents", 400, admin)
        self.request(address, host_agent + "&provider=pi", 400, admin)
        self.assertFalse(picker("notes")["git"])
        self.assertEqual(picker("repo"), dict(path="repo", git=True, host=root["host"], directories=["源码"]))
        for path in ["..", "missing", "repo/..", "/absolute", "secret.txt", "link"]:
            picker(path, 400)
        picker("", 403, member)
        project, _ = self.request(address, "projects", 201, {**admin, "Idempotency-Key": "register"},
                                  dict(name="Example", root="repo"))
        base = "projects/" + project["id"]
        native = base + "/native"
        result = self.request(address, native, 200, admin)[0]
        common = dict(project=True, device=True, catalogModels=False, profileSlots=False, optionalReads=False,
                      sessionApprovals=True, plan=False, bang=True, syntax="tree", forkBeforeUser=False,
                      handoffTargets=[], handoffEffort=None)
        self.assertEqual(result.pop("composer"), dict(common, catalogModels=True, profileSlots=True, syntax="codex"))
        self.assertEqual(result, dict(host=root["host"], root="repo", git=True,
                                      workspaceId=project["workspaceId"], canManage=True,
                                      status="missing", version=None, models=[], profiles=[]))
        pi = native + "?provider=pi"
        self.assertEqual(self.request(address, pi, 200, admin)[0],
                         dict(result, composer=dict(common, optionalReads=True)))
        self.request(address, pi, 404, member)
        rpi = native + "?provider=rpi"
        self.assertEqual(self.request(address, rpi, 200, admin)[0],
                         dict(result, composer=dict(common, forkBeforeUser=True, handoffTargets=["claude"])))
        self.request(address, rpi, 404, member)
        self.request(address, native + "?provider=unknown", 400, admin)
        self.request(address, native, 404, member)
        grant = base + "/members/member"
        self.request(address, grant, 200, {**admin, "If-Match": '"1"', "Idempotency-Key": "view"},
                     dict(scope="view"), method="PUT")
        self.assertNotIn("root", self.request(address, base + "/workspaces", 200, member)[0]["items"][0])
        self.request(address, native, 403, member)
        self.request(address, pi, 403, member)
        self.request(address, rpi, 403, member)
        self.request(address, host_agent, 403, member)
        self.request(address, grant, 200, {**admin, "If-Match": '"2"', "Idempotency-Key": "execute"},
                     dict(scope="execute"), method="PUT")
        self.assertFalse(self.request(address, native, 200, member)[0]["canManage"])
        self.assertEqual(self.request(address, host_agent, 200, member)[0]["status"], "missing")
        body = dict(action="save", workspaceId=project["workspaceId"], slot=1, revision=0,
                    name="Example", model="sample", effort="low")
        for user, status, change in [(member, 403, {}), (admin, 409, {}), (admin, 400, dict(executable="test")),
                                     (admin, 400, dict(environment={})), (admin, 400, dict(slot=0)),
                                     (admin, 400, dict(name="unsafe\u202e")),
                                     (admin, 409, dict(workspaceId="0" * 32))]:
            self.request(address, native, status, {**user, "Idempotency-Key": "denied"},
                         {**body, **change}, method="PUT")
        self.request(address, grant, 204, {**admin, "If-Match": '"3"', "Idempotency-Key": "revoke"},
                     method="DELETE")
        self.request(address, host_agent, 403, member)
        rpi = native + "?provider=rpi"
        self.assertEqual(self.request(address, rpi, 200, admin)[0],
                         dict(result, composer=dict(common, forkBeforeUser=True, handoffTargets=["claude"])))
        self.request(address, rpi, 404, member)
        self.request(address, native + "?provider=unknown", 400, admin)
        self.request(address, native, 404, member)
        self.assertEqual(self.request(address, "projects", 200, member)[0]["items"], [])
        with closing(sqlite3.connect(database)) as db:
            self.assertEqual(db.execute("SELECT count(*) FROM native_profile_edits").fetchone(), (0,))
            self.assertEqual(db.execute("SELECT count(*) FROM sessions").fetchone(), (0,))

    def test_workspace_pages(self):
        from urllib.parse import urlencode

        root = self.parent / "deep"
        nested = "/".join(["sub"] * 20)
        folder = root / nested
        folder.mkdir(parents=True)
        (folder / "empty").mkdir()
        (folder / "zero").touch()
        name = "a + #&文.txt"
        data = ("0123456789😀文" * 65536).encode()
        (folder / name).write_bytes(data)
        for filename, tail in [("bad", b"\xff"), ("nullbyte", b"\0"), ("short", b"\xe2\x82")]:
            (folder / filename).write_bytes(data + tail)
        project = self.register("deep", "deep")
        base = f"workspaces/{project['workspaceId']}/"

        def page(route, status=200, actor=None, **params):
            query = "?" + urlencode(params) if params else ""
            return self.request(self.address, base + route + query, status, actor or self.member)[0]

        page("tree", 404)
        self.request(self.address, base + "tree", 426, self.member, version=2)
        self.request(self.address, base + "file?path=x", 426, self.member, version=2)
        self.request(self.address, base + "tree?limit=1", 426, self.member, version=2)
        self.request(self.address, base + "tree", 401)
        self.membership(project, "member", "view", 1, "grant")
        self.assertEqual(page("tree")["items"], [dict(name="sub", kind="directory")])
        self.assertEqual(page("tree", path=nested + "/empty"), dict(items=[], nextCursor=None))
        first = page("tree", path=nested, limit=2)
        self.assertEqual(first, page("tree", path=nested, limit=2))
        self.assertEqual(first["items"], [dict(name=n, kind="file") for n in (name, "bad")])
        (folder / "0").touch()
        cursor = first["nextCursor"]
        second = page("tree", path=nested, limit=2, cursor=cursor)
        self.assertEqual(second["items"], [dict(name="empty", kind="directory"), dict(name="nullbyte", kind="file")])
        last = page("tree", path=nested, limit=2, cursor=second["nextCursor"])
        self.assertEqual([item["name"] for item in last["items"]], ["short", "zero"])
        self.assertIsNone(last["nextCursor"])
        path = nested + "/" + name
        offset = 0
        while offset is not None:
            part = page("file", path=path, offset=offset, limit=65536)
            chunk = part["text"].encode()
            self.assertTrue(0 < len(chunk) <= 65536)
            self.assertEqual(chunk, data[offset:offset + len(chunk)])
            end = offset + len(chunk)
            self.assertEqual(part["nextOffset"], end if end < len(data) else None)
            offset = part["nextOffset"]
        self.assertEqual(page("file", path=path, limit=11)["nextOffset"], 10)
        self.assertEqual(page("file", path=nested + "/zero")["text"], "")
        for filename in ("bad", "nullbyte", "short"):
            self.assertEqual(page("file", path=nested + "/" + filename, limit=4),
                             dict(kind="binary", size=(folder / filename).stat().st_size))
        for query in ("tree?limit=0", "tree?limit=101", "tree?cursor=!", "tree?offset=0",
                      "tree?path=%FF", "tree?path=%", "file", "file?path=sub&path=sub"):
            page(query, 400)
        for query in (dict(limit=0), dict(limit=65537), dict(offset=-1),
                      dict(offset=len(data) + 1), dict(offset=11), dict(cursor="a")):
            page("file", 400, path=path, **query)
        for unsafe in ("../deep", "/sub", "sub//sub", "sub/../sub", "NUL"):
            page("tree", 400, path=unsafe)
            page("file", 400, path=unsafe)
        if os.name == "posix":
            (root / "alias").symlink_to(folder)
            (root / "link").hardlink_to(folder / "zero")
            page("tree", 400, path="alias")
            page("file", 400, path="alias/" + name)
            page("file", 400, path="link")
            self.assertEqual(page("tree")["items"], [dict(name="sub", kind="directory")])
        rest = self.parent / "original"
        root.rename(rest)
        root.mkdir()
        page("tree", 400)
        page("file", 400, path=path)
        root.rmdir()
        rest.rename(root)
        self.membership(project, "member", None, 2, "revoke")
        page("tree", 404, path=nested, cursor=cursor)
        page("file", 404, path=path, offset=10)
        page("file", actor=self.admin, path=path, offset=10)
        self.request(self.address, "projects/" + project["id"], 204,
                     {**self.admin, "If-Match": '"1"', "Idempotency-Key": "remove"}, method="DELETE")
        page("tree", 404, self.admin, path=nested, cursor=cursor)
        page("file", 404, self.admin, path=path, offset=10)
        self.assertEqual((folder / name).read_bytes(), data)

    def test_lists_read_committed_access_while_writer_is_busy(self):
        (self.parent / "history").mkdir()
        project = self.register("history", "history")
        session = self.request(self.address, "sessions", 201,
                               {**self.admin, "Idempotency-Key": "create"},
                               dict(workspaceId=project["workspaceId"], profileId="mock"))[0]
        with closing(sqlite3.connect(self.db)) as writer:
            writer.execute("BEGIN IMMEDIATE")
            for path, expected in (("projects", project), ("sessions", session)):
                with self.subTest(path=path):
                    rows = self.request(self.address, path, 200, self.admin)[0]["items"]
                    self.assertEqual([row["id"] for row in rows], [expected["id"]])
                    self.assertEqual(self.request(self.address, path, 200, self.member)[0]["items"], [])
            path = "sessions/" + session["id"]
            self.assertEqual(self.request(self.address, path, 200, self.admin)[0]["id"], session["id"])
            self.request(self.address, path, 404, self.member)
            writer.rollback()

    def test_snapshot_and_events(self):
        (self.parent / "history").mkdir()
        p = self.register("history", "history")
        self.membership(p, "member", "execute", 1, "allow")
        session = self.request(self.address, "sessions", 201,
                               {**self.member, "Idempotency-Key": "create"},
                               dict(workspaceId=p["workspaceId"], profileId="mock"))[0]
        path = "sessions/" + session["id"]
        snapshot = path + "/snapshot"
        events = path + "/events?epoch=initial&afterSeq="
        before = self.request(self.address, snapshot, 200, self.member)[0]
        self.assertEqual(before["throughSeq"], 0)
        self.assertIsNone(before["activeTurn"])
        self.request(self.address, path + "/events", 400, self.member)
        self.request(self.address, events + "0&limit=101", 400, self.member)
        self.request(self.address, events + "0&epoch=initial", 400, self.member)
        self.request(self.address, events + "9007199254740992", 400, self.member)
        command = dict(version=1, kind="command", sessionId=session["id"], id="events",
                       type="turn.start", expectedRevision=1,
                       payload={"content": [{"type": "text", "text": "synthetic"}]})
        ack = self.request(self.address, path + "/commands", 202, self.member, command)[0]
        receipt = path + "/commands/events"
        self.assertEqual(self.request(self.address, receipt, 200, self.member)[0]["ack"], ack)
        with self.subTest("receipt forbids queries"):
            self.request(self.address, receipt + "?x=y", 404, self.member)
        snap = self.request(self.address, snapshot, 200, self.member)[0]
        page = self.request(self.address, events + "0&limit=1", 200, self.member)[0]
        self.assertEqual((snap["throughSeq"], snap["revision"]), (1, ack["revision"]))
        self.assertEqual(snap["activeTurn"]["turnId"], ack["turnId"])
        self.assertEqual((page["throughSeq"], page["highSeq"]), (1, 1))
        event, = page["items"]
        self.assertEqual(event["attribution"], snap["activeTurn"]["attribution"])
        self.assertEqual(event["type"], "turn.accepted")
        self.assertEqual(event["attribution"]["execution"]["profileId"], "mock")
        self.assertNotIn("deviceId", str(page))
        self.assertNotIn("synthetic", str(page))
        self.assertEqual(self.request(self.address, events + "1", 200, self.member)[0]["items"], [])
        self.request(self.address, snapshot, 404, self.admin)
        self.request(self.address, events + "0", 404, self.admin)
        for invalid in [events + "2", events.replace("initial", "previous") + "0"]:
            self.assertEqual(self.request(self.address, invalid, 410, self.member)[0]["code"], "CURSOR_EXPIRED")
        self.membership(p, "member", "view", 2, "view")
        limited = self.request(self.address, events + "0", 200, self.member)[0]["items"][0]
        self.assertNotIn("execution", limited["attribution"])
        self.request(self.address, snapshot, 403, self.member)
        self.membership(p, "member", None, 3, "revoke")
        self.request(self.address, events + "1", 404, self.member)
        self.request(self.address, snapshot, 404, self.member)

    def test_receipts(self):
        (self.parent / "project").mkdir()
        project = self.register("project", "setup")
        self.membership(project, "member", "execute", 1, "allow")
        session = self.request(self.address, "sessions", 201,
                               {**self.member, "Idempotency-Key": "create"},
                               dict(workspaceId=project["workspaceId"], profileId="mock"))[0]
        path = "sessions/" + session["id"] + "/commands"
        command = dict(version=1, kind="command", sessionId=session["id"], id="request-1",
                       type="turn.start", expectedRevision=session["revision"],
                       payload={"content": [{"type": "text", "text": "test-only-content"}]})
        self.request(self.address, path, 404, self.admin, command)
        self.request(self.address, path, 400, {**self.member, "Idempotency-Key": "different"}, command)
        self.request(self.address, path, 409, self.member, {**command, "expectedRevision": 0})
        ack = self.request(self.address, path, 202, self.member, command)[0]
        self.assertEqual(ack["requestId"], "request-1")
        self.assertEqual(ack["status"], "accepted")
        self.assertEqual(ack["revision"], session["revision"] + 1)
        self.address = self.restart()
        second = self.login(self.address, "member")
        receipt = self.request(self.address, path + "/request-1", 200, second)[0]
        self.assertEqual(ack, receipt["ack"])
        self.assertEqual(receipt["state"], "queued")
        busy = {**command, "id": "different", "expectedRevision": ack["revision"]}
        self.assertEqual(self.request(self.address, path, 409, second, busy)[0]["code"], "SESSION_BUSY")
        self.assertNotIn("test-only-content", str(receipt))
        self.assertEqual(ack, self.request(self.address, path, 202, second,
                                          dict(reversed(list(command.items()))))[0])
        self.request(self.address, path + "/request-1", 404, self.admin)
        conflict = {**command, "payload": {"content": [{"type": "text", "text": "changed"}]}}
        self.assertEqual(self.request(self.address, path, 409, second, conflict)[0]["code"],
                         "IDEMPOTENCY_CONFLICT")
        self.membership(project, "member", None, 2, "remove")
        self.request(self.address, path, 404, second, command)
        self.request(self.address, path + "/request-1", 404, self.member)
        with closing(sqlite3.connect(self.db)) as db:
            self.assertEqual(db.execute("SELECT count(*) FROM commands").fetchone()[0], 1)
            self.assertEqual(db.execute("SELECT revision,last_seq FROM sessions").fetchone(), (2, 1))
            for table in ("turns", "events", "outbox"):
                self.assertEqual(db.execute(f"SELECT count(*) FROM {table}").fetchone()[0], 1)
            self.assertEqual(db.execute("PRAGMA foreign_key_check").fetchall(), [])

    def test_sessions(self):
        peer = self.login(self.address, "peer")
        (self.parent / "team").mkdir()
        (self.parent / "personal").mkdir()
        project = self.register("team", "one")
        private = self.register("personal", "two")
        self.membership(project, "member", "execute", 1, "grant")
        self.membership(project, "peer", "execute", 2, "grant2")
        ws = project["workspaceId"]

        def create(key="create", status=201, **fields):
            body = {"workspaceId": ws, "profileId": "mock", "title": "Private", **fields}
            return self.request(self.address, "sessions", status,
                                {**self.member, "Idempotency-Key": key}, body)[0]

        def listing(actor, query=""):
            return self.request(self.address, "sessions" + query, 200, actor)[0]

        create(status=404, workspaceId=private["workspaceId"])
        create(status=404, profileId="rpi-test")
        create(status=404, model="other")
        create(status=400, ownerId="peer")
        create(status=400, title="   ")
        first = create()
        self.assertEqual(first["title"], "Private")
        self.assertEqual(first["model"], "deterministic")
        self.assertEqual(first, create())
        self.assertEqual(create(status=409, title="altered")["code"], "IDEMPOTENCY_CONFLICT")
        second = create("new", title="Other")
        self.assertNotEqual(first["id"], second["id"])
        detail = "sessions/" + first["id"]
        for actor in (peer, self.admin):
            self.assertEqual(listing(actor)["items"], [])
            self.request(self.address, detail, 404, actor)
        page = listing(self.member, "?workspaceId=" + ws + "&limit=1")
        next_page = listing(self.member, "?cursor=" + page["nextCursor"])
        self.assertEqual({s["id"] for s in page["items"] + next_page["items"]},
                         {first["id"], second["id"]})
        self.assertEqual(listing(self.member, "?workspaceId=" + private["workspaceId"])["items"], [])
        self.request(self.address, "sessions?limit=0", 400, self.member)
        self.address = self.restart()
        self.assertEqual(first, create())
        self.assertEqual(self.request(self.address, detail, 200, self.member)[0], first)
        self.request(self.address, detail, 404, peer)
        self.membership(project, "member", "view", 3, "downgrade")
        create(status=403)
        restricted = self.request(self.address, detail, 200, self.member)[0]
        self.assertNotIn("profileId", restricted)
        self.assertNotIn("model", restricted)
        self.membership(project, "member", None, 4, "revoke")
        self.request(self.address, detail, 404, self.member)
        self.assertEqual(listing(self.member)["items"], [])
        create(status=404)
        with closing(sqlite3.connect(self.db)) as db:
            self.assertEqual(db.execute("SELECT count(*) FROM sessions").fetchone()[0], 2)
            self.assertEqual(db.execute("PRAGMA foreign_key_check").fetchall(), [])

    def test_profiles(self):
        (self.parent / "demo").mkdir()
        project = self.register("demo", "register")
        path = "projects/" + project["id"] + "/profiles"

        def choices(actor):
            return self.request(self.address, path, 200, actor)[0]["items"]

        self.assertEqual([p["id"] for p in choices(self.admin)], ["mock"])
        self.request(self.address, path, 404, self.member)
        self.membership(project, "member", "view", 1, "read")
        self.request(self.address, path, 403, self.member)
        self.membership(project, "member", "execute", 2, "run")
        self.assertEqual(choices(self.member), choices(self.admin))
        self.request(self.address, path + "/mock/models/unknown", 404, self.member)
        self.request(self.address, path + "/rpi-test/models/model-a", 404, self.admin)
        self.membership(project, "member", None, 3, "remove")
        self.request(self.address, path + "/mock/models/deterministic", 404, self.member)

    def test_history_import_keys(self):
        (self.parent / "history").mkdir()
        self.address, self.db = self.instance("--project-root", self.parent, "--rpi-fixture", "histories")
        self.admin = self.login(self.address, "admin")
        project = self.register("history", "register")
        route = "projects/" + project["id"] + "/histories"
        selector = self.request(self.address, route, 200, self.admin)[0]["items"][0]["id"]
        target = dict(workspaceId=project["workspaceId"])
        headers = {**self.admin, "Idempotency-Key": "yiwo/import/1" + selector}
        normal = self.request(self.address, "sessions", 201, headers, dict(target, profileId="mock"))[0]
        imported = self.request(self.address, route + "/" + selector, 200, headers, target, method="PUT")[0]
        self.assertNotEqual(normal["id"], imported["sessionId"])
        self.assertEqual(normal, self.request(self.address, "sessions", 201, headers,
                                              dict(target, profileId="mock"))[0])
        self.assertEqual(imported, self.request(self.address, route + "/" + selector, 200,
                                                headers, target, method="PUT")[0])

    def test_archive(self):
        (self.parent / "history").mkdir()
        self.address, self.db = self.instance("--project-root", self.parent, "--rpi-fixture", "histories")
        self.admin = self.login(self.address, "admin")
        project = self.register("history", "register")
        route = "projects/" + project["id"] + "/histories"
        selected = self.request(self.address, route, 200, self.admin)[0]["items"][0]["id"]
        receipt = self.request(self.address, route + "/" + selected, 200,
                               {**self.admin, "Idempotency-Key": "import"},
                               dict(workspaceId=project["workspaceId"]), method="PUT")[0]
        path = "sessions/" + receipt["sessionId"]

        def change(action, rev, key, status=200, actor=None, target=path):
            headers = {**(actor or self.admin), "Idempotency-Key": key, "If-Match": f'"{rev}"'}
            return self.request(self.address, target + "/state", status, headers,
                                dict(action=action), method="PUT")[0]

        def snapshot():
            return self.request(self.address, path + "/snapshot", 200, self.admin)[0]

        archive = change("archive", 1, "hide")
        self.assertEqual(archive, dict(state="archived", revision=2))
        self.assertEqual(snapshot()["state"], "archived")
        self.assertEqual(change("archive", 1, "hide"), archive)
        change("reopen", 2, "hide", 409)
        change("reopen", 2, "not-owner", 404, actor=self.login(self.address, "member"))
        self.address = self.restart()
        self.admin = self.login(self.address, "admin")
        self.assertEqual(snapshot()["state"], "archived")
        change("reopen", 1, "stale", 409)
        self.assertEqual(change("reopen", 2, "restore"), dict(state="active", revision=3))
        self.assertEqual(snapshot()["state"], "active")
        with closing(sqlite3.connect(self.db)) as db:
            db.execute("INSERT INTO native_leases(namespace,native_id,binding_id,generation,holder) "
                       "SELECT namespace,native_id,binding_id,1,randomblob(16) FROM bindings")
            db.commit()
            change("resume", 3, "continue", 409)
            change("archive", 3, "occupied", 409)
            db.execute("UPDATE native_leases SET holder=NULL,binding_id=NULL")
            db.commit()
            db.execute("CREATE TRIGGER block_resume BEFORE INSERT ON session_transitions "
                       "BEGIN SELECT RAISE(ABORT,'private-detail'); END")
            self.assertNotIn("private-detail", str(change("resume", 3, "continue", 503)))
            self.assertEqual(db.execute("SELECT generation,holder FROM native_leases").fetchone(), (1, None))
            self.assertEqual(snapshot()["revision"], 3)
            db.execute("DROP TRIGGER block_resume")
        result = change("resume", 3, "continue")
        self.assertEqual(result, dict(state="active", revision=4))
        self.assertEqual(change("resume", 3, "continue"), result)
        with closing(sqlite3.connect(self.db)) as db:
            self.assertEqual(db.execute("SELECT native_id,generation,holder,position FROM native_leases").fetchall(),
                             [("shared", 2, None, 2)])
            self.assertEqual(db.execute("SELECT count(*) FROM commands").fetchone(), (0,))
        for fixture in ("histories-busy", "histories-unverified", "histories-truncated"):
            self.address = self.restart("--project-root", self.parent, "--rpi-fixture", fixture)
            self.admin = self.login(self.address, "admin")
            change("resume", 4, "next", 409)
            self.assertEqual(len(snapshot()["recentItems"]), 2)
            self.assertEqual(snapshot()["revision"], 4)

        mock = self.request(self.address, "sessions", 201, {**self.admin, "Idempotency-Key": "create"},
                            dict(workspaceId=project["workspaceId"], profileId="mock"))[0]
        other = "sessions/" + mock["id"]
        change("resume", 1, "unsupported", 422, target=other)
        change("archive", 1, "close", target=other)
        command = dict(version=1, kind="command", sessionId=mock["id"], id="pending",
                       type="turn.start", expectedRevision=2,
                       payload={"content": [{"type": "text", "text": "synthetic"}]})
        self.request(self.address, other + "/commands", 409, self.admin, command)
        change("reopen", 2, "open", target=other)
        command["expectedRevision"] = 3
        self.request(self.address, other + "/commands", 202, self.admin, command)
        change("archive", 4, "pending", 409, target=other)
        with closing(sqlite3.connect(self.db)) as db:
            db.execute("UPDATE turns SET state='unknown'")
            db.execute("UPDATE outbox SET state='unknown'")
            db.commit()
            change("archive", 4, "unknown", 409, target=other)
            self.assertEqual(db.execute("PRAGMA foreign_key_check").fetchall(), [])

    def test_history_import(self):
        (self.parent / "history").mkdir()
        self.address, self.db = self.instance("--project-root", self.parent, "--rpi-fixture", "histories")
        self.admin = self.login(self.address, "admin")
        self.member = self.login(self.address, "member")
        project = self.register("history", "register")
        self.membership(project, "member", "execute", 1, "run")
        route = "projects/" + project["id"] + "/histories"
        items = self.request(self.address, route, 200, self.admin)[0]["items"]
        path = route + "/" + items[0]["id"]

        def associate(url=path, key="pick", actor=None, status=200, workspace=project["workspaceId"]):
            return self.request(self.address, url, status, {**(actor or self.admin), "Idempotency-Key": key},
                                dict(workspaceId=workspace), method="PUT")[0]

        associate(actor=self.member, status=403)
        associate(workspace="0" * 32, status=404)
        associate(route + "/" + "0" * 64, status=404)
        for other in items[1:]:
            associate(route + "/" + other["id"], status=409)
        with closing(sqlite3.connect(self.db)) as db:
            db.execute("CREATE TRIGGER fail_import BEFORE INSERT ON history_items "
                       "WHEN NEW.position=1 BEGIN SELECT RAISE(ABORT,'private-marker'); END")
            self.assertNotIn("private-marker", str(associate(status=503)))
            self.assertEqual(db.execute("SELECT count(*) FROM sessions").fetchone(), (0,))
            self.assertEqual(db.execute("SELECT count(*) FROM history_imports").fetchone(), (0,))
            db.execute("DROP TRIGGER fail_import")
        receipt = associate()
        associate(actor=self.member, status=403)
        self.assertEqual(associate(), receipt)
        self.assertEqual(associate(key="repeat"), receipt)
        self.assertEqual(receipt["itemCount"], 2)
        session = "sessions/" + receipt["sessionId"]
        self.request(self.address, session + "/snapshot", 404, self.member)
        snapshot = self.request(self.address, session + "/snapshot", 200, self.admin)[0]
        self.assertEqual([(i["role"], i["text"]) for i in snapshot["recentItems"]],
                         [("user", "Imported question"), ("assistant", "Imported reply")])
        self.assertTrue(all("attribution" not in i for i in snapshot["recentItems"]))
        self.assertIsNone(snapshot["activeTurn"])
        for name in ("approvals", "queue", "inputs", "dispatches", "openItems"):
            self.assertEqual(snapshot[name], [])
        self.assertEqual(snapshot["throughSeq"], 0)
        command = dict(version=1, kind="command", sessionId=receipt["sessionId"], id="no-replay",
                       type="turn.start", expectedRevision=1,
                       payload={"content": [{"type": "text", "text": "synthetic"}]})
        self.request(self.address, session + "/commands", 404, self.admin, command)
        viewer = self.login(self.address, "peer")
        self.membership(project, "peer", "view", 2, "viewer")
        def share(grant, rev):
            self.request(self.address, session + "/members/peer", 200 if grant else 204,
                         {**self.admin, "Idempotency-Key": f"share-{rev}", "If-Match": f'"{rev}"'},
                         dict(scope="view", approve=False) if grant else None,
                         method="PUT" if grant else "DELETE")
        share(True, 1)
        viewed = self.request(self.address, session + "/snapshot", 200, viewer)[0]
        self.assertEqual(viewed["recentItems"], snapshot["recentItems"])
        self.request(self.address, route, 403, viewer)
        associate(actor=viewer, status=403)
        share(False, 2)
        self.request(self.address, session + "/snapshot", 404, viewer)
        self.address = self.restart()
        self.admin = self.login(self.address, "admin")
        self.assertEqual(associate(), receipt)
        self.assertEqual(self.request(self.address, session + "/snapshot", 200, self.admin)[0], snapshot)
        self.address = self.restart("--project-root", self.parent, "--rpi-fixture", "histories-truncated")
        self.admin = self.login(self.address, "admin")
        associate(status=409)
        associate(status=409, key="changed")
        self.assertEqual(self.request(self.address, session + "/snapshot", 200, self.admin)[0], snapshot)
        self.address = self.restart("--project-root", self.parent, "--rpi-fixture", "ready")
        self.admin = self.login(self.address, "admin")
        associate(status=404)
        self.request(self.address, session + "/snapshot", 404, self.admin)
        self.request(self.address, session + "/events?epoch=initial&afterSeq=0", 404, self.admin)
        self.assertEqual(self.request(self.address, "sessions", 200, self.admin)[0]["items"], [])
        with closing(sqlite3.connect(self.db)) as db:
            self.assertEqual(db.execute("SELECT count(*) FROM sessions").fetchone(), (1,))
            self.assertEqual(db.execute("SELECT count(*) FROM history_items").fetchone(), (2,))
            self.assertEqual(db.execute("SELECT count(*) FROM history_imports").fetchone(), (1,))
            self.assertEqual(db.execute("SELECT count(*) FROM commands").fetchone(), (0,))
            self.assertEqual(db.execute("SELECT count(*) FROM outbox").fetchone(), (0,))
            self.assertEqual(db.execute("SELECT count(*) FROM native_leases").fetchone(), (0,))
            with self.assertRaises(sqlite3.IntegrityError):
                db.execute("DELETE FROM history_items")
            with self.assertRaises(sqlite3.IntegrityError):
                db.execute("UPDATE history_imports SET item_count=1")
            self.assertEqual(db.execute("PRAGMA foreign_key_check").fetchall(), [])

    def test_history_discovery(self):
        (self.parent / "history").mkdir()
        default = self.register("history", "register")
        path = "projects/" + default["id"] + "/histories"
        self.assertEqual(self.request(self.address, path, 200, self.admin)[0], dict(items=[]))

        self.address, self.db = self.instance("--project-root", self.parent, "--rpi-fixture", "histories")
        self.admin = self.login(self.address, "admin")
        self.member = self.login(self.address, "member")
        project = self.register("history", "register")
        path = "projects/" + project["id"] + "/histories"
        self.request(self.address, path, 401, {})
        self.request(self.address, path, 403, self.member)
        self.membership(project, "member", "execute", 1, "run")
        self.request(self.address, path, 403, self.member)
        self.request(self.address, path + "?namespace=private", 404, self.admin)
        self.request(self.address, path + "/private", 404, self.admin)

        def listing(route):
            data = self.request(self.address, route, 200, self.admin)[0]
            self.assertEqual(set(data), {"items"})
            return data["items"]

        items = listing(path)
        self.assertEqual([(i["source"], i["state"]) for i in items], [
            ("fixture-a", "available"), ("fixture-a", "external"),
            ("fixture-b", "unsupported"), ("fixture-b", "unverified")])
        for item in items:
            self.assertEqual(set(item), {"id", "source", "state", "fixture"})
            self.assertIs(item["fixture"], True)
            self.assertRegex(item["id"], "^[0-9a-f]{64}$")
        self.assertEqual(len({i["id"] for i in items}), len(items))
        self.assertEqual(listing(path), items)
        (self.parent / "other").mkdir()
        other = self.register("other", "other")
        other_items = listing("projects/" + other["id"] + "/histories")
        self.assertTrue({i["id"] for i in items}.isdisjoint(i["id"] for i in other_items))
        self.address = self.restart()
        self.admin = self.login(self.address, "admin")
        self.assertEqual(listing(path), items)
        with closing(sqlite3.connect(self.db)) as db:
            self.assertEqual(db.execute("SELECT count(*) FROM sessions").fetchone(), (0,))
            self.assertEqual(db.execute("SELECT count(*) FROM bindings").fetchone(), (0,))
            db.execute("UPDATE users SET role='Admin' WHERE user_id='peer'")
            db.commit()
        peer = self.login(self.address, "peer")
        self.request(self.address, path, 404, peer)
        self.membership(project, "peer", "execute", 2, "allow-peer")
        self.request(self.address, path, 403, peer)
        self.request(self.address, "auth/logout", 204, self.admin, b"")
        self.request(self.address, path, 401, self.admin)

    def test_discovery(self):
        (self.parent / "aliases").mkdir()
        project = self.register("aliases", "register")
        path = "projects/" + project["id"] + "/profiles"
        route = path + "/discovery"
        self.request(self.address, route, 401, {})
        self.request(self.address, route, 404, self.member)
        self.membership(project, "member", "execute", 1, "run")
        self.request(self.address, route, 403, self.member)
        settings = dict(name="Private name", executable="mock", environment="alternate", model="compact")
        self.request(self.address, path + "/mock-alt", 200, {**self.admin, "Idempotency-Key": "add"},
                     settings, method="PUT")
        mock = dict(id="mock", revision=1, fixture=True, version="1.0.0", login="notRequired",
                    account=None, quota=None, model="deterministic", remedy=None)
        expected = [mock, dict(mock, id="mock-alt", model="compact")]
        self.assertEqual(self.request(self.address, route, 200, self.admin)[0], dict(items=expected))
        self.request(self.address, route + "/extra", 404, self.admin)

    def test_profile_fixtures(self):
        (self.parent / "fixture").mkdir()
        for state, remedy in [("ready", None), ("missing-login", "signInOnHost"),
                              ("missing-model", "configureModelOnHost"),
                              ("incompatible", "checkVersionOnHost"),
                              ("unresponsive", "retryProbeOnHost"),
                              ("unknown-login", "verifyLoginOnHost"),
                              ("missing-executable", "verifyExecutableOnHost")]:
            with self.subTest(state=state):
                self.address, _ = self.instance("--project-root", self.parent, "--rpi-fixture", state)
                self.request(self.address, "projects", 401, self.admin)
                self.admin = self.login(self.address, "admin")
                member = self.login(self.address, "member")
                project = self.register("fixture", "register")
                self.membership(project, "member", "execute", 1, "run")
                path = "projects/" + project["id"] + "/profiles"
                route = path + "/rpi-test/models/model-a"
                profiles = self.request(self.address, path, 200, self.admin)[0]["items"]
                mock, rpi = profiles
                self.assertEqual(self.request(self.address, path, 200, member)[0]["items"], [mock])
                self.request(self.address, route, 404, member)
                self.request(self.address, path + "/rpi-test/models/unapproved", 404, self.admin)
                self.assertEqual(rpi["remedy"], remedy)
                self.assertEqual(rpi["available"], remedy is None)
                self.assertEqual(rpi["models"], [] if remedy else ["model-a"])
                self.assertTrue(rpi["fixture"])
                self.assertNotIn("account", rpi)
                self.assertNotIn("path", rpi)
                self.assertEqual(self.request(self.address, route, 200, self.admin)[0], rpi)
                self.assertEqual(self.request(self.address, path + "/mock/models/deterministic",
                                              200, member)[0], mock)
                self.assertTrue(mock["available"])
                self.request(self.address, path + "/discovery", 403, member)
                peer, report = self.request(self.address, path + "/discovery", 200, self.admin)[0]["items"]
                self.assertEqual((peer["model"], peer["remedy"]), ("deterministic", None))
                signed_in = state in ("ready", "missing-model")
                version = {"missing-executable": None, "incompatible": "2.0.0", "unresponsive": None}
                login = "signedIn" if signed_in else "signedOut" if state == "missing-login" else "unknown"
                expected = dict(id="rpi-test", revision=1, fixture=True, version=version.get(state, "1.0.0"),
                                login=login, account="fixture-user" if signed_in else None,
                                quota=dict(remaining=5, unit="requests") if signed_in else None,
                                model="model-a" if state == "ready" else None, remedy=remedy)
                self.assertEqual(report, expected)
                if remedy:
                    self.request(self.address, "sessions", 409, {**self.admin, "Idempotency-Key": "blocked"},
                                 dict(workspaceId=project["workspaceId"], profileId="rpi-test"))

    def test_membership(self):
        peer = self.login(self.address, "peer")
        (self.parent / "a/sub").mkdir(parents=True)
        (self.parent / "ab").mkdir()
        first = self.register("a", "one")
        boundary = self.register("ab", "boundary")
        def path(p):
            return f"projects/{p['id']}/workspaces"

        def check(p, actor, status=200):
            route = f"{path(p)}/{p['workspaceId']}/git-write-check"
            return self.request(self.address, route, status, actor)[0]

        self.membership(first, "member", "gitWrite", 1, "forged", 403, self.member)
        self.membership(first, "member", "unknown", 1, "invalid", 400)
        self.membership(first, "first", "view", 1, "owner", 403)
        self.membership(first, "unknown", "view", 1, "no-user", 404)
        self.membership(first, "member", "gitWrite", 2, "stale", 409)
        for _ in range(2):
            grant = self.membership(first, "member", "gitWrite", 1, "grant")
            self.assertEqual(grant["aclRevision"], 2)
        self.membership(first, "peer", "view", 1, "grant", 409)
        self.assertFalse(check(first, self.member)["writableOverlap"])
        other = self.register("a/sub", "two")
        self.membership(other, "peer", "view", 1, "read")
        check(other, peer, 403)
        self.request(self.address, path(other), 200, peer)
        self.membership(other, "peer", "executeAndGitWrite", 2, "control")
        for project, actor in ((first, self.member), (other, peer)):
            self.assertEqual(check(project, actor), {"writableOverlap": True})
            items = self.request(self.address, "projects", 200, actor)[0]["items"]
            self.assertEqual([p["id"] for p in items], [project["id"]])
            ws = self.request(self.address, path(project), 200, actor)[0]["items"][0]
            self.assertTrue(ws["writableOverlap"])
            self.assertTrue(ws["gitWrite"])
            self.assertEqual(ws["execute"], project == other)
        self.assertFalse(check(boundary, self.admin)["writableOverlap"])
        check({**first, "workspaceId": other["workspaceId"]}, self.member, 404)
        self.membership(first, "member", None, 1, "old", 409)
        for _ in range(2):
            self.membership(first, "member", None, 2, "revoke")
        self.membership(first, "member", "gitWrite", 1, "grant", 409)
        self.request(self.address, path(first), 404, self.member)
        check(first, self.member, 404)
        self.assertEqual(self.request(self.address, "projects", 200, self.member)[0]["items"], [])
        self.assertTrue(check(other, peer)["writableOverlap"])
        self.assertTrue((self.parent / "a/sub").is_dir())
        with closing(sqlite3.connect(self.db)) as db:
            self.assertEqual(db.execute("SELECT count(*) FROM membership_audit").fetchone()[0], 4)
            self.assertEqual(db.execute("PRAGMA foreign_key_check").fetchall(), [])

    @unittest.skipUnless(os.name == "posix", "Legacy directory name requires POSIX")
    def test_git_legacy_root(self):
        plain = self.parent / "legacy"
        plain.mkdir()
        project = self.register("legacy", "legacy")
        plain.rename(self.parent / "legacy*")
        with closing(sqlite3.connect(self.db)) as db:
            db.execute("UPDATE projects SET root='legacy*' WHERE root='legacy'")
            db.commit()
        base = f"workspaces/{project['workspaceId']}/git/"
        for route in ("status", "diff?scope=staged&path=hello"):
            self.request(self.address, base + route, 400, self.admin)
        self.assertFalse(list(self.db.parent.glob("git-read-*")))

    def test_git_diff_selection(self):
        from urllib.parse import urlencode

        repo = self.parent / "selection"
        repo.mkdir()
        env = {k: v for k, v in os.environ.items() if not k.startswith("GIT_")}
        env.update(GIT_CONFIG_NOSYSTEM="1", GIT_CONFIG_GLOBAL=os.devnull)

        def git(*args):
            subprocess.run(["git", *args], cwd=repo, env=env, check=True, timeout=5, capture_output=True)

        git("init", "--quiet", "--template=")
        (repo / "prefix").write_bytes(b"first\n")
        git("add", ".")
        git("-c", "user.name=Fixture", "-c", "user.email=test@example.invalid", "commit", "-qm", "base")
        (repo / "prefix").unlink()
        (repo / "prefix").mkdir()
        (repo / "prefix/another").write_bytes(b"other content\n")
        git("add", ".")
        (repo / "-").write_bytes(b"dash filename\n")
        project = self.register("selection", "diff-selection")
        base = f"workspaces/{project['workspaceId']}/git/"

        def diff(path, scope, status=200):
            query = urlencode(dict(path=path, scope=scope))
            return self.request(self.address, base + "diff?" + query, status, self.admin)[0]

        with self.subTest("no directory expansion"):
            diff("prefix", "staged", 400)
        with self.subTest("dash is a file"):
            self.assertIn("+dash filename", diff("-", "worktree")["patch"])
        self.assertIn("+other content", diff("prefix/another", "staged")["patch"])
        before = self.request(self.address, base + "status", 200, self.admin)[0]
        (repo / "-").write_bytes(b"other content\n")
        after = self.request(self.address, base + "status", 200, self.admin)[0]
        self.assertNotEqual(before["revision"], after["revision"])
        if os.name == "posix":
            (repo / "unsafe").symlink_to(self.parent)
            self.request(self.address, base + "status", 400, self.admin)
        self.assertFalse(list(self.db.parent.glob("git-read-*")))

    def test_worktree_uncertain_delivery(self):
        repo = self.parent / "source"
        repo.mkdir()
        env = {key: value for key, value in os.environ.items() if not key.startswith("GIT_")}
        env.update(GIT_CONFIG_NOSYSTEM="1", GIT_CONFIG_GLOBAL=os.devnull)

        def git(*args):
            return subprocess.run(["git", *args], cwd=repo, env=env, timeout=8,
                                  check=True, capture_output=True).stdout.strip()

        git("init", "-q", "--template=", "--initial-branch=main")
        git("-c", "user.name=Fixture", "-c", "user.email=test@example.invalid",
            "commit", "-qm", "base", "--allow-empty")
        git("branch", "topic")
        git("branch", "other")
        project = self.register("source", "uncertain")
        route = f"projects/{project['id']}/worktrees"
        create = dict(action="create", branch="topic", expectedOid=git("rev-parse", "HEAD").decode(), confirm=True)
        headers = {**self.admin, "Idempotency-Key": "uncertain"}
        with closing(sqlite3.connect(self.db)) as db:
            db.execute("CREATE TRIGGER reject_outcome BEFORE INSERT ON worktree_results "
                       "BEGIN SELECT RAISE(ABORT, 'denied'); END")
            db.commit()
            self.request(self.address, route, 503, headers, create)
            db.execute("DROP TRIGGER reject_outcome")
            db.commit()
            self.assertEqual(db.execute("SELECT count(*) FROM worktree_attempts").fetchone()[0], 1)
            self.assertEqual(db.execute("SELECT count(*) FROM worktree_results").fetchone()[0], 0)
        before = git("worktree", "list", "--porcelain")
        self.assertIn(b"refs/heads/topic", before)
        self.request(self.address, route, 409, headers, create)
        self.address = self.restart()
        headers = {**self.login(self.address, "admin"), "Idempotency-Key": "other"}
        self.request(self.address, route, 409, headers, dict(create, branch="other"))
        self.assertEqual(git("worktree", "list", "--porcelain"), before)
        self.assertEqual(len(list(self.parent.glob("yiwo-*"))), 1)

    def test_worktree_publication_bounds(self):
        env = {key: value for key, value in os.environ.items() if not key.startswith("GIT_")}
        env.update(GIT_CONFIG_NOSYSTEM="1", GIT_CONFIG_GLOBAL=os.devnull)
        for mode in ("admin", "deep", "full"):
            with self.subTest(mode=mode):
                root = "/".join(["deep"] * 62) if mode == "deep" else mode
                repo = self.parent / root
                repo.mkdir(parents=True)

                def git(*args):
                    return subprocess.run(["git", *args], cwd=repo, env=env, timeout=8,
                                          check=True, capture_output=True).stdout.strip()

                git("init", "-q", "--template=", "--initial-branch=main")
                git("-c", "user.name=Fixture", "-c", "user.email=test@example.invalid",
                    "commit", "-qm", "base", "--allow-empty")
                git("branch", "topic")
                oid = git("rev-parse", "HEAD").decode()
                registry = repo / ".git/worktrees"
                if mode == "full":
                    for i in range(256):
                        entry = registry / str(i)
                        entry.mkdir(parents=True)
                        (entry / "HEAD").write_text(oid + "\n")
                project = self.register(root, mode)
                route = f"projects/{project['id']}/worktrees"
                create = dict(action="create", branch="topic", expectedOid=oid, confirm=True)
                headers = {**self.admin, "Idempotency-Key": mode}
                if mode == "admin":
                    wid = self.request(self.address, route, 200, headers, create)[0]["workspaceId"]
                    name = "yiwo-" + wid
                    self.register(f"{root}/.git/worktrees/{name}", "registered")
                    headers["Idempotency-Key"] = "protected"
                    self.request(self.address, route, 409, headers, dict(create, action="remove", workspaceId=wid))
                    self.assertTrue((registry / name / "HEAD").is_file())
                    self.assertTrue((self.parent / name / ".git").is_file())
                else:
                    before = list(self.parent.glob("yiwo-*"))
                    self.request(self.address, route, 409, headers, create)
                    self.assertEqual(list(self.parent.glob("yiwo-*")), before)
                    self.assertFalse(list(registry.glob("yiwo-*")))
                    with closing(sqlite3.connect(self.db)) as db:
                        self.assertEqual(db.execute("SELECT count(*) FROM worktree_attempts WHERE project_id=?",
                                                   (project["id"],)).fetchone()[0], 0)

    def test_git_guarded_commit(self):
        import json
        from http.client import HTTPConnection
        from time import monotonic, sleep

        repo = self.parent / "commit"
        repo.mkdir()
        env = {k: v for k, v in os.environ.items() if not k.startswith("GIT_")}
        env.update(GIT_CONFIG_NOSYSTEM="1", GIT_CONFIG_GLOBAL=os.devnull, GIT_OPTIONAL_LOCKS="0")

        def git(*args):
            return subprocess.run(["git", *args], cwd=repo, env=env, timeout=8,
                                  check=True, capture_output=True).stdout

        git("init", "-q", "--template=", "--initial-branch=main")
        git("config", "user.name", "Test Writer")
        git("config", "user.email", "test@example.invalid")
        (repo / "file").write_bytes(b"base\n")
        git("add", ".")
        git("commit", "-qm", "base")
        git("pack-refs", "--all")
        parent = git("rev-parse", "HEAD").decode().strip()
        (repo / "file").write_bytes(b"approved\n")
        (repo / "folder").mkdir()
        (repo / "folder/entry").write_bytes(b"entry\n")
        git("add", ".")
        (repo / "file").write_bytes(b"uncommitted\n")
        project = self.register("commit", "commit")
        self.membership(project, "member", "gitWrite", 1, "writer")
        base = f"workspaces/{project['workspaceId']}/git/"
        message = "Exact message  \n\n# second line\n\t中文"
        paths = ["file", "folder/entry"]

        def post(route, key, data, status=200):
            return self.request(self.address, base + route, status,
                                {**self.member, "Idempotency-Key": key}, data)[0]

        def preview(key, selected=paths):
            revision = self.request(self.address, base + "status", 200, self.member)[0]["revision"]
            plan = dict(action="commit", revision=revision, message=message, paths=selected)
            result = post("preview", key, plan)
            self.assertNotIn("executionUnavailable", result["risks"])
            self.assertEqual(result["plan"], plan)
            self.assertEqual(sorted(item["path"] for item in result["staged"]), selected)
            self.assertEqual(result["author"], dict(name="Test Writer", email="test@example.invalid"))
            return result, dict(previewId=result["previewId"], plan=plan)

        _, stale = preview("stale")
        git("add", "file")
        changed = (repo / ".git/index").read_bytes()
        post("actions", "stale-write", stale, 409)
        self.assertEqual((repo / ".git/index").read_bytes(), changed)
        self.assertEqual(git("rev-parse", "HEAD").decode().strip(), parent)
        (repo / "file").write_bytes(b"approved\n")
        git("add", "file")
        (repo / "file").write_bytes(b"uncommitted\n")
        index = (repo / ".git/index").read_bytes()
        # Replace the index during the locked inventory. Refuse the write
        # without installing prepared objects or reversing the other edit.
        from concurrent.futures import ThreadPoolExecutor

        (repo / "slow").write_bytes(bytes(32 * 1024 * 1024))
        _, race = preview("race")
        objects = set((repo / ".git/objects").rglob("*"))
        with ThreadPoolExecutor(max_workers=1) as pool:
            pending = pool.submit(post, "actions", "race-write", race)
            end = monotonic() + 8
            while not (repo / ".git/index.lock").exists():
                if pending.done():
                    pending.result()
                    self.fail("missed index lock")
                self.assertLess(monotonic(), end)
                sleep(0.001)
            (repo / ".git/index").write_bytes(changed)
            failed = pending.result(timeout=8)
        self.assertEqual(failed["state"], "failed")
        self.assertNotIn("commitId", failed)
        self.assertEqual(post("actions", "race-write", race), failed)
        self.assertEqual(git("rev-parse", "HEAD").decode().strip(), parent)
        self.assertEqual((repo / ".git/index").read_bytes(), changed)
        self.assertEqual(set((repo / ".git/objects").rglob("*")), objects)
        (repo / "slow").unlink()
        (repo / ".git/index").write_bytes(index)
        approved, body = preview("approved")
        self.assertEqual(approved["head"], parent)
        post("actions", "altered", dict(body, plan=dict(body["plan"], message="changed")), 409)
        self.assertEqual((repo / ".git/index").read_bytes(), index)
        with closing(HTTPConnection(*self.address, timeout=8)) as conn, closing(sqlite3.connect(self.db)) as db:
            headers = {**self.member, "Content-Type": "application/json", "Idempotency-Key": "write"}
            conn.request("POST", "/api/v1/" + base + "actions", json.dumps(body), headers)
            end = monotonic() + 8
            while not db.execute("SELECT count(*) FROM git_results WHERE outcome='completed'").fetchone()[0]:
                self.assertLess(monotonic(), end)
                sleep(0.01)
        # No response was read. Reopen the service before retrying by key.
        self.address = self.restart()
        reply = post("actions", "write", body)
        self.assertEqual(reply["state"], "completed")
        self.assertEqual(reply, self.request(self.address, base + "actions/write", 200, self.member)[0])
        post("actions", "reused", body, 409)
        self.assertEqual(reply["commitId"], git("rev-parse", "HEAD").decode().strip())
        headers, content = git("cat-file", "commit", "HEAD").split(b"\n\n", 1)
        self.assertEqual(content, message.encode())
        self.assertEqual(headers.splitlines()[:2], [b"tree " + approved["treeId"].encode(),
                                                   b"parent " + parent.encode()])
        self.assertIn(b"\nauthor Test Writer <test@example.invalid> ", headers)
        self.assertEqual(git("show", "HEAD:file"), b"approved\n")
        self.assertEqual(git("show", "HEAD:folder/entry"), b"entry\n")
        self.assertEqual(git("rev-list", "--count", "HEAD"), b"2\n")
        self.assertEqual((repo / "file").read_bytes(), b"uncommitted\n")
        self.assertEqual((repo / ".git/index").read_bytes(), index)
        git("fsck", "--full", "--no-reflogs")

        git("add", "file")
        _, lost = preview("lost", ["file"])
        with closing(sqlite3.connect(self.db)) as db:
            db.execute("CREATE TRIGGER refuse_result BEFORE INSERT ON git_results "
                       "BEGIN SELECT RAISE(ABORT, 'denied'); END")
            db.commit()
            post("actions", "unknown-write", lost, 503)
            db.execute("DROP TRIGGER refuse_result")
            db.commit()
        self.assertEqual(git("rev-list", "--count", "HEAD"), b"3\n")
        tip = git("rev-parse", "HEAD")
        unknown = post("actions", "unknown-write", lost)
        self.assertEqual(unknown["state"], "unknown")
        self.assertNotIn("commitId", unknown)
        self.assertEqual(git("rev-parse", "HEAD"), tip)
        self.assertFalse(list((repo / ".git").rglob("*.lock")))

    def test_git_commit_initial_and_detached(self):
        repo = self.parent / "initial"
        repo.mkdir()
        env = {k: v for k, v in os.environ.items() if not k.startswith("GIT_")}
        env.update(GIT_CONFIG_NOSYSTEM="1", GIT_CONFIG_GLOBAL=os.devnull, GIT_OPTIONAL_LOCKS="0")

        def git(*args):
            return subprocess.run(["git", *args], cwd=repo, env=env, timeout=8,
                                  check=True, capture_output=True).stdout.strip().decode()

        git("init", "-q", "--template=", "--initial-branch=main")
        git("config", "user.name", "Test Writer")
        git("config", "user.email", "test@example.invalid")
        (repo / "first").write_bytes(b"initial\n")
        git("add", "first")
        project = self.register("initial", "register")
        base = f"workspaces/{project['workspaceId']}/git/"

        def post(route, key, data, status=200):
            return self.request(self.address, base + route, status,
                                {**self.admin, "Idempotency-Key": key}, data)[0]

        def plan(paths):
            revision = self.request(self.address, base + "status", 200, self.admin)[0]["revision"]
            return dict(action="commit", revision=revision, message="Case", paths=paths)

        def confirm(key, paths, parent):
            request = plan(paths)
            preview = post("preview", key, request)
            self.assertEqual(preview["head"], parent)
            reply = post("actions", key + "-write", dict(previewId=preview["previewId"], plan=request))
            self.assertEqual(reply["state"], "completed")
            self.assertEqual(git("rev-parse", "HEAD"), reply["commitId"])
            self.assertEqual(git("rev-parse", "HEAD^{tree}"), preview["treeId"])
            return reply["commitId"]

        original = confirm("initial", ["first"], None)
        self.assertEqual(git("rev-list", "--parents", "-1", "HEAD"), original)
        # A packed reference can occupy a prefix even without a loose file.
        git("branch", "topic/sub")
        git("pack-refs", "--all")
        namespace = repo / ".git/refs/heads/topic"
        if namespace.is_dir():
            namespace.rmdir()
        packed = (repo / ".git/packed-refs").read_bytes()
        for i, branch in enumerate(("topic", "main/sub")):
            with self.subTest(unborn=branch):
                git("symbolic-ref", "HEAD", f"refs/heads/{branch}")
                post("preview", f"conflict-{i}", plan(["first"]), 409)
                self.assertEqual((repo / ".git/packed-refs").read_bytes(), packed)
                self.assertEqual(git("rev-parse", "refs/heads/main"), original)
                self.assertEqual(git("rev-parse", "refs/heads/topic/sub"), original)
                self.assertFalse((repo / ".git/refs/heads" / branch).exists())
        git("symbolic-ref", "HEAD", "refs/heads/main")
        git("switch", "--detach", "-q")
        git("mv", "first", "renamed")
        post("preview", "partial-rename", plan(["renamed"]), 409)
        detached = confirm("detached", ["first", "renamed"], original)
        self.assertEqual(git("rev-parse", "main"), original)
        self.assertEqual(git("rev-parse", "HEAD^"), original)
        (repo / "renamed").write_bytes(b"new bytes\n")
        git("add", "renamed")
        # A cached tree cannot stand in for a missing staged blob.
        git("write-tree")
        oid = git("rev-parse", ":renamed")
        (repo / ".git/objects" / oid[:2] / oid[2:]).unlink()
        post("preview", "missing-blob", plan(["renamed"]), 409)
        self.assertEqual(git("rev-parse", "HEAD"), detached)

    def test_git_index_selection(self):
        repo = self.parent / "index"
        repo.mkdir()
        env = {k: v for k, v in os.environ.items() if not k.startswith("GIT_")}
        env.update(GIT_CONFIG_NOSYSTEM="1", GIT_CONFIG_GLOBAL=os.devnull, GIT_OPTIONAL_LOCKS="0")

        def git(*args):
            return subprocess.run(["git", *args], cwd=repo, env=env, timeout=8,
                                  check=True, capture_output=True).stdout.strip().decode()

        git("init", "-q", "--template=", "--initial-branch=main")
        git("config", "user.name", "Test Writer")
        git("config", "user.email", "test@example.invalid")
        (repo / "old").write_bytes(b"moved content\n")
        (repo / "partial").write_bytes(b"base\n")
        git("add", ".")
        git("commit", "-qm", "base")
        head = git("rev-parse", "HEAD")
        (repo / "partial").write_bytes(b"previous staged\n")
        (repo / "other").write_bytes(b"independent\n")
        git("add", "partial", "other")
        (repo / "partial").write_bytes(b"current content\n")
        (repo / "other").write_bytes(b"independent local\n")
        (repo / "old").rename(repo / "new name")
        project = self.register("index", "index")
        self.membership(project, "member", "gitWrite", 1, "writer")
        base = f"workspaces/{project['workspaceId']}/git/"

        def post(endpoint, key, data, status=200):
            return self.request(self.address, base + endpoint, status,
                                {**self.member, "Idempotency-Key": key}, data)[0]

        def preview(key, action, paths, status=200):
            revision = self.request(self.address, base + "status", 200, self.member)[0]["revision"]
            plan = dict(action=action, revision=revision, paths=paths)
            result = post("preview", key, plan, status)
            if status == 200:
                self.assertNotIn("executionUnavailable", result["risks"])
                return dict(previewId=result["previewId"], plan=plan)

        def working():
            return {f.name: f.read_bytes() for f in repo.iterdir() if f.is_file()}

        def confirm(key, request):
            reply = post("actions", key, request)
            self.assertEqual(reply["state"], "completed")
            saved = (repo / ".git/index").read_bytes()
            self.assertEqual(post("actions", key, request), reply)
            self.assertEqual((repo / ".git/index").read_bytes(), saved)
            self.assertEqual(git("rev-parse", "HEAD"), head)
            self.assertEqual(git("ls-files", "--stage", "other"), unrelated)
            self.assertFalse(list((repo / ".git").rglob("*.lock")))

        paths = ["old", "new name", "partial"]
        preview("empty", "stage", [], 400)
        preview("duplicate", "stage", ["partial", "partial"], 400)
        preview("absent", "stage", ["absent"], 409)
        stale = preview("stale", "stage", paths)
        git("add", "other")
        before = (repo / ".git/index").read_bytes()
        post("actions", "stale-index", stale, 409)
        self.assertEqual((repo / ".git/index").read_bytes(), before)
        self.assertEqual(git("show", ":partial"), "previous staged")
        (repo / "other").write_bytes(b"more unrelated work\n")
        unrelated = git("ls-files", "--stage", "other")
        (repo / "intent").write_bytes(b"unrelated pending file")
        git("add", "-N", "intent")
        intent = git("ls-files", "--debug", "intent")
        files = working()
        confirm("stage-write", preview("stage", "stage", paths))
        self.assertEqual(working(), files)
        self.assertEqual(git("show", ":partial"), "current content")
        self.assertEqual(git("show", ":new name"), "moved content")
        self.assertEqual(git("ls-files", "--stage", "old"), "")
        self.assertIn("R100\told\tnew name", git("diff", "--cached", "-M", "--name-status"))
        preview("incomplete", "unstage", ["new name"], 409)
        preview("empty-undo", "unstage", [], 400)
        preview("duplicate-undo", "unstage", ["old", "old"], 400)
        (repo / "partial").write_bytes(b"later local change\n")
        files = working()
        confirm("undo-write", preview("undo", "unstage", paths))
        self.assertEqual(working(), files)
        self.assertEqual(git("show", ":partial"), "base")
        self.assertEqual(git("show", ":old"), "moved content")
        self.assertEqual(git("ls-files", "--stage", "new name"), "")
        self.assertEqual(git("diff", "--cached", "--name-only"), "other")
        self.assertEqual(git("ls-files", "--debug", "intent"), intent)
        # An option-like path is a literal file. Duplicate content may share a blob.
        for path in ("--all", "twin"):
            (repo / path).write_bytes(b"shared bytes")
        confirm("literal-write", preview("literal", "stage", ["--all", "twin"]))
        self.assertEqual(git("show", ":--all"), "shared bytes")
        self.assertEqual(git("show", ":twin"), "shared bytes")
        self.assertEqual(git("show", ":partial"), "base")
        stale = preview("undo-stale", "unstage", ["--all"])
        (repo / "another").write_bytes(b"external")
        git("add", "another")
        before = (repo / ".git/index").read_bytes()
        post("actions", "undo-stale-write", stale, 409)
        self.assertEqual((repo / ".git/index").read_bytes(), before)
        (repo / ".gitattributes").write_text("partial text\n")
        preview("filtered", "stage", ["partial"], 409)
        git("add", ".gitattributes")
        (repo / ".gitattributes").unlink()
        preview("indexed-filter", "stage", ["partial"], 409)
        git("reset", "-q", "--no-refresh", "HEAD", "--", ".gitattributes")

        # Change the selected file in the locked scan. Do not publish
        # the private blob or prepared index, even on a retry.
        from concurrent.futures import ThreadPoolExecutor
        from time import monotonic, sleep

        (repo / "slow").write_bytes(bytes(32 * 1024 * 1024))
        stale = preview("lock-scan", "stage", ["partial"])
        before = (repo / ".git/index").read_bytes()
        objects = set((repo / ".git/objects").rglob("*"))
        with ThreadPoolExecutor(max_workers=1) as pool:
            pending = pool.submit(post, "actions", "scan-write", stale)
            deadline = monotonic() + 8
            while not (repo / ".git/index.lock").exists():
                if pending.done():
                    pending.result()
                    self.fail("missed index lock")
                self.assertLess(monotonic(), deadline)
                sleep(0.001)
            (repo / "partial").write_bytes(b"external modification")
            self.assertEqual(pending.result(timeout=8)["state"], "failed")
        self.assertEqual(post("actions", "scan-write", stale)["state"], "failed")
        self.assertEqual((repo / "partial").read_bytes(), b"external modification")
        self.assertEqual((repo / ".git/index").read_bytes(), before)
        self.assertEqual(set((repo / ".git/objects").rglob("*")), objects)
        self.assertFalse(list((repo / ".git").rglob("*.lock")))
        (repo / "slow").unlink()

        # Fault after replacing the index leaves a query-only attempt.
        lost = preview("lost", "unstage", ["--all"])
        with closing(sqlite3.connect(self.db)) as db:
            db.execute("CREATE TRIGGER refuse_result BEFORE INSERT ON git_results "
                       "BEGIN SELECT RAISE(ABORT, 'denied'); END")
            db.commit()
            post("actions", "lost-write", lost, 503)
            db.execute("DROP TRIGGER refuse_result")
            db.commit()
        self.assertEqual(git("ls-files", "--stage", "--", "--all"), "")
        git("add", "--", "--all")
        before = (repo / ".git/index").read_bytes()
        self.assertEqual(post("actions", "lost-write", lost)["state"], "unknown")
        self.assertEqual((repo / ".git/index").read_bytes(), before)
        self.assertEqual(git("show", ":--all"), "shared bytes")

    def test_git_branches(self):
        repo = self.parent / "repo"
        repo.mkdir()
        env = {key: value for key, value in os.environ.items() if not key.startswith("GIT_")}
        env.update(GIT_CONFIG_NOSYSTEM="1", GIT_CONFIG_GLOBAL=os.devnull, GIT_OPTIONAL_LOCKS="0")

        def git(*args):
            return subprocess.run(["git", *args], cwd=repo, env=env, timeout=8,
                                  check=True, capture_output=True).stdout.strip().decode()

        git("init", "-q", "--template=", "--initial-branch=main")
        git("config", "user.name", "Test Writer")
        git("config", "user.email", "test@example.invalid")
        (repo / "file").write_bytes(b"base\n")
        (repo / "old").write_bytes(b"old\n")
        git("add", ".")
        git("commit", "-qm", "base")
        original = git("rev-parse", "HEAD")
        git("switch", "-qc", "source")
        (repo / "file").write_bytes(b"updated\n")
        (repo / "old").unlink()
        (repo / "new").write_bytes(b"target\n")
        git("add", "-A")
        git("commit", "-qm", "update")
        target = git("rev-parse", "HEAD")
        git("switch", "-q", "main")
        git("worktree", "add", "-q", str(self.parent / "busy"), "source")
        (repo / "extra").write_bytes(b"untouched")
        project = self.register("repo", "repo")
        self.membership(project, "member", "gitWrite", 1, "add")
        base = f"workspaces/{project['workspaceId']}/git/"

        def post(endpoint, key, data, status=200):
            return self.request(self.address, base + endpoint, status,
                                {**self.member, "Idempotency-Key": key}, data)[0]

        def preview(key, branch, status=200, start=None):
            revision = self.request(self.address, base + "status", 200, self.member)[0]["revision"]
            plan = dict(action="branchSwitch", revision=revision, branch=branch)
            if start:
                plan.update(action="branchCreate", startPoint=start)
            result = post("preview", key, plan, status)
            if status == 200:
                self.assertNotIn("executionUnavailable", result["risks"])
                return dict(previewId=result["previewId"], plan=plan)

        preview("invalid", "-bad", 400, "HEAD")
        preview("exists", "source", 409, "HEAD")
        preview("occupied", "source", 409)
        add = preview("create", "topic", start="source")
        self.assertEqual(git("branch", "--list", "topic"), "")
        reply = post("actions", "add", add)
        self.assertEqual(reply["state"], "completed")
        self.assertEqual(git("rev-parse", "topic"), target)
        self.assertEqual(git("rev-parse", "HEAD"), original)
        self.assertEqual(git("branch", "--show-current"), "main")
        self.assertEqual(post("actions", "add", add), reply)
        busy = preview("before-occupation", "topic")
        git("worktree", "add", "-q", str(self.parent / "occupied"), "topic")
        post("actions", "became-occupied", busy, 409)
        git("worktree", "remove", str(self.parent / "occupied"))
        blocked = preview("unlocked", "topic")
        lock = repo / ".git/HEAD.lock"
        lock.write_bytes(b"independent writer")
        post("actions", "locked", blocked, 409)
        self.assertEqual(lock.read_bytes(), b"independent writer")
        lock.unlink()
        first = preview("switch", "topic")
        (repo / "new").write_bytes(b"external")
        post("actions", "stale", first, 409)
        preview("collision", "topic", 409)
        self.assertEqual((repo / "new").read_bytes(), b"external")
        (repo / "new").unlink()
        (repo / "file").write_bytes(b"mine")
        preview("dirty", "topic", 409)
        self.assertEqual((repo / "file").read_bytes(), b"mine")
        (repo / "file").write_bytes(b"base\n")
        self.assertEqual(git("branch", "--show-current"), "main")
        self.assertEqual(git("rev-parse", "HEAD"), original)
        self.assertEqual((repo / "old").read_bytes(), b"old\n")
        self.assertFalse((repo / "new").exists())
        self.assertEqual((repo / "extra").read_bytes(), b"untouched")
        (repo / ".gitattributes").write_bytes(b"file text\n")
        preview("filtered", "topic", 409)
        (repo / ".gitattributes").unlink()
        git("update-index", "--assume-unchanged", "file")
        preview("hidden", "topic", 409)
        git("update-index", "--no-assume-unchanged", "file")
        (repo / "pending").write_bytes(b"pending")
        git("add", "-N", "pending")
        intent = git("ls-files", "--stage", "pending")
        self.assertTrue(intent)
        preview("intent-to-add", "topic", 409)
        self.assertEqual(git("ls-files", "--stage", "pending"), intent)
        self.assertEqual((repo / "pending").read_bytes(), b"pending")
        git("reset", "-q", "--", "pending")
        (repo / "pending").unlink()
        git("symbolic-ref", "refs/heads/source", "refs/heads/topic")
        self.assertEqual(git("-C", str(self.parent / "busy"), "symbolic-ref", "HEAD"), "refs/heads/topic")
        preview("symbolic-occupancy", "topic", 409)
        git("update-ref", "--no-deref", "refs/heads/source", target)
        self.assertEqual(git("branch", "--show-current"), "main")
        git("pack-refs", "--all")
        ready = preview("clean", "topic")
        switched = post("actions", "change", ready)
        self.assertEqual(switched["state"], "completed")
        self.assertEqual(post("actions", "change", ready), switched)
        self.assertEqual(git("branch", "--show-current"), "topic")
        self.assertEqual(git("rev-parse", "HEAD"), target)
        self.assertEqual((repo / "file").read_bytes(), b"updated\n")
        self.assertFalse((repo / "old").exists())
        self.assertEqual((repo / "new").read_bytes(), b"target\n")
        self.assertEqual((repo / "extra").read_bytes(), b"untouched")
        self.assertEqual(git("status", "--porcelain"), "?? extra")
        self.assertFalse(list((repo / ".git").rglob("*.lock")))

        # Revoke while the worker has its locks and is hashing live bytes.
        from concurrent.futures import ThreadPoolExecutor
        from time import monotonic, sleep

        (repo / "slow").write_bytes(bytes(32 * 1024 * 1024))
        rejected = preview("revoke", "main")
        with ThreadPoolExecutor(max_workers=1) as pool:
            pending = pool.submit(post, "actions", "revoked", rejected, 403)
            deadline = monotonic() + 8
            while not lock.exists():
                if pending.done():
                    pending.result()
                    self.fail("missed the publication lock")
                self.assertLess(monotonic(), deadline)
                sleep(0.001)
            self.membership(project, "member", "view", 2, "revoke")
            pending.result(timeout=8)
        self.assertEqual(git("branch", "--show-current"), "topic")
        self.assertEqual((repo / "file").read_bytes(), b"updated\n")
        self.assertFalse(list((repo / ".git").rglob("*.lock")))
        self.membership(project, "member", "gitWrite", 3, "regrant")
        self.assertEqual(post("actions", "revoked", rejected)["state"], "failed")
        (repo / "slow").unlink()

        # Switching between equal trees must preserve the actual index.
        git("branch", "same")
        (repo / "file").write_bytes(b"pending\n")
        git("add", "file")
        (repo / "file").write_bytes(b"extra work\n")
        saved = (repo / ".git/index").read_bytes()
        same = preview("same-tree", "same")
        self.assertEqual(post("actions", "same-write", same)["state"], "completed")
        self.assertEqual(git("branch", "--show-current"), "same")
        self.assertEqual((repo / ".git/index").read_bytes(), saved)
        self.assertEqual((repo / "file").read_bytes(), b"extra work\n")

        # Losing the receipt after publication must never dispatch again.
        lost = preview("nested", "test/recovery", start=target)
        with closing(sqlite3.connect(self.db)) as db:
            db.execute("CREATE TRIGGER refuse_result BEFORE INSERT ON git_results "
                       "BEGIN SELECT RAISE(ABORT, 'denied'); END")
            db.commit()
            post("actions", "lost", lost, 503)
            db.execute("DROP TRIGGER refuse_result")
            db.commit()
        self.assertEqual(git("rev-parse", "test/recovery"), target)
        git("branch", "-d", "test/recovery")
        self.assertEqual(post("actions", "lost", lost)["state"], "unknown")
        self.assertEqual(git("branch", "--list", "test/recovery"), "")
        preview("unresolved", "main", 409)

    def test_git_confirmation_exact_inputs(self):
        repo = self.parent / "exact"
        repo.mkdir()
        env = {k: v for k, v in os.environ.items() if not k.startswith("GIT_")}
        env.update(GIT_CONFIG_NOSYSTEM="1", GIT_CONFIG_GLOBAL=os.devnull)

        def git(*args):
            return subprocess.run(["git", *args], cwd=repo, env=env, timeout=8,
                                  check=True, capture_output=True).stdout.strip().decode()

        git("init", "-q", "--template=", "--initial-branch=main")
        git("config", "user.name", "Fixture")
        git("config", "user.email", "fixture@example.invalid")
        (repo / "name").write_text("base")
        git("add", ".")
        git("commit", "-qm", "base")
        oid = git("rev-parse", "HEAD")
        project = self.register("exact", "exact")
        base = f"workspaces/{project['workspaceId']}/git/"

        def deny(key, **fields):
            revision = self.request(self.address, base + "status", 200, self.admin)[0]["revision"]
            headers = {**self.admin, "Idempotency-Key": key}
            self.request(self.address, base + "preview", 409, headers, dict(fields, revision=revision))

        git("branch", "refs/heads/absent")
        with self.subTest("non-exact branch"):
            deny("missing", action="branchCreate", branch="test", startPoint="absent")
        (repo / "name").write_text("staged")
        git("add", "name")
        merge = repo / ".git/MERGE_HEAD"
        merge.write_text(oid + "\n")
        with self.subTest("unsupported merge"):
            deny("merge", action="commit", message="Reviewed", paths=["name"])
        merge.unlink()
        (repo / "second").write_text("independent")
        git("add", "second")
        with self.subTest("incomplete staged set"):
            deny("partial", action="commit", message="Reviewed", paths=["name"])
        git("rm", "--cached", "second")
        git("update-index", "--add", "--cacheinfo", "160000," + oid + ",sub")
        with self.subTest("hidden staged gitlink"):
            deny("addition", action="commit", message="Reviewed", paths=["name"])
        git("commit", "-qm", "gitlink")
        git("update-index", "--force-remove", "sub")
        (repo / "name").write_text("new")
        git("add", "name")
        with self.subTest("hidden removed gitlink"):
            deny("deletion", action="commit", message="Reviewed", paths=["name"])

    def test_git_confirmation_race(self):
        import json
        from concurrent.futures import ThreadPoolExecutor
        from http.client import HTTPConnection
        from threading import Barrier
        from time import monotonic, sleep

        repo = self.parent / "race"
        repo.mkdir()
        env = {k: v for k, v in os.environ.items() if not k.startswith("GIT_")}
        env.update(GIT_CONFIG_NOSYSTEM="1", GIT_CONFIG_GLOBAL=os.devnull)
        subprocess.run(["git", "init", "--quiet", "--template=", "--initial-branch=main"],
                       cwd=repo, env=env, check=True, timeout=5)
        (repo / "pending").write_bytes(b"pending")
        project = self.register("race", "race")
        base = f"workspaces/{project['workspaceId']}/git/"
        revision = self.request(self.address, base + "status", 200, self.admin)[0]["revision"]
        plan = dict(action="stage", revision=revision, paths=["pending"])

        def preview(key):
            result = self.request(self.address, base + "preview", 200,
                                  {**self.admin, "Idempotency-Key": key}, plan)[0]
            return dict(previewId=result["previewId"], plan=plan)

        def submit(body, key):
            connection = HTTPConnection(*self.address, timeout=8)
            headers = {"Content-Type": "application/json", "Idempotency-Key": key, **self.admin}
            connection.request("POST", "/api/v1/" + base + "actions", json.dumps(body), headers)
            return connection

        # Discard a committed response before reading any bytes from it.
        lost = preview("lost-preview")
        with closing(submit(lost, "lost-write")), closing(sqlite3.connect(self.db)) as db:
            end = monotonic() + 4
            while not db.execute("SELECT count(*) FROM git_results").fetchone()[0]:
                self.assertLess(monotonic(), end)
                sleep(0.01)
        headers = {**self.admin, "Idempotency-Key": "lost-write"}
        retried = self.request(self.address, base + "actions", 200, headers, lost)[0]
        self.assertEqual(retried, self.request(self.address, base + "actions/lost-write", 200, self.admin)[0])
        barrier = Barrier(2, timeout=4)
        self.assertEqual(retried["state"], "completed")
        plan = dict(action="unstage", paths=["pending"],
                    revision=self.request(self.address, base + "status", 200, self.admin)[0]["revision"])
        shared = preview("race-preview")

        def compete(key):
            barrier.wait()
            with closing(submit(shared, key)) as connection, connection.getresponse() as response:
                response.read()
                return response.status

        with ThreadPoolExecutor(max_workers=2) as pool:
            self.assertEqual(sorted(pool.map(compete, ["first", "second"])), [200, 409])
        with closing(sqlite3.connect(self.db)) as db:
            self.assertEqual(db.execute("SELECT count(*) FROM git_attempts").fetchone()[0], 2)
            self.assertEqual(db.execute("SELECT count(*) FROM git_results").fetchone()[0], 2)
        listing = subprocess.run(["git", "ls-files", "--stage"], cwd=repo, env=env,
                                 timeout=5, check=True, capture_output=True)
        self.assertEqual(listing.stdout, b"")
        self.assertEqual((repo / "pending").read_bytes(), b"pending")

    def test_git_confirmation(self):
        repo = self.parent / "repo"
        repo.mkdir()
        env = {key: value for key, value in os.environ.items() if not key.startswith("GIT_")}
        env.update(GIT_CONFIG_NOSYSTEM="1", GIT_CONFIG_GLOBAL=os.devnull, GIT_OPTIONAL_LOCKS="0")

        def git(*args):
            return subprocess.run(["git", *args], cwd=repo, env=env, timeout=5,
                                  check=True, capture_output=True).stdout.strip().decode()

        git("init", "-q", "--template=", "--initial-branch=main")
        git("config", "user.name", "Test Writer")
        git("config", "user.email", "test@example.invalid")
        (repo / "file").write_bytes(b"base\n")
        (repo / ".gitignore").write_bytes(b"ignored\n")
        git("add", ".")
        git("commit", "-qm", "base")
        git("branch", "topic")
        (repo / "file").write_bytes(b"staged\n")
        git("add", "file")
        (repo / "file").write_bytes(b"working\n")
        project = self.register("repo", "repo")
        self.membership(project, "member", "gitWrite", 1, "add")
        self.membership(project, "peer", "view", 2, "read")
        peer = self.login(self.address, "peer")
        base = f"workspaces/{project['workspaceId']}/git/"
        revision = self.request(self.address, base + "status", 200, self.member)[0]["revision"]

        def post(route, key, data, status=200, user=None):
            headers = {**(user or self.member), "Idempotency-Key": key}
            return self.request(self.address, base + route, status, headers, data)[0]

        def source():
            return {f: f.read_bytes() for f in repo.rglob("*") if f.is_file()}

        approved_tree = git("write-tree")
        original = source()
        stage = dict(action="stage", revision=revision, paths=["file"])
        post("preview", "denied", stage, 403, peer)
        for fields in (dict(paths=[]), dict(paths=["file", "file"]), dict(paths=["../file"]), dict(extra=True)):
            post("preview", "invalid", dict(stage, **fields), 400)
        post("preview", "stale", dict(stage, revision=revision + 1), 409)
        post("actions", "unknown", dict(previewId="0" * 32, plan=stage), 404)
        plans = [stage, dict(stage, action="unstage"), dict(stage, action="commit", message="Reviewed"),
                 dict(action="branchCreate", revision=revision, branch="new", startPoint="HEAD"),
                 dict(action="branchSwitch", revision=revision, branch="topic")]
        previews = []
        for i, plan in enumerate(plans):
            result = post("preview", f"preview-{i}", plan)
            self.assertEqual(result["plan"], plan)
            self.assertEqual(result["workspaceId"], project["workspaceId"])
            self.assertEqual(result["head"], git("rev-parse", "HEAD"))
            self.assertEqual([item["path"] for item in result["staged"]], ["file"])
            self.assertTrue(result["risks"])
            if plan["action"] == "commit":
                self.assertEqual(result["author"], dict(name="Test Writer", email="test@example.invalid"))
                self.assertEqual(result["treeId"], approved_tree)
            previews.append(dict(previewId=result["previewId"], plan=plan))
        self.assertEqual(source(), original)
        action = previews[0]
        post("actions", "device", action, 404, self.login(self.address, "member"))
        post("actions", "peer", action, 403, peer)
        post("actions", "admin", action, 404, self.admin)
        post("actions", "changed", dict(action, plan=plans[1]), 409)
        post("actions", "preview-0", action, 409)
        self.assertEqual(source(), original)
        expires = post("preview", "short", stage)
        self.assertEqual(post("preview", "short", stage), expires)
        post("preview", "short", plans[1], 409)
        with closing(sqlite3.connect(self.db)) as db:
            db.execute("UPDATE git_previews SET created_at=1,expires_at=2 WHERE preview_id=?",
                       (expires["previewId"],))
            db.commit()
        post("actions", "late", dict(previewId=expires["previewId"], plan=stage), 410)
        author = post("preview", "author", plans[2])
        git("config", "user.name", "Another Writer")
        post("actions", "new-author", dict(previewId=author["previewId"], plan=plans[2]), 409)
        current = post("preview", "current", stage)
        (repo / "file").write_bytes(b"changed\n")
        post("actions", "edited", dict(previewId=current["previewId"], plan=stage), 409)
        (repo / "file").write_bytes(b"working\n")
        another = post("preview", "another", stage)
        (repo / "other").write_text("other")
        git("add", "other")
        post("actions", "index", dict(previewId=another["previewId"], plan=stage), 409)
        git("rm", "--cached", "other")
        (repo / "other").unlink()
        stale = post("preview", "external", stage)
        (repo / "ignored").write_bytes(b"external")
        post("actions", "external-write", dict(previewId=stale["previewId"], plan=stage), 409)
        self.assertEqual((repo / "ignored").read_bytes(), b"external")
        (repo / "ignored").unlink()
        old = post("preview", "old", stage)
        with closing(sqlite3.connect(self.db)) as db:
            db.execute("CREATE TRIGGER refuse_git BEFORE INSERT ON git_attempts "
                       "BEGIN SELECT RAISE(ABORT, 'denied'); END")
            db.commit()
            post("actions", "unavailable", dict(previewId=old["previewId"], plan=stage), 503)
            db.execute("DROP TRIGGER refuse_git")
            db.commit()
        result = post("preview", "final", plans[2])
        confirmation = dict(previewId=result["previewId"], plan=plans[2])
        reply = post("actions", "write-0", confirmation)
        self.assertEqual(reply["requestId"], "write-0")
        self.assertEqual(reply["state"], "completed")
        self.assertEqual(post("actions", "write-0", confirmation), reply)
        self.assertEqual(self.request(self.address, base + "actions/write-0", 200, self.member)[0], reply)
        post("actions", "repeat", confirmation, 409)
        post("actions", "write-0", action, 409)
        self.membership(project, "member", "view", 3, "downgrade")
        post("actions", "write-0", action, 403)
        self.request(self.address, base + "actions/write-0", 403, self.member)
        self.membership(project, "member", "gitWrite", 4, "restore")
        post("actions", "restore", dict(previewId=old["previewId"], plan=stage), 409)
        with closing(sqlite3.connect(self.db)) as db:
            self.assertEqual(db.execute("SELECT count(*) FROM git_attempts").fetchone()[0], 1)
            self.assertEqual(db.execute("PRAGMA foreign_key_check").fetchall(), [])

    def test_default_workspace_warns_other_executors_without_session_details(self):
        (self.parent / "plain").mkdir()
        project = self.register("plain", "plain")
        self.membership(project, "member", "execute", 1, "grant")
        path = "projects/" + project["id"] + "/workspaces"

        def current():
            return self.request(self.address, path, 200, self.member)[0]["items"]

        before = current()
        self.assertFalse(before[0].get("busy", False))
        self.request(self.address, "sessions", 201, {**self.admin, "Idempotency-Key": "private"},
                     dict(workspaceId=project["workspaceId"], title="Private title", profileId="mock"))
        self.assertEqual(current(), [dict(before[0], busy=True)])
        self.assertEqual(self.request(self.address, "sessions", 200, self.member)[0]["items"], [])
        self.membership(project, "member", "view", 2, "read")
        self.assertFalse(current()[0]["busy"])

    def test_managed_branch_rename(self):
        repo = self.parent / "source"
        repo.mkdir()
        env = {key: value for key, value in os.environ.items() if not key.startswith("GIT_")}
        env.update(GIT_CONFIG_NOSYSTEM="1", GIT_CONFIG_GLOBAL=os.devnull)

        def git(*args, cwd=repo):
            return subprocess.run(["git", *args], cwd=cwd, env=env, timeout=8,
                                  check=True, capture_output=True).stdout.strip()

        git("init", "-q", "--template=", "--initial-branch=main")
        (repo / "file").write_bytes(b"committed\n")
        (repo / ".gitignore").write_bytes(b"ignored\n")
        git("add", ".")
        git("-c", "user.name=Fixture", "-c", "user.email=test@example.invalid", "commit", "-qm", "base")
        oid = git("rev-parse", "HEAD").decode()
        git("-c", "core.logAllRefUpdates=false", "update-ref", "refs/heads/topic", oid)
        project = self.register("source", "rename-project")
        route = f"projects/{project['id']}/worktrees"

        def send(body, key, status=200, user=None):
            headers = {**(user or self.admin), "Idempotency-Key": key}
            return self.request(self.address, route, status, headers, body)[0]

        create = dict(action="create", branch="topic", expectedOid=oid, confirm=True)
        result = send(create, "create")
        wid = result["workspaceId"]
        tree = self.parent / ("yiwo-" + wid)
        admin = repo / ".git/worktrees" / tree.name
        index = (admin / "index").read_bytes()
        before = tree.stat().st_ino
        change = dict(create, action="rename", workspaceId=wid, newBranch="fix/renamed")
        send(dict(change, confirm=False), "cancel", 400)
        send(dict(change, newBranch="../escape"), "invalid", 400)
        send(dict(change, workspaceId=project["workspaceId"]), "unmanaged", 404)
        send(dict(change, newBranch="main"), "exists", 409)
        send(dict(change, expectedOid="a" * 40), "stale", 409)
        self.membership(project, "member", "view", 1, "view")
        send(change, "view", 403, self.member)
        self.membership(project, "member", "gitWrite", 2, "writer")
        send(change, "non-owner", 404, self.member)
        send(dict(change, newBranch="TOPIC"), "case", 400)
        send(dict(change, newBranch="MAIN/sub"), "prefix", 409)
        git("config", "branch.topic.remote", "origin")
        send(change, "tracking", 409)
        git("config", "--unset", "branch.topic.remote")
        lock = repo / ".git/refs/heads/topic.lock"
        lock.write_bytes(b"foreign lock")
        send(change, "locked", 409)
        self.assertEqual(lock.read_bytes(), b"foreign lock")
        lock.unlink()
        (tree / "ignored").write_bytes(b"do not touch")
        send(change, "dirty", 409)
        self.assertEqual((tree / "ignored").read_bytes(), b"do not touch")
        (tree / "ignored").unlink()
        self.assertEqual(git("branch", "--show-current", cwd=tree), b"topic")
        self.assertEqual(send(change, "rename"), result)
        self.assertEqual(send(change, "rename"), result)
        send(dict(change, newBranch="other"), "rename", 409)
        send(change, "stale-name", 409)
        self.assertEqual(tree.stat().st_ino, before)
        self.assertEqual((admin / "index").read_bytes(), index)
        self.assertEqual(git("branch", "--show-current", cwd=tree), b"fix/renamed")
        self.assertEqual(git("rev-parse", "HEAD", cwd=tree).decode(), oid)
        self.assertEqual(git("branch", "--show-current"), b"main")
        self.assertFalse(git("branch", "--list", "topic"))
        self.assertEqual(self.request(self.address, route, 200, self.admin)[0],
                         {"items": [dict(result, branch="fix/renamed", expectedOid=oid)]})
        self.assertEqual(send(dict(change, branch="fix/renamed", newBranch="topic"), "again"), result)
        self.assertEqual(send(dict(create, action="remove", workspaceId=wid), "remove"), result)
        self.assertFalse(tree.exists())
        self.assertEqual(git("rev-parse", "refs/heads/topic").decode(), oid)

        # An owner can rename a member's tree without taking its registration.
        second = send(create, "member-tree", user=self.member)
        second_change = dict(change, **second)
        self.assertEqual(send(second_change, "as-owner"), second)
        member_trees = self.request(self.address, route, 200, self.member)[0]
        self.assertEqual(member_trees["items"], [dict(second, branch="fix/renamed", expectedOid=oid)])
        with closing(sqlite3.connect(self.db)) as db:
            db.execute("CREATE TRIGGER reject_outcome BEFORE INSERT ON worktree_results "
                       "BEGIN SELECT RAISE(ABORT, 'denied'); END")
            db.commit()
            last = dict(second_change, branch="fix/renamed", newBranch="final")
            send(last, "lost", 503, self.member)
            db.execute("DROP TRIGGER reject_outcome")
            db.commit()
        unknown = self.parent / ("yiwo-" + second["workspaceId"])
        self.assertEqual(git("branch", "--show-current", cwd=unknown), b"final")
        send(last, "lost", 409, self.member)
        send(last, "different", 409)
        self.address = self.restart()
        self.admin = self.login(self.address, "admin")
        self.request(self.address, "workspaces/" + second["workspaceId"] + "/tree", 404, self.admin)
        send(last, "restart", 409)
        self.assertEqual(git("branch", "--show-current", cwd=unknown), b"final")
        with closing(sqlite3.connect(self.db)) as db:
            self.assertEqual(db.execute("SELECT count(*) FROM worktree_attempts a LEFT JOIN worktree_results r "
                                        "USING(attempt_id) WHERE a.action='rename' AND r.attempt_id IS NULL").fetchone()[0], 1)

    def test_managed_worktrees(self):
        repo = self.parent / "source"
        repo.mkdir()
        env = {key: value for key, value in os.environ.items() if not key.startswith("GIT_")}
        env.update(GIT_CONFIG_NOSYSTEM="1", GIT_CONFIG_GLOBAL=os.devnull)

        def git(*args, cwd=repo):
            return subprocess.run(["git", *args], cwd=cwd, env=env, timeout=8,
                                  check=True, capture_output=True).stdout.strip()

        git("init", "-q", "--template=", "--initial-branch=main")
        (repo / "file").write_bytes(b"committed\n")
        (repo / ".gitignore").write_bytes(b"ignored\n")
        git("add", ".")
        git("-c", "user.name=Fixture", "-c", "user.email=test@example.invalid", "commit", "-qm", "base")
        git("branch", "topic")
        git("branch", "occupied")
        foreign = self.parent / "foreign"
        git("worktree", "add", "--quiet", str(foreign), "occupied")
        (foreign / "sentinel").write_bytes(b"foreign")
        (repo / "file").write_bytes(b"unrelated\n")
        oid = git("rev-parse", "HEAD").decode()
        project = self.register("source", "source")
        route = f"projects/{project['id']}/worktrees"
        create = dict(action="create", branch="topic", expectedOid=oid, confirm=True)

        def send(body, key, status=200, user=None):
            headers = {**(user or self.admin), "Idempotency-Key": key}
            return self.request(self.address, route, status, headers, body)[0]

        send(dict(create, confirm=False), "no", 400)
        send(dict(create, root="foreign"), "override", 400)
        send(dict(create, branch="../unsafe"), "unsafe", 400)
        rebase = repo / ".git/rebase-merge"
        rebase.mkdir()
        send(create, "rebase", 409)
        rebase.rmdir()
        send(dict(create, branch="occupied"), "busy", 409)
        send(dict(create, branch="main"), "main", 409)
        tree_oid = git("rev-parse", "HEAD^{tree}").decode()
        bad = repo / ".git/refs/heads/bad"
        bad.write_bytes((tree_oid + "\n").encode())
        send(dict(create, branch="bad", expectedOid=tree_oid), "not-commit", 409)
        self.assertFalse(list(self.parent.glob("yiwo-*")))
        bad.unlink()
        send(dict(create, expectedOid="a" * 40), "moved", 409)
        self.membership(project, "member", "view", 1, "view")
        send(create, "read-only", 403, self.member)
        with closing(sqlite3.connect(self.db)) as db:
            db.execute("CREATE TRIGGER reject_attempt BEFORE INSERT ON worktree_attempts "
                       "BEGIN SELECT RAISE(ABORT, 'denied'); END")
            db.commit()
            send(create, "audit", 503)
            db.execute("DROP TRIGGER reject_attempt")
            db.commit()
        self.assertFalse(list(self.parent.glob("yiwo-*")))
        result = send(create, "create")
        self.assertEqual(send(create, "create"), result)
        send(dict(create, branch="main"), "create", 409)
        wid = result["workspaceId"]

        def registered(user):
            return self.request(self.address, route, 200, user)[0]

        self.assertEqual(registered(self.admin), {"items": [dict(result, branch="topic", expectedOid=oid)]})
        spaces = f"projects/{project['id']}/workspaces"
        options = self.request(self.address, spaces, 200, self.admin)[0]["items"]
        self.assertEqual([item["id"] for item in options], [project["workspaceId"], wid])
        self.assertTrue(options[1]["execute"] and options[1]["gitWrite"])
        self.assertFalse(options[1]["default"] or options[1]["busy"])
        self.assertEqual(options[1]["branch"], "topic")
        branches = self.request(self.address, f"workspaces/{project['workspaceId']}/git/branches",
                                200, self.admin)[0]["items"]
        self.assertIn(dict(branch="topic", expectedOid=oid, busy=True), branches)
        status = self.request(self.address, f"workspaces/{wid}/git/status", 200, self.admin)[0]
        self.assertEqual((status["branch"], status["changes"]), ("topic", []))
        self.request(self.address, route, 403, self.member)
        tree = self.parent / ("yiwo-" + wid)
        self.assertEqual(git("branch", "--show-current", cwd=tree), b"topic")
        self.assertEqual(git("status", "--porcelain", cwd=tree), b"")
        self.assertEqual((tree / "file").read_bytes(), b"committed\n")
        self.assertIn(os.fsencode(tree), git("worktree", "list", "--porcelain"))
        send(create, "twice", 409)
        remove = dict(create, action="remove", workspaceId=wid)
        send(dict(remove, workspaceId=project["workspaceId"]), "foreign", 404)
        send(dict(remove, confirm=False), "cancel", 400)
        send(remove, "viewer", 403, self.member)
        self.membership(project, "member", "gitWrite", 2, "writer")
        self.assertEqual(registered(self.member), {"items": []})
        self.request(self.address, f"workspaces/{wid}/tree", 404, self.member)
        send(remove, "non-owner", 404, self.member)
        for path in ("new", "ignored", "file"):
            target = tree / path
            target.write_bytes(b"preserve")
            send(remove, "dirty-" + path, 409)
            self.assertEqual(target.read_bytes(), b"preserve")
            self.assertIn(os.fsencode(tree), git("worktree", "list", "--porcelain"))
            if path == "file":
                target.write_bytes(b"committed\n")
            else:
                target.unlink()
        displaced = self.parent / "saved"
        tree.rename(displaced)
        tree.mkdir()
        (tree / "sentinel").write_bytes(b"other")
        send(remove, "replacement", 409)
        self.assertEqual((tree / "sentinel").read_bytes(), b"other")
        (tree / "sentinel").unlink()
        tree.rmdir()
        displaced.rename(tree)
        self.assertEqual(send(remove, "remove"), result)
        self.assertEqual(send(remove, "remove"), result)
        self.assertFalse(tree.exists())
        self.request(self.address, f"workspaces/{wid}/git/status", 404, self.admin)
        self.assertNotIn(os.fsencode(tree), git("worktree", "list", "--porcelain"))
        self.assertIn(os.fsencode(foreign), git("worktree", "list", "--porcelain"))
        self.assertEqual((foreign / "sentinel").read_bytes(), b"foreign")
        self.assertEqual((repo / "file").read_bytes(), b"unrelated\n")
        self.assertEqual(send(create, "create"), result)
        self.assertFalse(tree.exists())
        self.assertEqual(registered(self.admin), {"items": []})
        member = send(create, "member", user=self.member)
        self.assertEqual(registered(self.member), {"items": [dict(member, branch="topic", expectedOid=oid)]})
        self.assertEqual(registered(self.admin), registered(self.member))
        member_remove = dict(remove, workspaceId=member["workspaceId"])
        self.membership(project, "member", "view", 3, "downgrade")
        send(create, "member", 403, self.member)
        self.request(self.address, route, 403, self.member)
        send(member_remove, "revoked", 403, self.member)
        self.assertEqual(send(member_remove, "owner"), member)
        other = send(create, "again")["workspaceId"]
        with closing(sqlite3.connect(self.db)) as db:
            db.execute("PRAGMA foreign_keys=ON")
            db.execute("""INSERT INTO sessions(session_id,owner_id,workspace_id,title,profile_id,
                       profile_revision,model,created_at,create_key)
                       VALUES(lower(hex(randomblob(16))),'first',?,'busy','mock',1,'deterministic',0,randomblob(32))""",
                       (other,))
            db.commit()
            self.assertEqual(db.execute("PRAGMA foreign_key_check").fetchall(), [])
            self.assertEqual(db.execute("SELECT count(*) FROM worktree_attempts").fetchone()[0], 5)
            self.assertEqual(db.execute("SELECT count(*) FROM worktree_results").fetchone()[0], 5)
        send(dict(remove, workspaceId=other), "active", 409)
        self.assertIn(os.fsencode(self.parent / ("yiwo-" + other)), git("worktree", "list", "--porcelain"))

    def test_git_status_and_diff(self):
        from urllib.parse import urlencode

        root = self.parent / "repo"
        root.mkdir()
        env = {k: v for k, v in os.environ.items() if not k.startswith("GIT_")}
        env.update(GIT_CONFIG_NOSYSTEM="1", GIT_CONFIG_GLOBAL=os.devnull)

        def git(*args):
            return subprocess.run(["git", *args], cwd=root, env=env, check=True, timeout=5,
                                  capture_output=True).stdout

        git("init", "--quiet", "--template=", "--initial-branch=main")
        odd = "-[one] +#文.txt"
        (root / odd).write_bytes(b"base line\n")
        (root / "rename me").write_bytes(b"original\n")
        (root / "binary").write_bytes(b"a\x00b")
        git("add", ".")
        git("-c", "user.name=Fixture", "-c", "user.email=test@example.invalid",
            "commit", "--quiet", "-m", "Fixture")
        (root / odd).write_bytes(b"staged line\n")
        (root / "rename me").rename(root / "new name")
        git("add", "-A")
        (root / odd).write_bytes(b"working line\n")
        (root / "binary").write_bytes(b"x\x00y")
        (root / "untracked").write_bytes(b"new file\n")
        project = self.register("repo", "repo")
        self.membership(project, "member", "view", 1, "grant")
        base = f"workspaces/{project['workspaceId']}/git/"

        def source():
            return {f: f.read_bytes() for f in root.rglob("*") if f.is_file()}

        def get(route, status=200, **query):
            path = base + route + ("?" + urlencode(query) if query else "")
            return self.request(self.address, path, status, self.member)[0]

        # No host-side helper should be required to display a read-only diff.
        git("config", "diff.external", "missing-fixture-program")
        git("config", "core.fsmonitor", "missing-fixture-program")
        original = source()
        status = get("status")
        self.assertEqual(status["branch"], "main")
        self.assertEqual(status["head"].encode(), git("rev-parse", "HEAD").strip())
        staged = {item["path"]: item for item in status["staged"]}
        self.assertEqual(set(staged), {odd, "new name"})
        self.assertEqual(staged["new name"]["originalPath"], "rename me")
        self.assertEqual({item["path"] for item in status["changes"]}, {odd, "binary", "untracked"})
        self.assertEqual(get("status"), status)
        first = get("diff", path=odd, scope="staged")
        self.assertIn("+staged line", first["patch"])
        self.assertNotIn("working line", first["patch"])
        second = get("diff", path=odd, scope="worktree")
        self.assertIn("-staged line", second["patch"])
        self.assertIn("+working line", second["patch"])
        self.assertIn("rename from", get("diff", path="new name", scope="staged")["patch"])
        binary = get("diff", path="binary", scope="worktree")
        self.assertTrue(binary["binary"])
        self.assertNotIn("patch", binary)
        self.assertIn("+new file", get("diff", path="untracked", scope="worktree")["patch"])
        get("diff", 400, path="../outside", scope="worktree")
        get("diff", 400, path="binary", scope="other")
        get("diff", 400, path=".", scope="staged")
        self.assertEqual(source(), original)
        self.membership(project, "member", None, 2, "remove")
        get("status", 404)
        get("diff", 404, path=odd, scope="staged")
        plain = self.parent / "plain"
        plain.mkdir()
        other = self.register("plain", "plain")
        self.request(self.address, f"workspaces/{other['workspaceId']}/git/status", 422, self.admin)
        self.assertEqual(list(plain.iterdir()), [])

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
        self.assertEqual(ws["items"], [{"id": project["workspaceId"], "default": True, "root": "plain",
                                        "gitWrite": True, "execute": True, "writableOverlap": False, "busy": False}])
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

    def test_workspace_search(self):
        from urllib.parse import urlencode

        root = self.parent / "search"
        nested = root / "子目录"
        nested.mkdir(parents=True)
        (root / ".hidden").mkdir()
        files = [".hidden/a", ".name", "a + b", "子目录/测试", "子目录/隐藏"]
        needle = "测 试+&"
        data = ("词" + needle + "\n" + needle).encode()
        for name in files:
            (root / name).write_bytes(data)
        (root / "binary").write_bytes(data + b"\0")
        (root / "large").write_bytes(data + b"x" * 262144)
        (root / "absent").write_text("other", encoding="utf-8")
        deep = root.joinpath(*["sub"] * 9)
        deep.mkdir(parents=True)
        (deep / "unseen").write_bytes(data)
        external = self.parent / "outside"
        external.mkdir()
        (external / "unseen").write_bytes(data)
        if os.name == "posix":
            (root / "alias").symlink_to(external)
            (root / "link").hardlink_to(external / "unseen")
        project = self.register("search", "search")
        base = f"workspaces/{project['workspaceId']}/search"

        def find(status=200, **params):
            query = urlencode({"q": needle, **params})
            return self.request(self.address, base + "?" + query, status, self.member)[0]

        find(404)
        self.membership(project, "member", "view", 1, "grant")
        expected = [dict(path=name, offset=3) for name in files]
        self.assertEqual(find(), dict(items=expected, nextCursor=None))
        self.assertEqual(find(path="子目录"), dict(items=expected[-2:], nextCursor=None))
        self.assertEqual(find(q="目录/测", mode="path")["items"], [dict(path="子目录/测试", offset=0)])
        self.assertEqual(find(q="目录", mode="name")["items"], [])
        self.assertEqual(find(q="测试", mode="name")["items"], [dict(path="子目录/测试", offset=0)])
        self.assertEqual(find(q="binary", mode="name")["items"], [dict(path="binary", offset=0)])
        find(400, mode="unknown")
        self.assertEqual(find(path="子目录", limit=1)["items"], expected[-2:-1])
        first = find(limit=2)
        self.assertEqual(first["items"], expected[:2])
        second = find(limit=2, cursor=first["nextCursor"])
        self.assertEqual(second["items"], expected[2:4])
        self.assertEqual(find(limit=2, cursor=second["nextCursor"]), dict(items=expected[4:], nextCursor=None))
        for values in (dict(path="../outside"), dict(limit=0), dict(limit=101),
                       dict(cursor="!"), dict(offset=0), dict(q="x" * 257), dict(q="")):
            find(400, **values)
        if os.name == "posix":
            find(400, path="alias")
        self.membership(project, "member", None, 2, "revoke")
        find(404, cursor=first["nextCursor"])

    @unittest.skipUnless(sys.platform == "linux", "Needs Linux long-path support")
    def test_workspace_search_long_cursor(self):
        from urllib.parse import urlencode

        root = self.parent / "long"
        nested = "/".join(["界" * 80] * 16)
        folder = root / nested
        folder.mkdir(parents=True)
        for name in ("a", "b"):
            (folder / name).write_bytes(b"hit")
        project = self.register("long", "long")
        route = f"workspaces/{project['workspaceId']}/search?"
        args = dict(path=nested, q="hit", limit=1)
        first = self.request(self.address, route + urlencode(args), 200, self.admin)[0]
        self.assertEqual(first["items"], [dict(path=nested + "/a", offset=0)])
        args["cursor"] = first["nextCursor"]
        self.assertLess(len(args["cursor"]), 4)
        last = self.request(self.address, route + urlencode(args), 200, self.admin)[0]
        self.assertEqual(last, dict(items=[dict(path=nested + "/b", offset=0)], nextCursor=None))

    def test_workspace_search_budget(self):
        root = self.parent / "budget"
        root.mkdir()
        (root / "first").write_bytes(b"hit")
        for i in range(256):
            (root / f"part-{i}").write_bytes(b"x" * 262144)
        project = self.register("budget", "budget")
        path = f"workspaces/{project['workspaceId']}/search?q=hit"
        denied, _ = self.request(self.address, path, 400, self.admin)
        self.assertNotIn("items", denied)
        (root / "part-0").unlink()
        result, _ = self.request(self.address, path, 200, self.admin)
        self.assertEqual(result, dict(items=[dict(path="first", offset=0)], nextCursor=None))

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


@unittest.skipUnless(os.name == "posix", "requires a synthetic POSIX executable")
class NativeReplayTests(unittest.TestCase):
    """Exercise the service and its durable state with a scripted stdio receiver."""

    request = ProjectTests.request
    instance = ProjectTests.instance
    login = ProjectTests.login
    register = ProjectTests.register
    membership = ProjectTests.membership
    run_mock = True  # Keep the ordinary service defaults.

    def setUp(self):
        tmp = tempfile.TemporaryDirectory(dir=os.environ["TMP"])
        self.addCleanup(tmp.cleanup)
        self.root = Path(tmp.name).resolve()
        self.parent = self.root / "allowed"
        (self.parent / "repo").mkdir(parents=True)
        peer = Path(__file__).resolve().with_name(self.provider + "_replay.py")
        binary = self.root / self.provider
        argv = shlex.join([sys.executable, "-I", "-B", str(peer), str(self.root)])
        binary.write_text('#!/bin/sh\nexec ' + argv + ' "$@"\n')
        binary.chmod(0o700)
        self.service_settings = {"PATH": str(self.root), self.home_variable: str(self.root / "home")}
        if self.provider == "acp":
            self.service_settings.update(YIWOCODE_ACP_PROGRAM=str(binary), YIWOCODE_ACP_PEER="fixture@0.9",
                                         YIWOCODE_ACP_MODEL=self.model)
        if self.provider == "rpi":
            self.service_settings["YIWOCODE_RPI_HISTORY_ACCOUNT"] = "test-owner"
        self.address, self.db = self.instance("--project-root", self.parent)
        self.admin = self.login(self.address, "admin")
        self.member = self.login(self.address, "member")
        self.project = self.register("repo", "register")
        self.membership(self.project, "member", "execute", 1, "grant")
        self.selection = dict(workspaceId=self.project["workspaceId"], profileId=self.provider,
                              profileRevision=1, model=self.model, effort="low", title="Private")

    def create_session(self):
        headers = {**self.member, "Idempotency-Key": "create"}
        session = self.request(self.address, "sessions", 201, headers, self.selection)[0]
        self.sid = session["id"]
        self.path = "sessions/" + self.sid
        self.assertEqual(self.request(self.address, "sessions", 201, headers, self.selection)[0], session)

    def create_managed_session(self):
        source = self.parent / "repo"

        def git(*args):
            return subprocess.run(["git", *args], cwd=source, check=True, timeout=8,
                                  capture_output=True).stdout.strip().decode()

        git("init", "-q", "--template=", "--initial-branch=main")
        (source / "file").write_text("initial")
        git("add", "file")
        git("-c", "user.name=Fixture", "-c", "user.email=test@example.invalid", "commit", "-qm", "base")
        git("branch", "test")
        self.membership(self.project, "member", "executeAndGitWrite", 2, "upgrade")
        base = "projects/" + self.project["id"]
        plan = dict(action="create", branch="test", expectedOid=git("rev-parse", "HEAD"), confirm=True)
        ws = self.request(self.address, base + "/worktrees", 200,
                          {**self.member, "Idempotency-Key": "tree"}, plan)[0]["workspaceId"]
        tree = self.parent / ("yiwo-" + ws)
        (self.root / "expected-workspace").write_text(tree.name)
        self.selection["workspaceId"] = ws
        self.create_session()
        return tree, ws

    def received(self):
        return (self.root / "received").read_text().splitlines()

    def snapshot(self):
        return self.request(self.address, self.path + "/snapshot", 200, self.member)[0]

    def wait_for(self, state):
        deadline = time.monotonic() + 6
        while True:
            snap = self.snapshot()
            current = (snap["activeTurn"] or {}).get("state")
            if current == state:
                return snap
            self.assertLess(time.monotonic(), deadline, (state, current, self.received()))
            time.sleep(.03)

    def enqueue(self, text):
        self.submit(self.command("later", "queue.add", bindingId=self.snapshot()["binding"]["bindingId"],
                                 content=[dict(type="text", text=text)]))

    def assert_blocked_without_attempt(self, count):
        deadline = time.monotonic() + 6
        while True:
            queue = self.snapshot()["queue"]
            if queue and queue[0]["state"] == "blocked":
                break
            self.assertLess(time.monotonic(), deadline, self.received())
            time.sleep(.03)
        with closing(sqlite3.connect(self.db)) as db:
            self.assertEqual(db.execute("SELECT count(*) FROM dispatch_attempts").fetchone(), (count,))
        self.assertNotIn("later", self.received())
        self.assertNotIn("start later", self.received())

    def wait_received(self, event):
        deadline = time.monotonic() + 6
        while event not in self.received():
            self.assertLess(time.monotonic(), deadline, (event, self.received()))
            time.sleep(.02)

    def command(self, key, kind="turn.start", **payload):
        return dict(version=1, kind="command", sessionId=self.sid, id=key, type=kind,
                    expectedRevision=self.snapshot()["revision"],
                    payload=payload or dict(content=[dict(type="text", text=key)]))

    def submit(self, command, status=202):
        return self.request(self.address, self.path + "/commands", status, self.member, command)[0]

    def receipt(self, key):
        return self.request(self.address, self.path + "/commands/" + key, 200, self.member)[0]


class AcpRestoreTests(NativeReplayTests):
    provider = "acp"
    home_variable = "HOME"
    model = "local/model"

    def setUp(self):
        super().setUp()
        path = "projects/" + self.project["id"] + "/native?provider=acp"
        profile = self.request(self.address, path, 200, self.member)[0]
        self.assertEqual(profile["version"], "fixture@1")
        self.selection.update(profileRevision=profile["profileRevision"], effort="default")
        self.create_session()
        self.submit(self.command("first"))
        state = self.wait_for(None)
        self.binding = state["binding"]["bindingId"]
        self.base = state["revision"]
        self.change("archive", self.base, "park")
        self.archived = self.snapshot()

    def change(self, action, revision, key, status=200):
        headers = {**self.member, "If-Match": f'"{revision}"', "Idempotency-Key": key}
        return self.request(self.address, self.path + "/state", status, headers,
                            dict(action=action), method="PUT")[0]

    def reopen(self, key, status=200):
        return self.change("reopen", self.archived["revision"], key, status)

    def test_acp_capabilities_follow_only_the_resident_connection(self):
        def capabilities():
            return self.request(self.address, self.path + "/capabilities", 200, self.member)[0]

        self.reopen("resume-original")
        before = self.received()
        first = capabilities()
        self.assertEqual(first["status"], "ready")
        self.assertEqual(first["capabilityCatalog"]["mode"], "acp")
        self.assertEqual(capabilities()["generation"], first["generation"])
        self.assertEqual(self.received(), before)

        self.change("archive", self.snapshot()["revision"], "park-again")
        self.archived = self.snapshot()
        self.reopen("resume-again")
        self.assertEqual(self.received(), before + ["initialize", "session/load"])
        second = capabilities()
        self.assertEqual(second["status"], "ready")
        self.assertNotEqual(first["generation"], second["generation"])
        with (self.root / "acp").open("a") as launcher:
            launcher.write("# changed profile\n")
        self.assertEqual(capabilities()["status"], "unavailable")
        self.assertEqual(self.received(), before + ["initialize", "session/load"])
        with closing(sqlite3.connect(self.db)) as db:
            self.assertEqual(db.execute("SELECT count(*) FROM dispatch_attempts").fetchone(), (1,))

    def test_model_change_blocks_queued_text(self):
        self.reopen("restore")
        hold = self.root / "hold-prompt"
        hold.touch()
        self.submit(self.command("second"))
        self.wait_received("second")
        self.wait_for("running")
        self.enqueue("later")
        (self.root / "new-selection").write_text("different")
        hold.unlink()
        self.assert_blocked_without_attempt(2)

    def test_idle_model_change_invalidates_capabilities(self):
        self.reopen("restore")
        (self.root / "new-selection").write_text("different")
        (self.root / "idle-update").touch()
        self.submit(self.command("second"))
        self.wait_received("selection-update")
        self.wait_for(None)
        before = self.received()
        catalog = self.request(self.address, self.path + "/capabilities", 200, self.member)[0]
        self.assertEqual(catalog["status"], "unavailable")
        self.assertEqual(self.received(), before)
        self.assertEqual(before.count("session/prompt"), 2)

    def test_unchanged_model_allows_another_prompt(self):
        self.reopen("restore")
        (self.root / "new-selection").write_text(self.model)
        for text in ("second", "third"):
            self.submit(self.command(text))
            self.wait_received(text)
            self.wait_for(None)
            self.assertEqual(self.received().count(text), 1)

    def test_changed_launcher_blocks_queued_text(self):
        self.reopen("restore")
        hold = self.root / "hold-prompt"
        hold.touch()
        self.submit(self.command("second"))
        self.wait_received("second")
        self.wait_for("running")
        self.enqueue("later")
        with (self.root / "acp").open("a") as launcher:
            launcher.write("# updated launcher\n")
        hold.unlink()
        self.assert_blocked_without_attempt(2)

    def test_exact_replay_is_required_before_reopening(self):
        for fault in ("disabled", "changed", "partial", "duplicate"):
            marker = self.root / fault
            marker.touch()
            self.reopen(fault, 422)
            marker.unlink()
            self.assertEqual(self.snapshot(), self.archived)
        self.assertEqual(self.received().count("session/load"), 3)
        self.assertEqual(self.reopen("return"), self.reopen("return"))
        self.change("archive", self.base, "park")
        self.assertEqual(self.received().count("session/load"), 4)
        self.assertEqual(self.snapshot()["binding"]["bindingId"], self.binding)
        self.submit(self.command("second"))
        self.wait_for(None)
        self.assertEqual(self.received().count("session/new"), 1)
        self.assertEqual(self.received().count("session/prompt"), 2)
        self.assertEqual(self.received().count("first"), 1)
        self.assertEqual(self.received().count("second"), 1)

    def test_excess_history_is_unsupported_before_load(self):
        self.reopen("normal")
        self.submit(self.command("large"))
        state = self.wait_for(None)
        self.change("archive", state["revision"], "park2")
        self.archived = self.snapshot()
        self.reopen("too-large", 422)
        self.assertEqual(self.archived, self.snapshot())
        self.assertEqual(self.received().count("session/load"), 1)

    def test_lease_and_revocation_fence_reload(self):
        from concurrent.futures import ThreadPoolExecutor

        with closing(sqlite3.connect(self.db)) as db:
            with db:
                db.execute("UPDATE native_leases SET binding_id=?,holder=randomblob(16) WHERE namespace='acp-native'",
                           (self.binding,))
            self.reopen("held", 409)
            self.assertNotIn("session/load", self.received())
            with db:
                db.execute("UPDATE native_leases SET binding_id=NULL,holder=NULL WHERE namespace='acp-native'")
        marker = self.root / "pause"
        marker.touch()
        with ThreadPoolExecutor(1) as pool:
            pending = pool.submit(self.reopen, "race", (403, 404, 409))
            try:
                self.wait_received("session/load")
                self.reopen("second", 409)
                self.membership(self.project, "member", None, 2, "remove")
                self.assertFalse(pending.done())
            finally:
                marker.unlink()
            pending.result()
        self.assertEqual(self.received().count("session/load"), 1)
        self.assertEqual(self.received().count("session/prompt"), 1)
        with closing(sqlite3.connect(self.db)) as db:
            self.assertEqual(db.execute("SELECT count(*) FROM archived_sessions").fetchone()[0], 1)


class CodexVersionTests(NativeReplayTests):
    provider = "codex"
    home_variable = "CODEX_HOME"
    model = "sample"

    def test_version_is_display_only_across_discovery_creation_and_resume(self):
        native = "projects/" + self.project["id"] + "/native"
        version = self.root / "version"
        for label, display in [("0.1.0", "0.1.0"), ("9.0.0-dev", "9.0.0-dev"),
                               ("custom", None), ("", None)]:
            version.write_text(label)
            probe = self.request(self.address, native, 200, self.member)[0]
            self.assertEqual(probe["version"], display)
            self.assertEqual(probe["status"], "ready")

        version.write_text("0.1.0")
        (self.root / "change-after-probe").touch()
        self.create_session()
        self.assertEqual(self.received(), ["thread/start"])
        self.address = self.restart()
        (self.root / "wrong-live").touch()
        self.submit(self.command("explicit"))
        self.wait_for("waiting_approval")
        self.assertEqual(self.received(), ["thread/start", "thread/resume", "start explicit"])


class ManagedCodexReplayTests(NativeReplayTests):
    provider = "codex"
    home_variable = "CODEX_HOME"
    model = "sample"

    def test_git_downgrade_invalidates_approval_queue_and_share(self):
        self.create_managed_session()
        self.request(self.address, self.path + "/members/first", 200,
                     {**self.member, "If-Match": '"1"', "Idempotency-Key": "share"},
                     dict(scope="view", approve=False), method="PUT")
        self.request(self.address, self.path + "/snapshot", 200, self.admin)
        hold = self.root / "hold-stop"
        hold.touch()
        self.submit(self.command("running"))
        pending = self.wait_for("waiting_approval")
        self.submit(self.command("later", "queue.add", bindingId=pending["binding"]["bindingId"],
                                 content=[dict(type="text", text="later")]))
        approval, = pending["approvals"]
        answer = self.command("answer", "approval.respond", approvalId=approval["approvalId"], decision="allow")
        self.membership(self.project, "member", "execute", 3, "downgrade")
        self.submit(answer, 403)
        self.request(self.address, self.path + "/snapshot", 404, self.admin)
        self.wait_received("interrupt running")
        self.membership(self.project, "member", "executeAndGitWrite", 4, "restore")
        self.request(self.address, self.path + "/snapshot", 404, self.admin)
        hold.unlink()
        self.wait_for(None)
        deadline = time.monotonic() + 6
        while self.receipt("later")["state"] != "cancelled":
            self.assertLess(time.monotonic(), deadline, self.received())
            time.sleep(.03)
        self.assertEqual(self.received(), ["thread/start", "start running", "interrupt running"])


class CodexReplayTests(NativeReplayTests):
    provider = "codex"
    home_variable = "CODEX_HOME"
    model = "sample"

    def setUp(self):
        super().setUp()
        self.create_session()
        self.assertEqual(self.received(), ["thread/start"])

    def deny(self, key):
        approval, = self.wait_for("waiting_approval")["approvals"]
        self.submit(self.command(key, "approval.respond", approvalId=approval["approvalId"], decision="deny"))
        self.wait_for(None)

    def test_literal_direct(self):
        self.submit(self.command("literal", content=[dict(type="text", text="//compact")]))
        self.deny("deny")
        self.assertIn("start /compact", self.received())

    def test_literal_composed(self):
        self.submit(self.command("literal", content=[dict(type="text", text="//compact")],
                                 overrides=dict(reasoning="low")))
        self.deny("deny")
        self.assertIn("start /compact", self.received())

    def test_literal_queued(self):
        self.submit(self.command("first"))
        self.wait_for("waiting_approval")
        self.enqueue("//compact")
        self.deny("deny")
        self.wait_received("start /compact")
        self.deny("deny2")

    def stale_queue(self, marker):
        self.submit(self.command("first"))
        self.wait_for("waiting_approval")
        self.enqueue("later")
        (self.root / marker).touch()
        self.deny("deny")
        self.assert_blocked_without_attempt(1)

    def test_changed_login_blocks_queued_text(self):
        self.stale_queue("unsupported")

    def test_changed_effort_blocks_queued_text(self):
        self.stale_queue("missing-effort")

    def test_changed_model_blocks_queued_text(self):
        self.stale_queue("missing-model")

    def test_read_only_and_revoked_before_dispatch(self):
        def draft_reset():
            return self.snapshot().get("draftReset")

        self.assertIsNone(draft_reset())
        blocked = self.command("blocked")
        self.membership(self.project, "member", "view", 2, "view")
        self.request(self.address, "sessions", 403, {**self.member, "Idempotency-Key": "deny"}, self.selection)
        self.submit(blocked, 403)
        self.request(self.address, self.path + "/snapshot", 403, self.member)
        self.membership(self.project, "member", "execute", 3, "restore")
        self.assertEqual(draft_reset(), 3)
        # After restart the next dispatch must resume the thread. Hold its
        # response until the original execution grant has been revoked.
        self.address = self.restart()
        hold = self.root / "hold-resume"
        hold.touch()
        self.submit(self.command("queued"))
        self.wait_received("thread/resume")
        self.membership(self.project, "member", None, 4, "revoke")
        self.request(self.address, self.path + "/snapshot", 404, self.member)
        self.membership(self.project, "member", "execute", 5, "regrant")
        self.assertEqual(draft_reset(), 5)
        self.membership(self.project, "member", "executeAndGitWrite", 6, "widen")
        self.assertEqual(draft_reset(), 5)
        hold.unlink()
        self.wait_for(None)
        self.assertEqual(self.receipt("queued")["state"], "cancelled")
        self.assertEqual(self.received(), ["thread/start", "thread/resume"])
        with closing(sqlite3.connect(self.db)) as db:
            self.assertEqual(db.execute("SELECT count(*) FROM dispatch_attempts").fetchone(), (0,))
        # Renewed access only permits new work. It cannot revive the old prompt.
        fresh = self.submit(self.command("fresh"))
        self.wait_for("waiting_approval")
        self.submit(self.command("stop", "turn.interrupt", turnId=fresh["turnId"]))
        self.wait_for(None)
        self.assertEqual(self.receipt("stop")["state"], "interrupted")
        self.assertEqual(self.received(), ["thread/start", "thread/resume", "thread/resume",
                                           "start fresh", "interrupt fresh"])

    def test_revoked_during_work(self):
        hold = self.root / "hold-stop"
        hold.touch()
        self.submit(self.command("running"))
        approval, = self.wait_for("waiting_approval")["approvals"]
        answer = self.command("answer", "approval.respond", approvalId=approval["approvalId"], decision="allow")
        self.membership(self.project, "member", "view", 2, "downgrade")
        self.submit(answer, 403)
        self.wait_received("interrupt running")
        self.membership(self.project, "member", "execute", 3, "regain")
        self.assertFalse(self.wait_for("cancelling")["approvals"])
        hold.unlink()
        self.wait_for(None)
        self.submit(dict(answer, expectedRevision=self.snapshot()["revision"]), 409)
        events = self.request(self.address, self.path + "/events?epoch=initial&afterSeq=0", 200, self.member)[0]
        self.assertEqual(events["items"][-1]["type"], "turn.interrupted")
        self.assertEqual(self.received(), ["thread/start", "start running", "interrupt running"])

    def test_stale_decision_and_late_interrupt(self):
        first = self.submit(self.command("first"))
        approval, = self.wait_for("waiting_approval")["approvals"]
        allow = self.command("allow", "approval.respond", approvalId=approval["approvalId"], decision="allow")
        ack = self.submit(allow)
        self.wait_for(None)
        self.assertEqual(self.submit(allow), ack)
        self.submit(self.command("later"))
        later, = self.wait_for("waiting_approval")["approvals"]
        self.assertNotEqual(later["approvalId"], approval["approvalId"])
        # Use a current revision so the server must check each target too.
        self.submit(self.command("stale", "approval.respond", **allow["payload"]), 409)
        self.submit(self.command("late", "turn.interrupt", turnId=first["turnId"]), 409)
        self.assertEqual(self.snapshot()["approvals"], [later])
        self.submit(self.command("deny", "approval.respond", approvalId=later["approvalId"], decision="deny"))
        self.wait_for(None)
        self.assertEqual(self.receipt("deny")["state"], "completed")
        self.assertEqual(self.received(), ["thread/start", "start first", "accept first",
                                           "thread/resume", "start later", "decline later"])

    def complete_follow_up(self):
        self.submit(self.command("fresh"))
        approval, = self.wait_for("waiting_approval")["approvals"]
        self.submit(self.command("deny", "approval.respond", approvalId=approval["approvalId"], decision="deny"))
        self.wait_for(None)
        self.assertEqual(self.receipt("fresh")["state"], "completed")
        self.assertEqual(self.received()[-2:], ["start fresh", "decline fresh"])

    def test_native_terminal_with_pending_approval(self):
        for state in ("failed", "interrupted"):
            key = "native-" + state
            hold = self.root / "hold-terminal"
            hold.touch()
            self.submit(self.command(key))
            approval, = self.wait_for("waiting_approval")["approvals"]
            hold.unlink()
            snapshot = self.wait_for(None)
            self.assertEqual(self.receipt(key)["state"], "cancelled" if state == "interrupted" else state)
            self.assertFalse(snapshot.get("approvals"))
            with closing(sqlite3.connect(self.db)) as db:
                row = db.execute("SELECT state FROM interaction_requests WHERE request_id=?",
                                 (approval["approvalId"],)).fetchone()
                self.assertEqual(row, ("cancelled",))

    def test_withdrawal_during_stop(self):
        result = self.submit(self.command("race"))
        self.wait_received("start race")
        self.wait_for("running")
        self.submit(self.command("stop", "turn.interrupt", turnId=result["turnId"]))
        self.wait_for(None)
        self.assertEqual(self.receipt("stop")["state"], "interrupted")
        self.assertEqual(self.received(), ["thread/start", "start race", "interrupt race"])
        self.complete_follow_up()

    def test_blank_prompt_does_not_claim_a_turn(self):
        before = self.snapshot()
        content = [dict(type="text", text=text) for text in ("   ", "\t\u3000")]
        self.submit(self.command("blank", content=content), 400)
        self.assertEqual(self.snapshot(), before)
        self.assertEqual(self.received(), ["thread/start"])
        self.request(self.address, self.path + "/commands/blank", 404, self.member)
        self.complete_follow_up()

    def test_unsupported_login_recovery(self):
        native = "projects/" + self.project["id"] + "/native"
        marker = self.root / "unsupported"
        marker.touch()
        blocked = self.request(self.address, native, 200, self.member)[0]
        self.assertEqual(blocked["status"], "unsupportedLogin")
        self.assertEqual(blocked["models"], [])
        self.request(self.address, "sessions", 409, {**self.member, "Idempotency-Key": "bad"}, self.selection)
        self.assertEqual(self.received(), ["thread/start"])
        marker.unlink()
        self.assertEqual(self.request(self.address, native, 200, self.member)[0]["status"], "ready")
        self.complete_follow_up()

    def test_message_separators_cannot_stop_the_service(self):
        # Both individual messages fit, but the combined item includes a paragraph break.
        other = self.request(self.address, "sessions", 201, {**self.member, "Idempotency-Key": "other"},
                             dict(workspaceId=self.selection["workspaceId"], profileId="mock"))[0]
        self.submit(self.command("boundary"))
        self.wait_for("unknown")
        self.assertEqual(self.received(), ["thread/start", "start boundary"])
        with closing(sqlite3.connect(self.db)) as db:
            size, = db.execute("SELECT length(CAST(body AS BLOB)) FROM items WHERE role='assistant'").fetchone()
            self.assertEqual(size, 32770)
        self.sid = other["id"]
        self.path = "sessions/" + self.sid
        self.submit(self.command("healthy"))
        self.wait_for(None)
        self.assertEqual(self.receipt("healthy")["state"], "completed")

    def test_lost_ack_and_unknown_on_restart(self):
        start = self.command("once")
        with closing(HTTPConnection(*self.address, timeout=8)) as conn:
            conn.request("POST", "/api/v1/" + self.path + "/commands", json.dumps(start),
                         {"Content-Type": "application/json", **self.member})
            pending = self.wait_for("waiting_approval")
            # Drop the connection without reading the acknowledgement.
        receipt = self.receipt("once")
        self.assertEqual(receipt["ack"]["turnId"], pending["activeTurn"]["turnId"])
        self.assertEqual(self.submit(start), receipt["ack"])
        # Lose the native confirmation too, after the peer received the grant.
        (self.root / "hold-resolution").touch()
        grant = self.command("grant", "approval.respond", decision="allow",
                             approvalId=pending["approvals"][0]["approvalId"])
        grant_ack = self.submit(grant)
        self.wait_received("accept once")
        for _ in range(2):
            self.address = self.restart()
            snap = self.snapshot()
            self.assertEqual(snap["activeTurn"]["state"], "unknown")
            self.assertEqual(snap["activeTurn"]["turnId"], receipt["ack"]["turnId"])
            self.assertFalse(snap["approvals"])
            self.assertEqual(self.receipt("once")["state"], "unknown")
            self.assertEqual(self.receipt("grant")["state"], "unknown")
            self.assertEqual(self.submit(start), receipt["ack"])
            self.assertEqual(self.submit(grant), grant_ack)
            self.assertEqual(self.submit(self.command("next"), 409)["code"], "SESSION_BUSY")
            self.submit(self.command("obsolete", "approval.respond", **grant["payload"]), 409)
        self.assertEqual(self.received(), ["thread/start", "start once", "accept once"])
        with closing(sqlite3.connect(self.db)) as db:
            self.assertEqual(db.execute("SELECT count(*) FROM dispatch_attempts").fetchone(), (1,))
            self.assertEqual(db.execute("SELECT count(*) FROM events WHERE kind='dispatch.unknown'").fetchone(), (1,))


class RpiReplayTests(NativeReplayTests):
    provider = "rpi"
    home_variable = "RPI_CODING_AGENT_DIR"
    model = "local/sample"

    def check_attempts(self, count):
        with closing(sqlite3.connect(self.db)) as db:
            self.assertEqual(db.execute("SELECT count(*) FROM dispatch_attempts").fetchone(), (count,))
            self.assertEqual(db.execute("SELECT count(*) FROM native_leases WHERE holder IS NOT NULL").fetchone(),
                             (0,))

    def finish(self, key, state="completed"):
        command = self.command(key)
        ack = self.submit(command)
        snap = self.wait_for(None)
        self.assertEqual(self.receipt(key)["state"], state)
        self.assertEqual(self.submit(command), ack)
        return snap

    def test_managed_session_git_commit(self):
        tree, ws = self.create_managed_session()
        source = self.parent / "repo"

        def git(root, *args):
            return subprocess.run(["git", *args], cwd=root, check=True, timeout=8,
                                  capture_output=True).stdout.strip().decode()

        git(source, "config", "user.name", "Local author")
        git(source, "config", "user.email", "test@example.invalid")
        parent = git(source, "rev-parse", "HEAD")
        (source / "file").write_text("primary index\n")
        git(source, "add", "file")
        (source / "file").write_text("primary worktree\n")
        primary = (source / ".git/index").read_bytes()
        (tree / "file").write_text("linked worktree\n")
        (tree / "notes.md").write_text("external\n")
        api = f"workspaces/{ws}/git/"

        def post(endpoint, key, data, status=200):
            return self.request(self.address, api + endpoint, status,
                                {**self.member, "Idempotency-Key": key}, data)[0]

        def preview(action, key, status=200, **args):
            state = self.request(self.address, api + "status", 200, self.member)[0]
            self.assertEqual(state["branch"], "test")
            plan = dict(action=action, revision=state["revision"], **args)
            review = post("preview", "preview-" + key, plan, status)
            if status == 200:
                return dict(previewId=review["previewId"], plan=plan)

        def write(action, key, **args):
            request = preview(action, key, **args)
            receipt = post("actions", key, request)
            self.assertEqual(receipt["state"], "completed")
            self.assertEqual(post("actions", key, request), receipt)
            return receipt

        check = f"projects/{self.project['id']}/workspaces/{ws}/git-write-check"
        self.request(self.address, check, 200, self.member)
        preview("branchSwitch", "switch", 422, branch="main")
        def patch(scope):
            path = f"diff?scope={scope}&path=notes.md"
            return self.request(self.address, api + path, 200, self.member)[0]["patch"]

        new_file = patch("worktree")
        write("stage", "new", paths=["notes.md"])
        self.assertEqual(patch("staged"), new_file)
        write("unstage", "remove-new", paths=["notes.md"])
        write("stage", "first", paths=["file"])
        self.assertEqual(git(tree, "show", ":file"), "linked worktree")
        write("unstage", "undo", paths=["file"])
        self.assertEqual(git(tree, "show", ":file"), "initial")
        write("stage", "second", paths=["file"])
        request = preview("commit", "stale", paths=["file"], message="Keep this")
        git(tree, "add", "notes.md")
        post("actions", "stale", request, 409)
        self.assertEqual(git(tree, "rev-parse", "HEAD"), parent)
        self.assertEqual(git(tree, "show", ":notes.md"), "external")
        git(tree, "reset", "-q", "HEAD", "--", "notes.md")
        (tree / "file").write_text("linked worktree\nlater\n")
        request = preview("commit", "revoked", paths=["file"], message="Keep this")
        self.membership(self.project, "member", "execute", 3, "drop")
        self.request(self.address, check, 404, self.member)
        post("actions", "revoked", request, 404)
        self.membership(self.project, "member", "executeAndGitWrite", 4, "restore")
        post("actions", "old", request, 409)
        receipt = write("commit", "final", paths=["file"], message="Keep this")
        self.assertEqual(git(tree, "rev-parse", "HEAD"), receipt["commitId"])
        self.assertEqual(git(tree, "rev-parse", "HEAD^"), parent)
        self.assertEqual(git(tree, "show", "HEAD:file"), "linked worktree")
        self.assertEqual(git(tree, "diff", "--cached", "--name-only"), "")
        self.assertEqual((tree / "file").read_text(), "linked worktree\nlater\n")
        self.assertEqual((tree / "notes.md").read_text(), "external\n")
        self.assertEqual(git(source, "rev-parse", "HEAD"), parent)
        self.assertEqual((source / ".git/index").read_bytes(), primary)
        self.assertEqual((source / "file").read_text(), "primary worktree\n")
        self.assertFalse(list((source / ".git").rglob("*.lock")))

    def test_managed_session_rechecks_checkout_and_grants(self):
        base = "projects/" + self.project["id"]
        tree, ws = self.create_managed_session()
        self.assertEqual(self.snapshot()["binding"]["root"], tree.name)
        self.assertTrue(self.request(self.address, base + "/workspaces", 200, self.member)[0]["items"][1]["busy"])
        command = self.command("retry")
        saved = tree.rename(self.parent / "moved")
        tree.mkdir()
        self.submit(command, 409)
        self.request(self.address, base + "/native?provider=rpi&workspaceId=" + ws, 409, self.member)
        self.check_attempts(0)
        tree.rmdir()
        saved.rename(tree)
        self.finish("retry")
        self.check_attempts(1)
        self.address = self.restart()
        hold = self.root / "hold-history"
        hold.touch()
        self.submit(self.command("pending"))
        self.wait_received("hold-history")
        self.membership(self.project, "member", "execute", 3, "downgrade")
        self.request(self.address, self.path + "/snapshot", 403, self.member)
        self.membership(self.project, "member", "executeAndGitWrite", 4, "restore")
        hold.unlink()
        self.wait_for(None)
        self.assertEqual(self.receipt("pending")["state"], "cancelled")
        self.assertNotIn("prompt pending", self.received())
        blocked = self.command("revoked")
        self.membership(self.project, "member", "execute", 5, "drop-git")
        self.submit(blocked, 404)
        self.request(self.address, self.path + "/snapshot", 403, self.member)
        self.request(self.address, f"workspaces/{ws}/git/status", 404, self.member)
        self.check_attempts(1)

    def test_rpi_missing_version_does_not_block_a_turn(self):
        (self.root / "no-version").touch()
        native = "projects/" + self.project["id"] + "/native?provider=rpi"
        catalog = self.request(self.address, native, 200, self.member)[0]
        self.assertIsNone(catalog["version"])
        self.assertEqual(catalog["status"], "ready")
        self.create_session()
        self.finish("first")
        self.assertIn("prompt first", self.received())

    def test_selection_refuses_missing_and_changed_model(self):
        native = "projects/" + self.project["id"] + "/native?provider=rpi"
        catalog = self.request(self.address, native, 200, self.member)[0]
        self.assertEqual((catalog["version"], catalog["status"]), ("0.1.11", "ready"))
        # This fixture has RPi but no Node in its isolated search path.
        self.assertIs(catalog["workspaceTools"], False)
        self.assertEqual(catalog["models"], [dict(id=self.model, inputs=["text"], efforts=["low"],
                                                  defaultEffort="low")])
        headers = {**self.member, "Idempotency-Key": "create"}
        missing = self.root / "missing-model"
        missing.touch()
        blocked = self.request(self.address, native, 200, self.member)[0]
        self.assertEqual((blocked["status"], blocked["models"]), ("missingModel", []))
        self.request(self.address, "sessions", 409, headers, self.selection)
        missing.unlink()
        changed = self.root / "changed-model"
        changed.touch()
        self.request(self.address, "sessions", 409, headers, self.selection)
        self.assertEqual(self.received(), ["probe"] * 4)
        changed.unlink()
        self.create_session()
        binding = self.snapshot()["binding"]
        self.assertEqual((binding["provider"], binding["model"], binding["effort"]), ("rpi", self.model, "low"))
        changed.touch()
        stale = self.command("stale")
        self.submit(stale, 422)
        self.request(self.address, self.path + "/commands/stale", 404, self.member)
        self.assertEqual(self.snapshot()["revision"], stale["expectedRevision"])
        self.check_attempts(0)
        changed.unlink()
        # A change after successful admission still fails before dispatch.
        changed = self.root / "changed-after-probe"
        changed.touch()
        self.finish("stale", "failed")
        events = self.request(self.address, self.path + "/events?epoch=initial&afterSeq=0", 200, self.member)[0]
        failed = events["items"][-1]
        self.assertEqual((failed["type"], failed["requestId"]), ("turn.failed", "stale"))
        self.assertIs(failed["payload"].get("notDispatched"), True)
        self.check_attempts(0)
        changed.unlink()
        self.finish("fresh")
        self.assertEqual(self.received(), ["probe"] * 5 + ["open", "probe", "probe", "empty",
                                                           "probe", "empty", "prompt fresh"])
        self.check_attempts(1)

    def test_native_error_does_not_claim_non_delivery(self):
        self.create_session()
        self.finish("native-error", "failed")
        events = self.request(self.address, self.path + "/events?epoch=initial&afterSeq=0", 200, self.member)[0]
        self.assertEqual(events["items"][-1]["type"], "turn.failed")
        self.assertNotIn("notDispatched", str(events))
        self.check_attempts(1)
        self.finish("explicit")
        self.check_attempts(2)

    def test_revocation_during_empty_resume(self):
        self.create_session()
        self.address = self.restart()
        hold = self.root / "hold-history"
        hold.touch()
        command = self.command("pending")
        ack = self.submit(command)
        self.wait_received("hold-history")
        self.membership(self.project, "member", "view", 2, "downgrade")
        self.request(self.address, self.path + "/snapshot", 403, self.member)
        self.membership(self.project, "member", "execute", 3, "restore")
        hold.unlink()
        self.wait_for(None)
        self.assertEqual(self.receipt("pending")["state"], "cancelled")
        self.assertEqual(self.submit(command), ack)
        self.check_attempts(0)
        self.finish("fresh")
        self.assertEqual(self.received(), ["probe", "open", "probe", "empty", "hold-history",
                                           "probe", "empty", "prompt fresh"])
        self.check_attempts(1)

    def test_interrupt_waits_for_late_abort_response(self):
        self.create_session()
        hold = self.root / "hold-ack"
        hold.touch()
        ack = self.submit(self.command("stream"))
        deadline = time.monotonic() + 6
        while not (items := self.wait_for("running")["openItems"]):
            self.assertLess(time.monotonic(), deadline)
            time.sleep(.02)
        self.assertEqual([(m["role"], m["text"]) for m in items], [("assistant", "reply")])
        stop = self.command("stop", "turn.interrupt", turnId=ack["turnId"])
        accepted = self.submit(stop)
        self.wait_received("hold-ack")
        self.assertEqual(self.snapshot()["activeTurn"]["state"], "cancelling")
        hold.unlink()
        snap = self.wait_for(None)
        start = self.receipt("stream")
        self.assertEqual((start["state"], start["attempt"]["state"]), ("cancelled", "cancelled"))
        self.assertEqual(self.receipt("stop")["state"], "interrupted")
        self.assertEqual(self.submit(stop), accepted)
        self.assertEqual([m["text"] for m in snap["recentItems"] if m["role"] == "assistant"], ["reply"])
        self.assertNotIn("hidden", str(snap))
        history, = (self.db.parent / ("rpi-" + self.sid)).glob("*.jsonl")
        original = history.read_text()
        self.assertIn('"reply"', original)
        history.write_text(original.replace('"reply"', '"changed"'))
        self.finish("diverged", "failed")
        self.check_attempts(1)
        history.write_text(original)
        self.finish("again")
        self.assertEqual(self.received(), ["probe", "open", "probe", "empty", "prompt stream", "abort",
                                           "hold-ack", "probe", "resume", "probe", "resume", "prompt again"])
        self.check_attempts(2)

    @unittest.skipUnless(os.name == "posix", "Host custody and writer contention use POSIX modes and flock")
    def transfer_receiver(self):
        script = Path(__file__).resolve().with_name("claude_transfer_replay.py")
        peer = self.root / "claude"
        argv = shlex.join([sys.executable, "-I", "-B", str(script), str(self.root)])
        peer.write_text('#!/bin/sh\nexec ' + argv + ' "$@"\n')
        peer.chmod(0o700)

    def test_claude_catalog_invalidation_is_bound_to_one_probe(self):
        self.transfer_receiver()
        path = "projects/" + self.project["id"] + "/native?provider=claude"
        for case, expected in (("valid", "ready"), ("wrong", "unavailable"), ("repeat", "unavailable")):
            (self.root / "invalidate").write_text(case)
            result = self.request(self.address, path, 200, self.member)[0]
            self.assertEqual(result["status"], expected, case)
            self.assertEqual(bool(result["models"]), case == "valid")
            self.assertFalse((self.root / "transfers").exists())

    def test_native_transfer_authority(self):
        from concurrent.futures import ThreadPoolExecutor

        self.create_session()
        self.finish("Pine388")
        self.transfer_receiver()
        draft = dict(targetProfileId="claude", targetModel="claude-sonnet-4-6", targetEffort="default",
                     mode="Empty", firstMessage="Reply only OK")
        headers = {**self.member, "If-Match": f'"{self.snapshot()["revision"]}"'}
        held = self.request(self.address, self.path + "/handoffs", 200, headers, draft)[0]
        command = self.command("wait", "handoff.confirm", previewId=held["previewId"])
        delay = self.root / "delay"
        delay.touch()
        with ThreadPoolExecutor(max_workers=1) as pool:
            result = pool.submit(self.submit, command, (403, 404))
            try:
                deadline = time.monotonic() + 5
                while not (self.root / "transfers").exists():
                    self.assertLess(time.monotonic(), deadline)
                    time.sleep(.02)
                self.membership(self.project, "member", "view", 2, "downgrade")
            finally:
                delay.unlink()
            with self.subTest("no acknowledgement after revocation"):
                self.assertNotIn("handoffAttemptId", result.result())
        with closing(sqlite3.connect(self.db)) as db:
            self.assertEqual(db.execute("SELECT state FROM handoff_outcomes").fetchall(), [("completed",)])
            self.assertEqual(db.execute("SELECT count(*) FROM current_responders").fetchone(), (0,))
            self.membership(self.project, "member", "execute", 3, "restore")
            self.assertEqual(db.execute("SELECT target_id,approve FROM current_responders").fetchall(),
                             [("member", 1)])
        self.assertEqual(self.submit(command), self.receipt("wait")["ack"])
        original = self.request(self.address, "sessions", 201, {**self.member, "Idempotency-Key": "create"},
                                self.selection)[0]
        self.assertEqual(original["profileId"], "claude")
        # The current binding supplies context. The original opening is still RPi.
        (self.parent / "repo" / "selected.txt").write_text("first\nsecond\n")
        review = self.path + "/inputs/review?path=selected.txt"
        current = self.request(self.address, review, 200, self.member)[0]["items"][0]
        self.assertEqual(current["text"], "first\nsecond\n")
        quoted = self.request(self.address, self.path + "/inputs/context", 200,
                              self.member, dict(paths=["selected.txt"]))[0]["items"][0]
        self.assertEqual(current["version"], quoted["version"])
        self.assertEqual(len((self.root / "transfers").read_text().splitlines()), 1)

    def test_claude_context_and_question_after_transfer(self):
        self.create_session()
        self.finish("source")
        self.transfer_receiver()
        draft = dict(targetProfileId="claude", targetModel="claude-sonnet-4-6", targetEffort="default",
                     mode="Empty", firstMessage="Receive context")
        headers = {**self.member, "If-Match": f'"{self.snapshot()["revision"]}"'}
        held = self.request(self.address, self.path + "/handoffs", 200, headers, draft)[0]
        self.submit(self.command("handoff", "handoff.confirm", previewId=held["previewId"]))
        (self.parent / "repo" / "selected.txt").write_text("first\nsecond\n")
        review = self.path + "/inputs/review?path=selected.txt"
        current = self.request(self.address, review, 200, self.member)[0]["items"][0]
        quote = dict(type="line_reference", path="selected.txt", startLine=2, endLine=2,
                     version=current["version"])
        self.submit(self.command("quote", content=[dict(type="text", text="explain"), quote]))
        self.wait_for(None)
        self.assertEqual(self.receipt("quote")["state"], "completed")
        self.finish("unsupported", "cancelled")
        self.assertFalse((self.root / "unexpected-answer").exists())
        with closing(sqlite3.connect(self.db)) as db:
            self.assertEqual(db.execute("SELECT count(*) FROM interaction_requests").fetchone(), (0,))
            self.assertEqual(db.execute("SELECT count(*) FROM events WHERE payload LIKE '%PRIVATE-FIXTURE%'").fetchone(), (0,))
            self.assertEqual(db.execute("SELECT count(*) FROM events WHERE kind='turn.cancelling' "
                                        "AND json_extract(payload,'$.unsupportedQuestion')=1").fetchone(), (1,))
        self.finish("resume")
        delivered = (self.root / "transfers").read_text()
        self.assertIn("lines 2-2 version", delivered)
        self.assertIn("second", delivered)
        self.assertNotIn("first\n", delivered)

    def test_native_inbox_scope(self):
        self.create_session()
        self.finish("First")
        def page(actor, suffix=""):
            return self.request(self.address, "notifications" + suffix, 200, actor)[0]

        first, = page(self.member)["items"]
        self.assertEqual((first["sessionId"], first["kind"], first["read"]), (self.sid, "success", False))
        self.assertEqual(page(self.admin)["items"], [])
        with closing(sqlite3.connect(self.db)) as db, db:
            db.executemany("INSERT INTO notifications(id,user_id,kind,recorded_at) VALUES(?,'member','auth',100)",
                           [(f"{i:032x}",) for i in range(60)])
        latest = page(self.member)
        self.assertEqual(len(latest["items"]), 50)
        anchor = latest["items"][0]["id"]
        path = f"notifications/{anchor}/read-through"
        self.finish("Later")
        self.request(self.address, path, 404, {**self.admin, "Idempotency-Key": "other"}, b"")
        self.assertFalse(any(n["read"] for n in page(self.member)["items"]))
        second = self.login(self.address, "member")
        for _ in range(2):
            result = self.request(self.address, path, 200, {**second, "Idempotency-Key": "range"}, b"")[0]
            self.assertEqual(result, dict(through=anchor, read=True))
        after = page(self.member)
        older = page(self.member, "?cursor=" + after["nextCursor"])
        all_items = after["items"] + older["items"]
        self.assertEqual([n["read"] for n in all_items], [False] + [True] * 61)
        self.assertEqual(all_items[-1]["id"], first["id"])
        self.membership(self.project, "member", "view", 2, "deny")
        hidden = f'notifications/{all_items[0]["id"]}/read-through'
        self.request(self.address, hidden, 404, {**second, "Idempotency-Key": "denied"}, b"")
        self.assertTrue(all("sessionId" not in n for n in page(self.member)["items"]))

    def test_native_transfer_capacity(self):
        self.create_session()
        for i in range(9):
            self.submit(self.command(f"large-{i}", content=[dict(type="text", text='"' * 3800)]))
            state = self.wait_for(None)
            self.assertEqual(self.receipt(f"large-{i}")["state"], "completed")
        selected = [m["itemId"] for m in state["recentItems"] if m["role"] == "user"]
        self.assertEqual(len(selected), 9)
        (self.parent / "repo" / "blob").write_bytes(b"\x00\xff")
        for status, fields in [(413, dict(mode="Full", selection=selected)), (422, dict(references=["blob"]))]:
            self.request(self.address, self.path + "/handoffs", status,
                         {**self.member, "If-Match": f'"{state["revision"]}"'},
                         dict(targetProfileId="claude", targetModel="claude-sonnet-4-6",
                              targetEffort="default", **fields))
        self.assertIsNone(self.snapshot()["handoff"])
        with closing(sqlite3.connect(self.db)) as db:
            self.assertEqual(db.execute("SELECT count(*) FROM handoff_attempts").fetchone(), (0,))
        self.check_attempts(9)

    def test_native_transfer_requires_assistant(self):
        self.create_session()
        self.transfer_receiver()
        source = self.snapshot()["binding"]
        draft = dict(targetProfileId="claude", targetModel="claude-sonnet-4-6", targetEffort="default",
                     mode="Empty")
        fault = self.root / "fault"
        for index, case in enumerate(("echo", "pretty", "blank", "tools", "exit", "normal"), 1):
            with self.subTest(case=case):
                fault.write_text(case)
                headers = {**self.member, "If-Match": f'"{self.snapshot()["revision"]}"'}
                held = self.request(self.address, self.path + "/handoffs", 200, headers, draft)[0]
                command = self.command(case, "handoff.confirm", previewId=held["previewId"])
                ack = self.submit(command)
                self.assertEqual(self.submit(command), ack)
                wire = (self.root / "transfers").read_text().splitlines()
                self.assertEqual(wire, ['{"mode":"Empty"}'] * index)
                if case == "normal":
                    self.assertEqual(self.receipt(case)["state"], "completed")
                    self.assertNotEqual(self.snapshot()["binding"], source)
                    continue
                self.assertEqual(self.receipt(case)["state"], "unknown")
                self.submit(self.command("blocked" + case), 409)
                self.submit(self.command("close" + case, "dispatch.resolve", decision="closeWithoutRetry",
                                         acknowledgeRisk=True, attemptId=ack["handoffAttemptId"]))
                self.assertEqual(self.snapshot()["binding"], source)

    def test_native_transfer_boundary(self):
        self.create_session()
        self.finish("Cedar217")
        source = self.snapshot()["binding"]
        route = self.path + "/handoffs"
        draft = dict(targetProfileId="claude", targetModel="claude-sonnet-4-6", targetEffort="default",
                     firstMessage="Maple291")

        def reserve():
            rev = self.snapshot()["revision"]
            return self.request(self.address, route, 200, {**self.member, "If-Match": f'"{rev}"'}, draft)[0]

        held = reserve()
        self.assertEqual(held["transfer"]["mode"], "Summary")
        self.assertIn("Cedar217", held["transfer"]["summary"])
        self.assertEqual(held["sourceModel"], self.model)
        self.assertEqual(held["targetModel"], draft["targetModel"])
        self.assertEqual(held["sourceTools"], ["Read/write/edit/run if available (approval required)"])
        self.assertEqual(held["targetTools"], ["Read/Edit/Write/Bash if available (approval required), AskUserQuestion"])
        self.assertTrue(held["newContext"])
        self.request(self.address, route + "/" + held["previewId"], 200,
                     {**self.member, "If-Match": f'"{held["revision"]}"'}, method="DELETE")
        self.assertEqual(self.snapshot()["binding"], source)
        self.submit(self.command("cancelled", "handoff.confirm", previewId=held["previewId"]), 410)
        with closing(sqlite3.connect(self.db)) as db:
            self.assertEqual(db.execute("SELECT count(*) FROM handoff_attempts").fetchone(), (0,))
        draft["mode"] = "Empty"
        held = reserve()
        self.assertEqual(held["transfer"], {"mode": "Empty", "firstMessage": "Maple291"})
        # There is no Claude Code on this isolated PATH. Launch must fail before transfer.
        command = self.command("missing", "handoff.confirm", previewId=held["previewId"])
        ack = self.submit(command)
        self.assertEqual(self.receipt("missing")["state"], "failed")
        self.assertEqual(self.submit(command), ack)
        self.assertEqual(self.snapshot()["binding"], source)
        self.finish("Return316")
        self.check_attempts(2)
        # The peer consumes a single input and exits before acknowledging it.
        self.transfer_receiver()
        (self.root / "lose").touch()
        held = reserve()
        command = self.command("lost", "handoff.confirm", previewId=held["previewId"])
        ack = self.submit(command)
        self.assertEqual(self.receipt("lost")["state"], "unknown")
        self.assertEqual(self.submit(command), ack)
        self.submit(self.command("blocked"), 409)
        close = self.command("close", "dispatch.resolve", decision="closeWithoutRetry",
                             acknowledgeRisk=True, attemptId=ack["handoffAttemptId"])
        self.assertEqual(self.submit(close), self.submit(close))
        self.assertEqual(self.receipt("lost")["state"], "closed")
        self.assertEqual(self.snapshot()["binding"], source)
        self.assertEqual((self.root / "transfers").read_text().splitlines(),
                         [json.dumps(held["transfer"], separators=(",", ":"), sort_keys=True)])

    def test_native_history_handoff(self):
        import fcntl
        import hashlib
        import rpi_replay as peer

        project = self.project
        route = "projects/" + project["id"] + "/histories"
        root = self.db.parent / "rpi-history" / project["id"] / peer.SESSION
        history = root / "history"
        for part in (root.parent.parent, root.parent, root, history):
            part.mkdir(mode=0o700)
        path = history / ("fixture_" + peer.SESSION + ".jsonl")
        system = "Respond to the user in plain text. Tools and workspace access are disabled."
        rows = [
            dict(type="session", version=3, cwd=str(self.parent / "repo"), id=peer.SESSION),
            dict(type="model_change", provider="local", modelId="sample"),
            dict(type="thinking_level_change", thinkingLevel="low"),
            dict(type="message", message=dict(role="system", sections=dict(preamble=system), content="")),
            dict(type="message", message=dict(role="user", timestamp=1000, content=[dict(type="text", text="old")])),
            dict(type="message", message=dict(peer.ASSISTANT, timestamp=2000, thinkingLevel="low", stopReason="stop",
                 content=[dict(type="thinking", thinking="private"), dict(type="text", text="answer")]))
        ]
        for index, row in enumerate(rows[1:]):
            row.update(id=str(index), parentId=str(index - 1) if index else None)
        content = "".join(json.dumps(row) + "\n" for row in rows).encode()
        path.write_bytes(content)
        lock = root / "writer.lock"
        lock.touch()
        grant = root / "handoff.json"
        info = dict(version=1, ownerId="first", workspaceId=project["workspaceId"], account="test-owner",
                    access="exclusive", title="Prior", bytes=len(content), sha256=hashlib.sha256(content).hexdigest())
        grant.write_text(json.dumps(info))
        for part in (path, grant, lock):
            part.chmod(0o600)

        def discover():
            return self.request(self.address, route, 200, self.admin)[0]["items"]

        other = self.member
        for field, value in [("account", "other"), ("ownerId", "member"), ("access", "unknown"),
                             ("workspaceId", "0" * 32), ("sha256", "0" * 64)]:
            grant.write_text(json.dumps({**info, field: value}))
            self.assertEqual(discover(), [])
        grant.write_text(json.dumps(info))
        alias = root / "alias"
        alias.hardlink_to(path)
        self.assertEqual(discover(), [])
        alias.unlink()
        entry, = discover()
        self.assertEqual((entry["source"], entry["state"], entry["fixture"]), ("rpi", "available", False))
        self.assertNotIn("answer", str(entry))
        self.assertNotIn(peer.SESSION, str(entry))
        self.request(self.address, route, 403, other)

        def associate(status=200, key="associate", actor=None):
            return self.request(self.address, route + "/" + entry["id"], status,
                                {**(actor or self.admin), "Idempotency-Key": key},
                                dict(workspaceId=project["workspaceId"]), method="PUT")[0]

        associate(403, actor=other)
        with lock.open() as writer:
            fcntl.flock(writer, fcntl.LOCK_EX)
            self.assertEqual(discover()[0]["state"], "external")
            associate(409)
        path.write_bytes(content + b"{}\n")
        associate(409)
        path.write_bytes(content)
        receipt = associate()
        self.assertEqual(associate(key="again"), receipt)
        self.sid = receipt["sessionId"]
        self.path = "sessions/" + self.sid
        self.member = self.admin  # The replay helpers send as this identity.
        self.assertEqual([i["text"] for i in self.snapshot()["recentItems"]], ["old", "answer"])
        self.assertNotIn("private", str(self.snapshot()["recentItems"]))
        # An imported writer accepts project text only, independent of model inputs.
        import base64
        data = "iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAQAAAC1HAwCAAAAC0lEQVR42mNk+A8AAQUBAScY42YAAAAASUVORK5CYII="
        png = base64.b64decode(data)
        image = dict(name="pixel.png", mediaType="image/png", size=len(png), data=data,
                     sha256=hashlib.sha256(png).hexdigest(), aclRevision=1)
        headers = {**self.admin, "Idempotency-Key": "import-image"}
        uploaded = self.request(self.address, self.path + "/attachments", 201, headers, image)[0]
        self.submit(self.command("image", content=[dict(type="text", text="inspect"),
                    dict(type="image", attachmentId=uploaded["attachmentId"])]), 422)
        self.check_attempts(0)
        path.write_bytes(content.replace(b"answer", b"change"))
        associate(409)
        self.check_attempts(0)
        self.assertEqual([i["text"] for i in self.snapshot()["recentItems"]], ["old", "answer"])
        path.write_bytes(content)
        self.assertEqual(associate(), receipt)
        with lock.open() as writer:
            fcntl.flock(writer, fcntl.LOCK_EX)
            self.finish("busy", "failed")
        grant.write_text(json.dumps(dict(info, account="other")))
        self.finish("changed", "failed")
        self.check_attempts(0)
        grant.write_text(json.dumps(info))
        self.finish("fresh")
        self.assertEqual(associate(), receipt)
        self.check_attempts(1)
        self.assertEqual([event for event in self.received() if event != "probe"], ["resume", "prompt fresh"])

        # The transcript shows a description of the selected line. Native
        # continuation must match the exact delivered input, including bytes.
        (self.parent / "repo" / "selected.txt").write_text("first\nsecond\n")
        review = self.path + "/inputs/review?path=selected.txt"
        item = self.request(self.address, review, 200, self.member)[0]["items"][0]
        quote = dict(type="line_reference", path="selected.txt", startLine=2, endLine=2,
                     version=item["version"])
        self.submit(self.command("quoted", content=[dict(type="text", text="explain"), quote]))
        self.wait_for(None)
        self.assertEqual(self.receipt("quoted")["state"], "completed")
        self.assertIn("second", path.read_text())
        self.finish("return")
        self.check_attempts(3)
        self.assertIn("prompt return", self.received())

    def test_dispatched_resume_requires_original_history(self):
        self.create_session()
        self.finish("first")
        self.address = self.restart()
        history, = (self.db.parent / ("rpi-" + self.sid)).glob("*.jsonl")
        original = history.read_text()
        header, entries = original.split("\n", 1)
        history.write_text(json.dumps(dict(json.loads(header), id="00000000-0000-4000-8000-000000000000"))
                           + "\n" + entries)
        self.finish("stale", "failed")
        history.unlink()
        self.finish("missing", "failed")
        self.assertEqual(self.received(), ["probe", "open", "probe", "empty", "prompt first", "probe", "probe"])
        self.check_attempts(1)
        history.write_text(original)
        self.finish("next")
        self.assertEqual(self.received(), ["probe", "open", "probe", "empty", "prompt first", "probe",
                                           "probe", "probe", "resume", "prompt next"])
        self.check_attempts(2)

    def test_resume_refuses_divergent_history_with_matching_count(self):
        self.create_session()
        self.finish("first")
        self.finish("second")
        history, = (self.db.parent / ("rpi-" + self.sid)).glob("*.jsonl")
        original = history.read_text()
        for marker in ("first", "reply"):
            changed = original.replace(f'"{marker}"', '"different"', 1)
            self.assertNotEqual(original, changed)
            history.write_text(changed)
            self.finish("refuse-" + marker, "failed")
            self.check_attempts(2)
            self.assertEqual(history.read_text(), changed)
        history.write_text(original)
        self.finish("explicit")
        self.check_attempts(3)
        self.assertEqual([line for line in self.received() if line.startswith("prompt ")],
                         ["prompt first", "prompt second", "prompt explicit"])

    def test_resume_refuses_older_history_with_matching_identity(self):
        self.create_session()
        self.finish("first")
        history, = (self.db.parent / ("rpi-" + self.sid)).glob("*.jsonl")
        earlier = history.read_bytes()
        self.finish("second")
        current = history.read_bytes()
        self.assertTrue(current.startswith(earlier))
        self.assertGreater(len(current), len(earlier))
        history.write_bytes(earlier)
        self.finish("third", "failed")
        self.check_attempts(2)
        self.assertEqual(history.read_bytes(), earlier)
        history.write_bytes(current)
        self.finish("fresh")
        self.assertEqual(self.received(), ["probe", "open", "probe", "empty", "prompt first", "probe", "resume",
                                           "prompt second", "probe", "resume", "probe", "resume", "prompt fresh"])
        self.check_attempts(3)


if __name__ == "__main__":
    test_server.SERVER = Path(sys.argv.pop(1))
    unittest.main()
