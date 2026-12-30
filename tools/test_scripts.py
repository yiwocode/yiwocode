"""Noninteractive command routing using only synthetic stdin and disposable devices."""

from contextlib import closing, contextmanager
import base64
import hashlib
import sqlite3
from http.server import BaseHTTPRequestHandler, HTTPServer
import threading
import json
import os
from pathlib import Path
import subprocess
import sys
import time
import unittest

import test_administration
import test_server
import test_session_client
import test_subscriptions


OPENAPI = None


def check_response(path, value):
    """Optional cross-check against the separate documentation checkout."""
    from jsonschema import Draft202012Validator
    from referencing import Registry
    from referencing.jsonschema import DRAFT202012

    base = "https://contracts.invalid/"
    registry = Registry().with_resources(
        (base + name, DRAFT202012.create_resource(json.loads((OPENAPI / name).read_text(encoding="utf-8"))))
        for name in ["openapi.json", "wire.schema.json"])
    pointer = path.replace("/", "~1")
    ref = f"{base}openapi.json#/paths/{pointer}/get/responses/200/content/application~1json/schema"
    validator = Draft202012Validator({"$ref": ref}, registry=registry)
    if not validator.is_valid(value):
        raise AssertionError(f"Unexpected CLI response for {path}")


def git_fixture(repo):
    env = {k: v for k, v in os.environ.items() if not k.startswith("GIT_")}
    env.update(GIT_CONFIG_NOSYSTEM="1", GIT_CONFIG_GLOBAL=os.devnull)

    def git(*args, raw=False, data=None):
        result = subprocess.run(["git", *args], cwd=repo, env=env, capture_output=True,
                                timeout=6, check=True, input=data).stdout
        return result if raw else result.decode().strip()

    git("init", "-q", "--initial-branch=main", "--template=")
    git("config", "user.name", "Fixture")
    git("config", "user.email", "cli@example.invalid")
    (repo / "file").write_bytes(b"base\n")
    git("add", ".")
    git("commit", "-qm", "initial")
    git("branch", "managed")
    return git


class ScriptTests(test_session_client.Device, unittest.TestCase):
    base = test_subscriptions.SubscriptionTests
    login = base.login
    instance = base.instance
    request = base.request
    register = base.register
    membership = base.membership
    run_mock = True

    def setUp(self):
        self.base.setUp(self)
        self.server = self.request(self.address, "server", 200, self.member)[0]["serverId"]
        self.bind()

    def bind(self):
        self.connect_client(self.address, self.server)
        self.identity = self.server + "/member@{}:{}".format(*self.address)

    def pipe(self, op, request, *, status=0, wait=False, actor=None, identity=None, diagnostic=None, conflict=False):
        token = (actor or self.member)["Authorization"].split()[1]
        data = json.dumps(dict(identity=identity or self.identity, accessToken=token, request=request))
        args = [test_session_client.CLI, "script", op]
        if wait:
            args.append("--wait")
        proc = subprocess.run(args, env=self.env, input=data.encode(), capture_output=True, timeout=12)
        for marker in [token.encode(), b"private-prompt", b"\x1b", b"accessToken"]:
            self.assertFalse(marker in proc.stdout + proc.stderr)
        if isinstance(request, dict) and "recentAuth" in request:
            for marker in [request["recentAuth"].encode(), b"recentAuth", b"fixture-password", b"Password: "]:
                self.assertFalse(marker in proc.stdout + proc.stderr)
        self.assertEqual(proc.returncode, status, proc.stderr)
        if status in (2, 3, 4, 5) and not conflict:
            self.assertFalse(proc.stdout)
            self.assertTrue(proc.stderr)
            if diagnostic:
                self.assertIn(diagnostic, proc.stderr)
            return
        if status == 6:
            self.assertIn(b"Result unknown", proc.stderr)
        elif not status:
            self.assertFalse(proc.stderr)
        self.assertEqual(len(proc.stdout.splitlines()), 1)
        return json.loads(proc.stdout)

    def waiting_for_approval(self):
        self.membership(self.project, "peer", "execute", 2, "grant-peer")
        self.address = self.restart("--project-root", self.parent, "--mock-runtime", "interactive")
        self.bind()
        peer = self.login(self.address, "peer")
        sid = self.session
        target = dict(sessionId=sid)
        members = f"sessions/{sid}/members/peer"

        def grant(rev, allowed):
            self.request(self.address, members, 200, {**self.member, "Idempotency-Key": f"access-{rev}",
                         "If-Match": f'"{rev}"'}, dict(scope="control", approve=allowed), method="PUT")

        def snapshot():
            return self.request(self.address, f"sessions/{sid}/snapshot", 200, self.member)[0]

        grant(1, False)
        self.request(self.address, self.path, 202, self.member, self.command)
        deadline = time.monotonic() + 6
        while not (state := snapshot())["approvals"] or not state["inputs"]:
            self.assertLess(time.monotonic(), deadline)
            time.sleep(.04)
        return target, peer, grant, snapshot, state

    def test_queue_dropped_approval_ack(self):
        target, _, _, _, _ = self.waiting_for_approval()
        current = self.pipe("queue-list", target)
        approval, = current["approvals"]
        key = dict(target, requestId="reject")
        body = dict(key, approvalId=approval["approvalId"], decision="deny", expectedRevision=current["revision"])
        self.pipe("approval-respond", dict(body, approvalId="."), status=2)
        self.pipe("approval-respond", dict(body, expectedRevision=0), status=2)
        with self.dropped_ack() as actions:
            result = self.pipe("approval-respond", body, status=6)
            self.assertEqual(result["state"], "unknown")
            receipt = self.pipe("watch", key)
            self.assertEqual(receipt["operation"], "approval.respond")
            self.assertEqual(receipt["turnId"], approval["turnId"])
            self.assertEqual(receipt["revision"], current["revision"] + 1)
        self.assertEqual(actions, ["submit", "read"])

    def test_queue_controls_and_approval(self):
        target, peer, grant, snapshot, state = self.waiting_for_approval()
        add = dict(self.command, id="queued", type="queue.add", expectedRevision=state["revision"],
                   payload=dict(self.command["payload"], bindingId=state["binding"]["bindingId"]))
        entry = self.request(self.address, self.path, 202, self.member, add)[0]["entryId"]
        before = snapshot()
        page = self.pipe("queue-list", target)
        fields = ("entryId", "bindingId", "revision", "state")
        queue = [{k: row[k] for k in fields} for row in before["queue"]]
        self.assertEqual(page, dict(target, revision=before["revision"], queue=queue, approvals=before["approvals"]))
        approval, = page["approvals"]
        edit = dict(target, entryId=entry, requestId="edit", expectedRevision=page["revision"], text="private-prompt")
        changed = self.pipe("queue-edit", edit)
        self.assertEqual(changed, dict(target, state="accepted", operation="queue.update", entryId=entry,
                                       requestId="edit", revision=page["revision"] + 1))
        self.assertEqual(self.pipe("queue-edit", edit), changed)
        edited = self.pipe("queue-list", target)
        self.assertEqual(edited["queue"][0]["revision"], changed["revision"])
        cancel = dict(target, entryId=entry, requestId="cancel", expectedRevision=page["revision"])
        decision = dict(target, approvalId=approval["approvalId"], requestId="approve",
                        expectedRevision=page["revision"], decision="allow")
        for op, body in [("queue-edit", dict(edit, text="other")), ("queue-cancel", cancel),
                         ("approval-respond", decision)]:
            conflict = self.pipe(op, body, status=4, conflict=True)
            self.assertEqual(conflict, dict(target, state="conflict", requestId=body["requestId"],
                                             expectedRevision=page["revision"]))
        self.assertEqual(self.pipe("queue-list", target), edited)
        self.pipe("queue-cancel", dict(cancel, expectedRevision=changed["revision"]))
        for key, op in [("edit", "queue.update"), ("cancel", "queue.cancel")]:
            receipt = self.pipe("watch", dict(target, requestId=key))
            self.assertEqual((receipt["entryId"], receipt["operation"], receipt["state"]), (entry, op, "cancelled"))
        latest = self.pipe("queue-list", target)
        self.assertFalse(latest["queue"])
        decision["expectedRevision"] = latest["revision"]
        for invalid in [None, "", "yes", True, {"allow": None}, "always"]:
            self.pipe("approval-respond", dict(decision, decision=invalid), status=2)
        self.pipe("approval-respond", dict(decision, yes=True), status=2)
        self.pipe("approval-respond", decision, status=2, wait=True)
        self.pipe("approval-respond", {k: v for k, v in decision.items() if k != "decision"}, status=2)
        token = self.member["Authorization"].split()[1]
        partial = json.dumps(dict(identity=self.identity, accessToken=token, request=decision)).encode()[:-1]
        for data in [b"", partial]:
            result = subprocess.run([test_session_client.CLI, "script", "approval-respond"], env=self.env,
                                    input=data, capture_output=True, timeout=5)
            self.assertEqual(result.returncode, 2)
            self.assertFalse(result.stdout or token.encode() in result.stderr or b"\x1b" in result.stderr)
        self.assertEqual(self.pipe("queue-list", target), latest)
        self.connect_client(self.address, self.server, "peer")
        identity = self.server + "/peer@{}:{}".format(*self.address)

        def other(op, body, **kwargs):
            return self.pipe(op, body, identity=identity, actor=peer, **kwargs)

        self.assertFalse(other("queue-list", target)["approvals"])
        other("approval-respond", decision, status=3)
        other("queue-edit", dict(edit, requestId="foreign"), status=3)
        grant(2, True)
        self.assertEqual(other("queue-list", target)["approvals"], [approval])
        ack = other("approval-respond", decision)
        self.assertEqual(ack, dict(target, requestId="approve", state="accepted", operation="approval.respond",
                                   revision=latest["revision"] + 1, turnId=approval["turnId"]))
        key = dict(target, requestId="approve")
        receipt = other("watch", key)
        self.assertEqual(receipt["turnId"], approval["turnId"])
        self.assertIn(receipt["state"], ["accepted", "attempting", "completed"])
        grant(3, False)
        other("watch", key, status=3)
        with closing(sqlite3.connect(self.db)) as db:
            self.assertEqual(db.execute("SELECT count(*) FROM commands WHERE operation='approval.respond'").fetchone(), (1,))
            self.assertEqual(db.execute("SELECT count(*) FROM commands WHERE operation='queue.update'").fetchone(), (1,))

    def test_settings_read(self):
        self.pipe("settings", {}, status=3)
        self.pipe("settings", {"changes": {}}, status=2)
        self.pipe("settings", {}, wait=True, status=2)
        self.connect_client(self.address, self.server, "admin")
        identity = self.server + "/admin@{}:{}".format(*self.address)
        expected = self.request(self.address, "settings", 200, self.admin)[0]
        self.assertEqual(self.pipe("settings", {}, actor=self.admin, identity=identity), expected)
        if os.name == "posix":
            self.assertEqual(self.call(group="settings"), expected)

    def test_git_controls(self):
        repo = self.parent / "timeline"
        git = git_fixture(repo)
        scope = dict(projectId=self.project["id"], workspaceId=self.project["workspaceId"])
        head = git("rev-parse", "HEAD")
        self.pipe("git-trees", scope, status=3)
        self.membership(self.project, "member", "gitWrite", 2, "git-access")

        def prepare(action, **fields):
            if not action.startswith("worktree"):
                fields["revision"] = self.pipe("review", dict(target=scope["workspaceId"],
                                                               query=dict(kind="status")))["revision"]
            draft = dict(scope, plan=dict(action=action, **fields))
            view = self.pipe("git-preview", draft)
            self.assertEqual(view["plan"], draft["plan"])
            return dict(draft, requestId=view["requestId"], previewId=view["previewId"], confirmDigest=view["confirmDigest"]), view

        def execute(action, **fields):
            body, _ = prepare(action, **fields)
            result = self.pipe("git-confirm", body)
            self.assertEqual(result["state"], "completed")
            return result

        tree = execute("worktreeCreate", branch="managed", expectedOid=head)
        row, = self.pipe("git-trees", scope)["items"]
        self.assertEqual(row["workspaceId"], tree["workspaceId"])
        removal, warning = prepare("worktreeRemove", **row)
        self.assertIn("retired-yiwo-" + row["workspaceId"], warning["details"]["operation"])
        self.assertIn("partial", warning["details"]["recovery"])
        outside = self.parent / ("yiwo-" + row["workspaceId"]) / "external"
        outside.write_bytes(b"keep")
        self.pipe("git-confirm", removal, status=4, diagnostic=b"partial")
        self.assertEqual(outside.read_bytes(), b"keep")
        outside.unlink()
        execute("worktreeRemove", **row)
        self.assertFalse(self.pipe("git-trees", scope)["items"])
        execute("branchCreate", branch="new/topic", startPoint="HEAD")
        linked = execute("worktreeCreate", branch="new/topic", expectedOid=head)
        row, = self.pipe("git-trees", scope)["items"]
        rename, warning = prepare("worktreeRename", **row, newBranch="new/draft")
        self.assertIn("new/topic", warning["details"]["operation"])
        self.assertIn("new/draft", warning["details"]["operation"])
        self.pipe("git-confirm", dict(rename, plan=dict(rename["plan"], newBranch="other")), status=4)
        self.assertFalse(git("branch", "--list", "other"))
        renamed = self.pipe("git-confirm", rename)
        self.assertEqual(renamed["workspaceId"], linked["workspaceId"])
        current, = self.pipe("git-trees", scope)["items"]
        self.assertEqual(current, dict(row, branch="new/draft"))
        self.assertFalse(git("branch", "--list", "new/topic"))
        execute("worktreeRemove", **current)
        execute("branchCreate", branch="topic", startPoint="HEAD")
        execute("branchSwitch", branch="topic")
        self.assertEqual(git("branch", "--show-current"), "topic")
        (repo / "file").write_bytes(b"changed\n")
        body, _ = prepare("stage", paths=["file"])
        self.pipe("git-preview", dict(scope, requestId=body["requestId"], plan=body["plan"]), status=2)
        other, _ = prepare("stage", paths=["file"])
        self.assertNotEqual(body["requestId"], other["requestId"])
        self.pipe("git-confirm", dict(other, requestId=body["requestId"]), status=4)
        self.pipe("git-confirm", dict(scope, requestId=body["requestId"], plan=body["plan"], yes=True), status=2)
        self.pipe("git-confirm", dict(body, yes=True), status=2)
        self.pipe("git-confirm", dict(body, requestId="fresh"), status=4)
        self.pipe("git-confirm", dict(body, plan=dict(body["plan"], paths=["other"])), status=4)
        self.assertFalse(git("diff", "--cached", "--name-only"))
        self.assertEqual(self.pipe("git-confirm", body)["state"], "completed")
        execute("unstage", paths=["file"])
        self.assertFalse(git("diff", "--cached", "--name-only"))
        execute("stage", paths=["file"])
        stale, _ = prepare("commit", paths=["file"], message="stale")
        (repo / "other").write_bytes(b"external\n")
        git("add", "other")
        self.pipe("git-confirm", stale, status=4)
        self.assertEqual(git("rev-parse", "HEAD"), head)
        self.assertEqual(git("diff", "--cached", "--name-only"), "file\nother")
        (repo / "file").write_bytes(b"unapproved\n")
        final, view = prepare("commit", paths=["file", "other"], message="reviewed\n\n中文")
        self.assertNotIn("unapproved", json.dumps(view))
        self.assertIn("+external", json.dumps(view))
        result = self.pipe("git-confirm", final)
        self.assertEqual(self.pipe("git-receipt", dict(scope, requestId=final["requestId"])), result)
        self.assertEqual(result["commitId"], git("rev-parse", "HEAD"))
        self.assertEqual(view["details"]["treeId"], git("rev-parse", "HEAD^{tree}"))
        self.assertEqual(git("show", "HEAD:file"), "changed")
        self.assertEqual(git("show", "HEAD:other"), "external")
        self.assertEqual(git("rev-parse", "HEAD^"), head)
        self.assertEqual(self.pipe("git-confirm", final), result)
        self.assertEqual(git("rev-list", "--count", "HEAD"), "2")
        revoked, _ = prepare("stage", paths=["file"])
        self.membership(self.project, "member", "view", 3, "revoke")
        self.pipe("git-confirm", revoked, status=3)
        self.pipe("git-receipt", dict(scope, requestId=final["requestId"]), status=3)
        self.assertFalse(git("diff", "--cached", "--name-only"))

    def test_git_readback(self):
        from http.client import HTTPConnection

        git = git_fixture(self.parent / "timeline")
        self.membership(self.project, "member", "gitWrite", 2, "git-access")
        upstream = self.address
        actions = []
        scenario = ""

        class Handler(BaseHTTPRequestHandler):
            def log_message(self, *args):
                pass

            def do_GET(self):
                size = int(self.headers.get("Content-Length", 0))
                headers = {k: v for k, v in self.headers.items() if k.lower() != "host"}
                with closing(HTTPConnection(*upstream, timeout=4)) as client:
                    client.request(self.command, self.path, self.rfile.read(size) if size else None, headers)
                    response = client.getresponse()
                    data = response.read()
                    if self.path.endswith("/git/actions"):
                        actions.append("submit")
                        if scenario == "denied-post":
                            self.send_response(403)
                            self.end_headers()
                            return
                        if scenario in ("lost", "denied-read"):
                            self.close_connection = True
                            return
                        row = json.loads(data)
                        if scenario == "unknown":
                            row["state"] = "unknown"
                        else:
                            row["requestId"] = "wrong"
                        data = json.dumps(row).encode()
                    if "/git/actions/" in self.path:
                        actions.append("read")
                        row = json.loads(data)
                        row["extension"] = "private-prompt"
                        if scenario == "denied-read":
                            self.send_response(403)
                            self.end_headers()
                            return
                        if scenario == "wrong-receipt":
                            row["revision"] += 1
                        data = json.dumps(row).encode()
                    self.send_response(response.status)
                    self.end_headers()
                    self.wfile.write(data)

            do_POST = do_GET

        scope = dict(projectId=self.project["id"], workspaceId=self.project["workspaceId"])
        with HTTPServer(("127.0.0.1", 0), Handler) as fixture:
            loop = threading.Thread(target=fixture.serve_forever, kwargs=dict(poll_interval=0.02))
            loop.start()
            try:
                self.connect_client(fixture.server_address, self.server)
                self.identity = self.server + "/member@{}:{}".format(*fixture.server_address)
                for key, code in [("lost", 0), ("unknown", 0), ("wrong-receipt", 6),
                                  ("denied-read", 3), ("denied-post", 3)]:
                    scenario = key
                    state = self.pipe("review", dict(target=scope["workspaceId"], query=dict(kind="status")))
                    plan = dict(action="branchCreate", revision=state["revision"], branch=key, startPoint="HEAD")
                    draft = dict(scope, plan=plan)
                    view = self.pipe("git-preview", draft)
                    result = self.pipe("git-confirm", dict(draft, requestId=view["requestId"], previewId=view["previewId"],
                                       confirmDigest=view["confirmDigest"]), status=code,
                                       diagnostic=b"may have taken effect" if code == 3 else None)
                    if code != 3:
                        self.assertEqual(result["state"], "unknown" if code else "completed")
                    self.assertEqual(git("rev-parse", key), git("rev-parse", "HEAD"))
            finally:
                fixture.shutdown()
                loop.join(timeout=3)
        self.assertEqual(actions, ["submit", "read"] * 4 + ["submit"])

    def test_review_workspace(self):
        root = self.parent / "timeline"
        name = "文 + #%.rs"
        (root / name).write_bytes("🙂".encode() + b"fn marker() {}\n" * 2000)
        (root / "binary").write_bytes(bytes(65536))
        for i in range(64):
            (root / f"x{i:02}").write_bytes(b"small")
        wid = self.project["workspaceId"]

        def page(kind, status=0, **args):
            return self.pipe("review", dict(target=wid, query=dict(kind=kind, **args)), status=status)

        first = page("tree")
        self.assertEqual(len(first["items"]), 50)
        self.assertIn(name, [i["name"] for i in page("tree", cursor=first["nextCursor"])["items"]])
        hit, = page("search", q="marker")["items"]
        self.assertEqual(hit, dict(path=name, offset=7))
        text = page("read", **hit)
        self.assertTrue(text["text"].startswith("marker"))
        self.assertLessEqual(len(text["text"].encode()), 16384)
        self.assertIsNone(page("read", path=name, offset=text["nextOffset"])["nextOffset"])
        self.assertEqual(page("read", path="binary"), dict(kind="binary", size=65536))
        page("read", path="../outside", status=2)
        page("read", path="absent", status=5)
        page("search", q="a", force=True, status=2)
        page(0, status=2)
        history = self.pipe("review", dict(target=self.session, query=dict(kind="changes")))
        self.assertEqual(history["items"], [])
        self.membership(self.project, "member", None, 2, "revoke")
        page("tree", status=3)
        page("search", q="marker", status=3)

    def test_reject_positional_settings_before_connection_lookup(self):
        self.env["YIWO_CLIENT_DIR"] = "invalid-relative-dir"
        for settings in [[], ["compact", "high"]]:
            self.pipe("send", dict(sessionId=self.session, requestId="options", expectedRevision=1,
                                   text="private-prompt", overrides=settings), status=2)

    def handoff_setup(self):
        path = f"projects/{self.project['id']}/profiles/mock-alt"
        self.request(self.address, path, 200, {**self.admin, "Idempotency-Key": "target"},
                     dict(name="Other", executable="mock", environment="alternate", model="compact"),
                     method="PUT")
        return dict(sessionId=self.session, expectedRevision=1, targetProfileId="mock-alt")

    def test_handoff_modes(self):
        body = self.handoff_setup()
        self.pipe("send", dict(sessionId=self.session, requestId="seed", expectedRevision=1,
                               text="first"), wait=True)
        path = "sessions/" + self.session + "/snapshot"
        state = self.request(self.address, path, 200, self.member)[0]
        original = state["recentItems"]
        selection = [m["itemId"] for m in reversed(original)]
        (self.parent / "timeline" / "note.txt").write_bytes(b"project")
        expected = []
        for mode, request in [
            ("Summary", dict(summary="Reviewed", references=["note.txt"], firstMessage="新消息")),
            ("Empty", dict(mode="Empty", targetProfileId="mock")),
            ("Full", dict(mode="Full", selection=selection)),
        ]:
            source = dict(body, **request)
            held = self.pipe("handoff-preview", dict(source, expectedRevision=state["revision"]))
            self.assertIn("workspaceVisible", held["risks"])
            self.assertIn("additionalUsage", held["risks"])
            self.assertEqual(held["targetProfileId"], source["targetProfileId"])
            self.assertEqual(held["transfer"]["mode"], mode)
            if mode == "Full":
                self.assertEqual([m["itemId"] for m in held["transfer"]["messages"]], selection)
            if mode == "Empty":
                self.assertEqual(held["transfer"], {"mode": "Empty"})
            wire = json.dumps(held["transfer"], sort_keys=True, ensure_ascii=False, separators=(",", ":")).encode()
            expected.append((hashlib.sha256(wire).digest(), len(wire)))
            consent = dict(sessionId=self.session, expectedRevision=held["revision"], requestId=mode,
                           previewId=held["previewId"], confirmDigest=held["confirmDigest"])
            result = self.pipe("handoff-confirm", consent)
            self.assertEqual(result["state"], "completed")
            self.assertEqual(result["sessionId"], self.session)
            self.assertEqual(self.pipe("watch", dict(sessionId=self.session, requestId=mode))["state"], "completed")
            state = self.request(self.address, path, 200, self.member)[0]
            self.assertEqual(state["binding"]["profileId"], source["targetProfileId"])
            self.assertEqual(state["recentItems"], original)
            with closing(sqlite3.connect(self.db)) as db:
                self.assertCountEqual(db.execute("SELECT received_hash, received_bytes FROM handoff_outcomes").fetchall(),
                                      expected)

    def test_handoff_no_blanket_confirmation(self):
        body = self.handoff_setup()
        for flag in ("--yes", "--wait"):
            proc = subprocess.run([test_session_client.CLI, "script", "handoff-confirm", flag],
                                  env=self.env, input=b"yes", capture_output=True, timeout=5)
            self.assertEqual(proc.returncode, 2)
            self.assertFalse(proc.stdout)
        held = self.pipe("handoff-preview", body)
        ref = dict(sessionId=self.session, expectedRevision=held["revision"], previewId=held["previewId"])
        consent = dict(ref, requestId="switch", confirmDigest=held["confirmDigest"])
        self.pipe("handoff-confirm", dict(consent, yes=True), status=2)
        self.pipe("handoff-confirm", dict(ref, requestId="switch"), status=2)
        self.pipe("handoff-confirm", dict(consent, confirmDigest="0"*64), status=4)
        self.pipe("handoff-confirm", dict(consent, expectedRevision=1), status=4)
        self.pipe("handoff-confirm", consent, actor=self.login(self.address, "member"), status=3)
        result = self.pipe("handoff-cancel", ref)
        self.assertEqual(result["state"], "cancelled")
        fresh = self.pipe("handoff-preview", dict(body, expectedRevision=result["revision"]))
        self.pipe("handoff-confirm", dict(consent, expectedRevision=fresh["revision"]), status=4)
        self.pipe("handoff-confirm", dict(consent, expectedRevision=fresh["revision"],
                                          previewId=fresh["previewId"]), status=4)
        with closing(sqlite3.connect(self.db)) as db:
            self.assertEqual(db.execute("SELECT count(*) FROM handoff_attempts").fetchone(), (0,))

    @contextmanager
    def dropped_ack(self, account="member"):
        from http.client import HTTPConnection

        upstream = self.address
        actions = []

        class Handler(BaseHTTPRequestHandler):
            def log_message(self, *args):
                pass

            def do_GET(self):
                size = int(self.headers.get("Content-Length", 0))
                headers = {k: v for k, v in self.headers.items() if k.lower() != "host"}
                with closing(HTTPConnection(*upstream, timeout=4)) as client:
                    client.request(self.command, self.path, self.rfile.read(size) if size else None, headers)
                    response = client.getresponse()
                    data = response.read()
                    if self.path.endswith("/commands") or self.command in ("PATCH", "PUT"):
                        actions.append("submit")
                        self.close_connection = True
                        return
                    if "/commands/" in self.path:
                        actions.append("read")
                        if self.path.endswith("/bad-receipt"):
                            item = json.loads(data)
                            item["attempt"]["bindingId"] = "0" * 32
                            data = json.dumps(item).encode()
                    self.send_response(response.status)
                    self.end_headers()
                    self.wfile.write(data)

            do_POST = do_PATCH = do_PUT = do_GET

        with HTTPServer(("127.0.0.1", 0), Handler) as fixture:
            loop = threading.Thread(target=fixture.serve_forever, kwargs=dict(poll_interval=0.02))
            loop.start()
            try:
                self.connect_client(fixture.server_address, self.server, account)
                self.identity = self.server + "/{}@{}:{}".format(account, *fixture.server_address)
                yield actions
            finally:
                fixture.shutdown()
                loop.join(timeout=3)

    def test_handoff_dropped_ack(self):
        body = self.handoff_setup()
        upstream = self.address
        with self.dropped_ack() as actions:
            for key, target, code in [("recover", "mock-alt", 0), ("bad-receipt", "mock", 6)]:
                state = self.request(upstream, "sessions/" + self.session + "/snapshot", 200, self.member)[0]
                draft = dict(body, expectedRevision=state["revision"], targetProfileId=target)
                held = self.pipe("handoff-preview", draft)
                result = self.pipe("handoff-confirm", dict(sessionId=self.session, requestId=key,
                                   expectedRevision=held["revision"], previewId=held["previewId"],
                                   confirmDigest=held["confirmDigest"]), status=code)
                self.assertEqual(result["state"], "unknown" if code else "completed")
                self.assertEqual(result["requestId"], key)
        self.assertEqual(actions, ["submit", "read"] * 2)
        with closing(sqlite3.connect(self.db)) as db:
            self.assertEqual(db.execute("SELECT count(*) FROM handoff_attempts").fetchone(), (2,))

    def test_handoff_failure_and_uncertainty(self):
        body = self.handoff_setup()
        for action, code, expected in [("reject", 1, "failed"), ("lose-reply", 6, "unknown")]:
            self.address = self.restart("--project-root", self.parent, "--mock-handoff", action)
            self.bind()
            path = f"sessions/{self.session}/snapshot"
            state = self.request(self.address, path, 200, self.member)[0]
            held = self.pipe("handoff-preview", dict(body, expectedRevision=state["revision"]))
            key = dict(sessionId=self.session, requestId=action)
            request = dict(key, expectedRevision=held["revision"], previewId=held["previewId"],
                           confirmDigest=held["confirmDigest"])
            result = self.pipe("handoff-confirm", request, status=code)
            self.assertEqual(result["state"], expected)
            self.assertEqual(self.pipe("watch", key, status=code), result)
            self.pipe("handoff-confirm", request, status=4)
            current = self.request(self.address, path, 200, self.member)[0]
            self.assertEqual(state["binding"], current["binding"])
        with closing(sqlite3.connect(self.db)) as db:
            self.assertEqual(db.execute("SELECT count(*) FROM handoff_attempts").fetchone(), (2,))

    def test_handoff_invalidated_input(self):
        body = self.handoff_setup()
        for bad in [dict(mode="Empty", references=["note.txt"]), dict(mode="Full", selection=[]),
                    dict(mode={"Empty": None}), dict(mode="Full", selection=["1", "1"]),
                    dict(firstMessage=None), dict(yes=True)]:
            self.pipe("handoff-preview", dict(body, **bad), status=2)
        self.pipe("handoff-preview", dict(body, mode="Full", selection=["missing"]), status=4)
        self.pipe("handoff-preview", dict(body, summary="x" * 7000), status=5)
        path = self.parent / "timeline" / "note.txt"
        path.write_bytes(b"project")
        held = self.pipe("handoff-preview", dict(body, references=["note.txt"]))
        path.write_bytes(b"changed")
        request = dict(sessionId=self.session, expectedRevision=held["revision"], requestId="file",
                       previewId=held["previewId"], confirmDigest=held["confirmDigest"])
        self.pipe("handoff-confirm", request, status=4)
        self.request(self.address, "auth/logout", 204, self.member, b"")
        self.pipe("handoff-confirm", request, status=3)
        with closing(sqlite3.connect(self.db)) as db:
            self.assertEqual(db.execute("SELECT count(*) FROM handoff_attempts").fetchone(), (0,))

    def test_input_review(self):
        path = self.parent / "timeline" / "same.txt"
        path.write_bytes(b"project")
        body = dict(sessionId=self.session, requestId="review-files", projectPath="same.txt",
                    localName="same.txt", localData=base64.b64encode(b"private-prompt").decode())
        first = self.pipe("files", body)
        self.assertEqual(first["state"], "preview")
        self.assertEqual(first["model"], "deterministic")
        self.assertEqual([(p["source"], p["name"], p["size"]) for p in first["files"]],
                         [("local", "same.txt", 14), ("project", "same.txt", 7)])
        confirm = dict(body, confirmDigest=first["digest"])
        path.write_bytes(b"changed")
        self.pipe("files", confirm, status=4)
        self.pipe("files", dict(body, localName="../bad"), status=2)
        self.pipe("files", dict(body, localData="AA==", overrides=dict(model="compact")), status=5)
        self.pipe("files", dict(body, localPath="untrusted"), status=2)
        self.pipe("files", dict(body, confirmDigest=None), status=2)
        with closing(sqlite3.connect(self.db)) as db:
            self.assertEqual(db.execute("SELECT count(*) FROM attachments").fetchone(), (0,))
        fresh = self.pipe("files", body)
        confirmed = dict(body, confirmDigest=fresh["digest"])
        self.pipe("files", dict(confirmed, localData="AA=="), status=4)
        result = self.pipe("files", confirmed)
        self.assertEqual(result["state"], "verified")
        self.assertEqual(result["files"], fresh["files"])
        self.assertEqual(result, self.pipe("files", confirmed))
        self.assertNotIn(body["localData"], json.dumps(result))
        with closing(sqlite3.connect(self.db)) as db:
            self.assertEqual(db.execute("SELECT name,size FROM attachments").fetchall(), [("same.txt", 14)])
            self.assertEqual(db.execute("SELECT count(*) FROM commands").fetchone(), (0,))

    def test_input_upload_limits_and_uncertain_verification(self):
        size = 256 * 1024
        body = dict(sessionId=self.session, requestId="large", localName="large.txt",
                    localData=base64.b64encode(b"x" * size).decode())
        self.pipe("files", dict(body, localData=base64.b64encode(b"x" * (size + 1)).decode()), status=2)
        self.pipe("files", dict(body, localData="!"), status=2)
        self.pipe("files", dict(body, overrides=[]), status=2)
        self.pipe("files", body, wait=True, status=2)
        first = self.pipe("files", body)
        self.assertEqual(first["files"][0]["size"], size)
        with closing(sqlite3.connect(self.db)) as db:
            db.execute("""CREATE TRIGGER change_target AFTER INSERT ON attachments BEGIN
                UPDATE sessions SET revision=revision+1 WHERE session_id=NEW.session_id;
                END""")
        result = self.pipe("files", dict(body, confirmDigest=first["digest"]), status=6)
        self.assertEqual(result, dict(state="unknown", sessionId=self.session, requestId="large"))
        with closing(sqlite3.connect(self.db)) as db:
            self.assertEqual(db.execute("SELECT size FROM attachments").fetchall(), [(size,)])
        self.pipe("files", dict(body, confirmDigest=first["digest"]), status=4)
        changed = dict(body, localData="eA==")
        fresh = self.pipe("files", changed)
        self.pipe("files", dict(changed, confirmDigest=fresh["digest"]), status=4)
        self.membership(self.project, "member", "view", 2, "revoke")
        self.pipe("files", dict(changed, confirmDigest=fresh["digest"]), status=3)

    def test_input_local_review_belongs_to_original_login(self):
        body = dict(sessionId=self.session, requestId="device", localName="same.txt", localData="eA==")
        first = self.pipe("files", body)
        other = self.login(self.address, "member")
        confirm = dict(body, confirmDigest=first["digest"])
        self.pipe("files", confirm, actor=other, status=4)
        with closing(sqlite3.connect(self.db)) as db:
            self.assertEqual(db.execute("SELECT count(*) FROM attachments").fetchone(), (0,))
        self.assertEqual(self.pipe("files", confirm)["state"], "verified")

    def test_input_reference_returns_only_the_reviewed_digest(self):
        path = self.parent / "timeline" / "same.txt"
        path.write_bytes(b"project")
        prefix = "sessions/" + self.session
        responses = {route: self.request(self.address, route, 200, self.member, body)[0]
                     for route, body in (("server", None), (prefix + "/snapshot", None),
                                         (prefix + "/parameters", dict(overrides={})))}
        route = prefix + "/inputs/preflight"
        parts = dict(parts=[dict(type="file_reference", path="same.txt")])
        first = self.request(self.address, route, 200, self.member, parts)[0]
        path.rename(path.with_name("previous"))
        path.write_bytes(b"project")
        second = self.request(self.address, route, 200, self.member, parts)[0]
        self.assertNotEqual(first["digest"], second["digest"])
        self.assertEqual(first["parts"], second["parts"])
        verified = []

        class Replacement(BaseHTTPRequestHandler):
            def log_message(self, *args):
                pass

            def do_GET(self):
                name = self.path.removeprefix("/api/v1/")
                if name == "auth/target":
                    self.send_response(204)
                    self.end_headers()
                    return
                if name == route:
                    request = json.loads(self.rfile.read(int(self.headers["Content-Length"])))
                    value = first if not verified else second
                    if "expectedDigest" in request:
                        verified.append(request["expectedDigest"])
                        value = dict(value, state="verified")
                else:
                    value = responses[name]
                self.send_response(200)
                self.end_headers()
                self.wfile.write(json.dumps(value).encode())

            do_POST = do_GET

        with HTTPServer(("127.0.0.1", 0), Replacement) as fixture:
            loop = threading.Thread(target=fixture.serve_forever, kwargs=dict(poll_interval=0.02))
            loop.start()
            try:
                self.connect_client(fixture.server_address, self.server)
                self.identity = self.server + "/member@{}:{}".format(*fixture.server_address)
                actor = {"Authorization": "Bearer synthetic"}
                body = dict(sessionId=self.session, requestId="review", projectPath="same.txt")
                review = self.pipe("files", body, actor=actor)
                result = self.pipe("files", dict(body, confirmDigest=review["digest"]), actor=actor)
            finally:
                fixture.shutdown()
                loop.join(timeout=3)
        self.assertEqual(result["selectionDigest"], first["digest"])
        self.assertEqual(verified, [first["digest"]])

    def test_input_native(self):
        catalog = self.pipe("catalog", dict(sessionId=self.session))
        self.assertIn("/status", [entry["name"] for entry in catalog["entries"]])
        query = dict(sessionId=self.session, requestId="native", bindingId=catalog["bindingId"],
                     expectedRevision=catalog["revision"], command="/status")
        self.pipe("native", dict(query, command="/status extra"), status=2)
        self.pipe("native", dict(query, expectedRevision=0), status=4)
        self.pipe("native", dict(query, bindingId="0"*32), status=4)
        result = self.pipe("native", query)
        self.assertEqual(result["bindingId"], catalog["bindingId"])
        self.assertEqual(result["requestId"], query["requestId"])
        self.assertEqual(result["result"], dict(model="deterministic", reasoning="low"))
        self.membership(self.project, "member", "view", 2, "revoke")
        self.pipe("native", query, status=3)

    def test_one_turn_settings(self):
        body = dict(sessionId=self.session, requestId="options", expectedRevision=1, text="private-prompt")
        for bad in [[], ["compact", "high"], dict(secret="private-prompt"), None, dict(model=None), dict(reasoning="private-prompt")]:
            self.pipe("send", dict(body, overrides=bad), status=2)
        result = self.pipe("send", dict(body, overrides=dict(model="compact", reasoning="high")), wait=True)
        self.assertEqual(result["state"], "completed")
        path = "sessions/" + self.session
        snap = self.request(self.address, path + "/snapshot", 200, self.member)[0]
        self.assertEqual(snap["recentItems"][-1]["text"], "Mock deep OK.")
        default = self.request(self.address, path + "/parameters", 200, self.member, dict(overrides={}))[0]
        self.assertEqual((default["model"], default["reasoning"]), ("deterministic", "low"))

    def test_redirected_workflow(self):
        created = self.pipe("create", dict(workspaceId=self.project["workspaceId"], profileId="mock",
                                           requestId="script-create"))
        self.assertEqual(created["state"], "created")
        session = created["sessionId"]
        key = dict(sessionId=session, requestId="script-send")
        send = dict(key, expectedRevision=created["revision"], text="private-prompt\n中文")
        accepted = self.pipe("send", send)
        self.assertEqual(accepted["state"], "accepted")
        self.assertEqual(self.pipe("send", send), accepted)
        self.assertEqual(self.pipe("watch", key, wait=True)["state"], "completed")
        snap = self.request(self.address, "sessions/" + session + "/snapshot", 200, self.member)[0]
        self.assertEqual(len(snap["recentItems"]), 2)
        second = self.pipe("send", dict(send, requestId="next", expectedRevision=snap["revision"]))
        cancel = dict(sessionId=session, requestId="stop", turnId=second["turnId"],
                      expectedRevision=second["revision"])
        self.assertEqual(self.pipe("interrupt", cancel, wait=True)["state"], "interrupted")
        self.assertEqual(self.pipe("watch", dict(key, requestId="next"))["state"], "interrupted")
        self.pipe("send", dict(send, text="changed"), status=4)

    def test_script_selection_and_revocation(self):
        body = dict(sessionId=self.session, requestId="read")
        create = dict(workspaceId=self.project["workspaceId"], profileId="mock")
        def admin_sessions():
            return self.request(self.address, "sessions", 200, self.admin)[0]["items"]

        self.assertEqual(admin_sessions(), [])
        self.pipe("create", dict(create, requestId="admin-create"), status=3, actor=self.admin)
        self.assertEqual(admin_sessions(), [])
        # The supplied account can create this private session. The script
        # must have rejected the mismatched selection before the write.
        created = self.request(self.address, "sessions", 201,
                               {**self.admin, "Idempotency-Key": "admin-create"}, create)[0]
        listed = admin_sessions()
        self.assertEqual(len(listed), 1)
        self.assertEqual({key: value for key, value in listed[0].items() if key != "updatedAt"}, created)
        self.assertIsInstance(listed[0].get("updatedAt"), int)
        self.pipe("watch", body, status=4, identity="wrong-target")
        self.pipe("watch", dict(body, requestId=".."), status=2)
        self.pipe("watch", dict(body, secret="private-prompt"), status=2)
        self.pipe("send", dict(body, expectedRevision=1, text="private-prompt"), wait=True)
        receipt = self.pipe("watch", body)
        self.assertEqual(receipt["state"], "completed")
        self.request(self.address, "auth/logout", 204, self.member, b"")
        self.pipe("watch", body, status=3)
        other = self.login(self.address, "member")
        self.assertEqual(self.pipe("watch", body, actor=other), receipt)

    def test_dropped_ack_is_never_replayed(self):
        posts = []

        class Handler(BaseHTTPRequestHandler):
            def log_message(self, *args):
                pass

            def do_GET(self):
                self.send_response(204 if self.path == "/api/v1/auth/target" else 400)
                self.end_headers()

            def do_POST(self):
                self.rfile.read(int(self.headers.get("Content-Length", 0)))
                posts.append(self.path)
                self.close_connection = True

        with HTTPServer(("127.0.0.1", 0), Handler) as fixture:
            loop = threading.Thread(target=fixture.serve_forever, kwargs=dict(poll_interval=0.02))
            loop.start()
            try:
                self.connect_client(fixture.server_address, "d" * 32)
                self.identity = "d" * 32 + "/member@{}:{}".format(*fixture.server_address)
                request = dict(sessionId=self.session, requestId="dropped", expectedRevision=1,
                               text="private-prompt")
                actor = {"Authorization": "Bearer synthetic"}
                result = self.pipe("send", request, wait=True, status=6, actor=actor)
                self.assertEqual(result["state"], "unknown")
                self.assertEqual(result["requestId"], "dropped")
            finally:
                fixture.shutdown()
                loop.join(timeout=3)
        self.assertEqual(posts, [self.path.replace("sessions/", "/api/v1/sessions/")])

    def test_wait_on_send(self):
        body = dict(sessionId=self.session, requestId="wait", expectedRevision=1, text="private-prompt")
        self.assertEqual(self.pipe("send", body, wait=True)["state"], "completed")

    def test_unknown_after_restart(self):
        key = dict(sessionId=self.session, requestId="in-flight")
        self.pipe("send", dict(key, expectedRevision=1, text="private-prompt"))
        deadline = time.monotonic() + 4
        while True:
            view = self.request(self.address, "sessions/" + self.session + "/snapshot", 200, self.member)[0]
            if view["activeTurn"] and view["activeTurn"]["state"] == "running":
                break
            self.assertLess(time.monotonic(), deadline)
            time.sleep(0.01)
        self.address = self.restart()
        self.bind()
        unknown = self.pipe("watch", key, status=6, wait=True)
        self.assertEqual(unknown["state"], "unknown")
        self.assertEqual(unknown["attemptId"], view["dispatches"][0]["attemptId"])

        target = dict(sessionId=self.session, attemptId=unknown["attemptId"])
        review = self.pipe("inspect", target, status=6)
        self.assertEqual(review, self.pipe("inspect", dict(sessionId=self.session), status=6))
        self.assertEqual(review["operation"], "turn.start")
        self.assertEqual(review["attemptId"], target["attemptId"])
        self.assertEqual(review["turnId"], unknown["turnId"])
        self.assertIn("may have run", review["risk"])
        self.assertEqual(review["events"][-1], dict(seq=review["throughSeq"], type="dispatch.unknown"))
        close = dict(target, requestId="close", expectedRevision=review["revision"],
                     epoch=review["epoch"], throughSeq=review["throughSeq"],
                     decision="closeWithoutRetry", acknowledgeRisk=True)
        for change in [dict(yes=True), dict(acknowledgeRisk=False), dict(decision="retry")]:
            self.pipe("resolve", dict(close, **change), status=2)
        self.pipe("resolve", dict(target, yes=True), status=2)
        for change in [dict(attemptId="0"*32), dict(expectedRevision=1), dict(epoch="old"),
                       dict(throughSeq=0)]:
            self.pipe("resolve", dict(close, **change), status=4)
        with closing(sqlite3.connect(self.db)) as db, db:
            db.execute("UPDATE native_leases SET holder=randomblob(16),binding_id=(SELECT binding_id FROM bindings)")
        self.pipe("resolve", close, status=4)
        self.assertEqual(review, self.pipe("inspect", target, status=6))
        with closing(sqlite3.connect(self.db)) as db, db:
            self.assertEqual(db.execute("SELECT count(*) FROM dispatch_resolutions").fetchone(), (0,))
            db.execute("UPDATE native_leases SET holder=NULL,binding_id=NULL")
        self.membership(self.project, "member", "view", 2, "downgrade")
        self.pipe("inspect", target, status=3)
        self.pipe("resolve", close, status=3)
        with closing(sqlite3.connect(self.db)) as db:
            self.assertEqual(db.execute("SELECT count(*) FROM dispatch_resolutions").fetchone(), (0,))
        self.membership(self.project, "member", "execute", 3, "restore")
        result = self.pipe("resolve", close)
        self.assertEqual(result["state"], "closed")
        self.assertEqual(result["originalOutcome"], "unknown")
        self.assertEqual(result["attemptId"], unknown["attemptId"])
        self.assertEqual(self.pipe("watch", key, status=6)["state"], "unknown")
        self.pipe("resolve", dict(close, requestId="other"), status=4)
        with closing(sqlite3.connect(self.db)) as db:
            self.assertEqual(db.execute("SELECT count(*) FROM dispatch_attempts").fetchone(), (1,))
            self.assertEqual(db.execute("SELECT risk_confirmed FROM dispatch_resolutions").fetchall(), [(1,)])


class AdministrationScriptTests(test_session_client.Device, unittest.TestCase):
    base = test_administration.AdministrationTests
    account_ids = base.account_ids
    instance = base.instance
    request = base.request
    login = base.login
    get = base.get
    proof = base.proof
    register = base.register
    dropped_ack = ScriptTests.dropped_ack

    def setUp(self):
        self.base.setUp(self)
        self.select("admin")

    def select(self, name):
        self.connect_client(self.address, self.server, name)
        self.identity = self.server + "/{}@{}:{}".format(name, *self.address)
        self.actor = self.admin if name == "admin" else self.viewer

    def command(self, op, body, status=0, **kwargs):
        return ScriptTests.pipe(self, op, body, actor=self.actor, status=status, **kwargs)

    def recent(self, purpose):
        return self.proof(purpose, self.actor)["X-Recent-Auth"]

    def test_execution_policy(self):
        (self.parent / "shared").mkdir()
        project = self.register("shared", "new")
        route = f"projects/{project['id']}/profiles"
        original = self.get(route)
        marker = "private-prompt"
        settings = dict(name="Fixture", executable="mock", environment="standard", model="compact")
        for key in ("executable", "environment"):
            headers = {**self.admin, "Idempotency-Key": key}
            denied, _ = self.request(self.address, route + "/mock-alt", 400, headers,
                                     {**settings, key: marker}, method="PUT")
            self.assertFalse(marker in json.dumps(denied))
        self.assertEqual(self.get(route), original)
        self.command("create", dict(workspaceId=project["workspaceId"], profileId=marker,
                                    requestId="absent"), status=3)
        self.assertEqual(self.get("sessions")["items"], [])
        self.assertFalse(marker in json.dumps(self.get("audit")))
        with closing(sqlite3.connect(self.db)) as db:
            self.assertEqual(db.execute("SELECT count(*) FROM dispatch_attempts").fetchone(), (0,))
        errors = test_server.ServerTests.stop(self, self.server_process)
        self.assertFalse(marker.encode() in errors)

    def test_automation_redirects(self):
        import tempfile

        def invoke(args, stdin, status):
            with tempfile.TemporaryFile(dir=os.environ["TMP"]) as output:
                proc = subprocess.run([test_session_client.CLI, *args], env=self.env,
                                      stdin=stdin, stdout=output, stderr=subprocess.PIPE,
                                      start_new_session=True, timeout=6)
                output.seek(0)
                data = output.read()
            self.assertEqual(proc.returncode, status)
            self.assertEqual(bool(proc.stderr), bool(status))
            for value in (data, proc.stderr):
                self.assertFalse(any(marker in value for marker in
                                     [b"\x1b", b"private-prompt", b"Password:", b"accessToken", b"recentAuth"]))
            if status:
                self.assertFalse(data)
                return
            self.assertEqual(len(data.splitlines()), 1)
            return json.loads(data)

        # Never put a live token in a file. Redirect malformed input and EOF.
        with tempfile.TemporaryFile(dir=os.environ["TMP"]) as source:
            source.write(b'{"identity":"private-prompt","accessToken":"private-prompt","request":')
            source.seek(0)
            invoke(["script", "approval-respond"], source, 2)
            invoke(["script", "user-disable"], source, 2)
            state = invoke(["connection", "list", "--json"], source, 0)
            self.assertEqual(state["selected"], "local")
            self.assertEqual(state["connections"][0]["identity"], self.identity)
            self.assertEqual(invoke(["connection", "list", "--json"], subprocess.DEVNULL, 0), state)
            invoke(["connection", "use", "local", "--confirm", "private-prompt", "--json"], source, 4)
            if os.name == "posix":
                invoke(["user", "list", "--json"], source, 5)
        self.assertEqual(self.command("user-list", {}), self.get("users"))

    @unittest.skipUnless(os.name == "posix", "requires a Unix controlling terminal")
    def test_automation_corpus(self):
        (self.parent / "shared").mkdir()
        project = self.register("shared", "new")
        pid, workspace = project["id"], project["workspaceId"]
        created = self.call("save", pid, "mock-alt", "--name", "Alternate", "--model", "compact",
                            "--environment", "alternate", "--key", "save", group="profile")
        self.call("create", "--workspace", workspace, "--profile", "mock", "--key", "new")
        cases = [
            ("/projects", "project", ["list"]),
            ("/projects/{id}/profiles", "profile", ["list", pid]),
            ("/sessions", "session", ["list"]),
            ("/notifications", "notifications", ["list"]),
            ("/workspaces/{id}/tree", "file", ["tree", workspace]),
            ("/settings", "settings", []),
            ("/users", "user", ["list"]),
            ("/projects/{id}/members", "member", ["list", pid]),
            ("/users/{userId}/devices", "device", ["list", self.member_id]),
            ("/audit", "audit", ["list"]),
        ]
        results = {}
        for path, group, args in cases:
            with self.subTest(group=group):
                value = self.call(*args, group=group)
                self.assertIsInstance(value["items"], dict if group == "settings" else list)
                self.assertFalse(any(key in json.dumps(value) for key in
                                     ["recentAuth", "passwordHash", "Type yes:", "private-prompt"]))
                results[group] = value
                if OPENAPI:
                    check_response(path, value)
        self.assertEqual(results["profile"], dict(items=[dict(id="mock", adapter="mock", revision=1,
                          models=["deterministic"], available=True, fixture=False, remedy=None), created],
                          nextCursor=None))
        self.assertEqual((created["adapter"], created["executable"]), ("mock", "mock"))
        for group, op, request in [("settings", "settings", {}), ("user", "user-list", {}),
                                   ("device", "device-list", dict(userId=self.member_id)),
                                   ("member", "member-list", dict(projectId=pid)),
                                   ("file", "review", dict(target=workspace, query=dict(kind="tree", path="")))]:
            self.assertEqual(results[group], self.command(op, request))
        self.select("peer")
        self.call("list", group="user", status=3)
        self.command("user-list", {}, 3)

    @unittest.skipUnless(os.name == "posix", "requires a Unix controlling terminal")
    def test_automation_confirmation(self):
        (self.parent / "shared").mkdir()
        pid = self.register("shared", "new")["id"]
        args = ("grant", pid, self.member_id, "execute", "1")
        before = self.command("member-list", dict(projectId=pid))
        self.call(*args, group="member", confirm="\x04", status=5)
        self.assertEqual(before, self.command("member-list", dict(projectId=pid)))
        with self.dropped_ack("admin") as observations:
            diagnostic = self.call(*args, group="member", confirm="yes", status=5)
            self.assertIn(b"outcome unknown", diagnostic)
        self.assertEqual(observations, ["submit"])
        self.select("admin")
        confirmed = self.command("member-list", dict(projectId=pid))
        self.assertEqual(confirmed["items"], [dict(userId=self.member_id, scope="execute")])
        self.assertEqual(confirmed["aclRevision"], 2)
        self.call(*args, group="member", confirm="yes", status=4)
        self.assertEqual(confirmed, self.command("member-list", dict(projectId=pid)))

    def test_directory_and_proof(self):
        before = self.command("user-list", {})
        self.assertEqual(before, self.get("users"))
        page = self.command("user-list", dict(cursor=self.member_id))
        self.assertEqual(page["items"], before["items"][2:])
        self.command("user-list", dict(cursor="bad&extra"), 2)
        self.command("audit", dict(cursor="bad"), 2)
        self.command("user-list", {}, 2, wait=True)
        role = dict(userId=self.member_id, role="Viewer", expectedRevision=1, requestId="role", confirm=True)
        self.command("user-role", role, 2)
        self.command("user-list", {}, 4, identity=self.identity + "-other")
        self.command("device-list", {}, 2)
        self.command("member-list", dict(projectId="../users"), 2)
        self.command("user-role", dict(role, recentAuth=self.recent("settings")), 3)
        proof = self.recent("role")
        self.command("user-role", dict(role, recentAuth="1." + proof.split(".")[1]), 3)
        role["recentAuth"] = proof
        self.command("user-role", {k: v for k, v in role.items() if k != "confirm"}, 2)
        for extra in [dict(confirm=False), dict(role="Owner"), dict(expectedRevision=0),
                      dict(userId="../"), dict(password="private-prompt"), dict(requestId="a\rb")]:
            self.command("user-role", dict(role, **extra), 2)
        self.assertEqual(self.get("users"), before)
        self.assertEqual(self.command("user-role", role), dict(state="updated", requestId="role"))
        self.command("user-role", role)
        self.command("user-role", dict(role, role="Admin"), 4)
        self.command("user-role", dict(role, role="Member", requestId="again", expectedRevision=2), 3)
        self.assertEqual(self.get("users")["items"][1]["role"], "Viewer")
        disable = dict(userId=self.member_id, expectedRevision=2, requestId="stop",
                       recentAuth=self.recent("disable"), confirm=True)
        self.command("user-disable", disable)
        self.assertTrue(self.get("users")["items"][1]["disabled"])

    def test_viewer_denials_and_membership(self):
        (self.parent / "shared").mkdir()
        project = self.register("shared", "new")
        target = dict(projectId=project["id"])
        grant = dict(target, userId=self.member_id, expectedRevision=1, requestId="grant",
                     confirm=True, scope="execute")
        devices = dict(userId=self.member_id)
        login = self.command("device-list", devices)["items"][0]["loginId"]
        previous = self.get("users"), self.get("settings")
        proof = self.recent("role")
        self.select("peer")
        for op, body in [("user-list", {}), ("audit", {}), ("settings", {}),
                         ("device-list", devices), ("member-list", target), ("member-grant", grant),
                         ("user-role", dict(devices, role="Admin", expectedRevision=1, requestId="promote",
                                            confirm=True, recentAuth=proof)),
                         ("settings-update", dict(changes=dict(activeTurns=2), expectedRevision=1,
                                                  requestId="change", confirm=True, recentAuth=proof)),
                         ("device-revoke", dict(devices, loginId=login, requestId="revoke",
                                                recentAuth=self.recent("revokeDevice"), confirm=True))]:
            self.command(op, body, 3)
        self.assertEqual(previous, (self.get("users"), self.get("settings")))
        self.assertEqual(self.get("devices", self.member)["items"][0]["loginId"], login)
        own = self.command("device-list", dict(userId="self"))["items"][0]
        self.assertTrue(own["current"])
        self.command("device-revoke", dict(userId="self", loginId=own["loginId"], requestId="self",
                                          recentAuth=self.recent("revokeDevice"), confirm=True))
        self.command("device-list", dict(userId="self"), 3)
        self.select("admin")
        self.assertFalse(self.command("member-list", target)["items"])
        self.assertEqual(self.command("member-grant", grant)["aclRevision"], 2)
        view = self.command("member-list", target)
        self.assertEqual(view["items"], [dict(userId=self.member_id, scope="execute")])
        replace = dict(grant, requestId="replace", scope="view", expectedRevision=2)
        self.assertEqual(self.command("member-grant", replace)["aclRevision"], 3)
        view = self.command("member-list", target)
        self.assertEqual(view["items"], [dict(userId=self.member_id, scope="view")])
        remove = dict(target, userId=self.member_id, requestId="remove", confirm=True)
        self.command("member-remove", dict(remove, expectedRevision=1), 4)
        self.assertEqual(view, self.command("member-list", target))
        self.command("member-remove", dict(remove, expectedRevision=view["aclRevision"]))
        self.assertFalse(self.command("member-list", target)["items"])

    def test_devices_policy_and_audit(self):
        devices = dict(userId=self.member_id)
        login = self.command("device-list", devices)["items"][0]["loginId"]
        revoke = dict(devices, loginId=login, requestId="remote", confirm=True)
        self.command("device-revoke", dict(revoke, recentAuth=self.recent("disable")), 3)
        self.get("devices", self.member)
        self.command("device-revoke", dict(revoke, recentAuth=self.recent("revokeDevice")))
        self.get("devices", self.member, 401)
        save = dict(expectedRevision=1, requestId="save", confirm=True, changes=dict(activeTurns=2))
        self.command("settings-update", dict(save, recentAuth=self.recent("role")), 3)
        self.command("settings-update", dict(save, changes=dict(history=None), recentAuth=self.recent("settings")), 2)
        changed = self.command("settings-update", dict(save, recentAuth=self.recent("settings")))
        self.assertEqual(changed, self.command("settings", {}))
        self.assertEqual(changed["items"]["activeTurns"]["value"], 2)
        reset = dict(save, expectedRevision=2, requestId="reset", changes=dict(activeTurns=None))
        restored = self.command("settings-update", dict(reset, recentAuth=self.recent("settings")))
        self.assertEqual(restored["items"]["activeTurns"]["source"], "default")
        for _ in range(65):
            self.get("devices")
        first = self.command("audit", {})
        more = self.command("audit", dict(cursor=first["nextCursor"]))
        self.assertTrue(more["items"])
        self.assertFalse({r["eventId"] for r in first["items"]} & {r["eventId"] for r in more["items"]})
        for row in first["items"] + more["items"]:
            self.assertLessEqual(set(row), {"eventId", "recordedAt", "requestId", "serverId", "actorId",
                                           "action", "decision", "outcome", "reason", "deviceId",
                                           "clientKind", "targetId", "loginId", "projectId"})

    def test_dropped_role_ack(self):
        change = dict(userId=self.member_id, expectedRevision=1, requestId="change", confirm=True,
                      recentAuth=self.recent("role"), role="Viewer")
        with self.dropped_ack("admin") as actions:
            self.assertEqual(self.command("user-role", change, 6), dict(requestId="change", state="unknown"))
        self.assertEqual(actions, ["submit"])
        self.assertEqual(self.get("users")["items"][1]["role"], "Viewer")


if __name__ == "__main__":
    test_server.SERVER = Path(sys.argv.pop(1)).resolve()
    test_session_client.CLI = test_server.SERVER.with_name("yiwo" + test_server.SERVER.suffix)
    if len(sys.argv) > 2 and sys.argv[1] == "--protocol-dir":
        sys.argv.pop(1)
        OPENAPI = Path(sys.argv.pop(1)).resolve()
    unittest.main()
