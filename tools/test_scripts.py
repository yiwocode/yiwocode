"""Noninteractive command routing using only synthetic stdin and disposable devices."""

from contextlib import closing
import base64
import hashlib
import sqlite3
from http.server import BaseHTTPRequestHandler, HTTPServer
import threading
import json
from pathlib import Path
import subprocess
import sys
import time
import unittest

import test_server
import test_session_client
import test_subscriptions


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

    def pipe(self, op, request, *, status=0, wait=False, actor=None, identity=None):
        token = (actor or self.member)["Authorization"].split()[1]
        data = json.dumps(dict(identity=identity or self.identity, accessToken=token, request=request))
        args = [test_session_client.CLI, "script", op]
        if wait:
            args.append("--wait")
        proc = subprocess.run(args, env=self.env, input=data.encode(), capture_output=True, timeout=12)
        for marker in [token.encode(), b"private-prompt", b"\x1b", b"accessToken"]:
            self.assertFalse(marker in proc.stdout + proc.stderr)
        self.assertEqual(proc.returncode, status, proc.stderr)
        if status in (2, 3, 4, 5):
            self.assertFalse(proc.stdout)
            self.assertTrue(proc.stderr)
            return
        self.assertEqual(len(proc.stdout.splitlines()), 1)
        return json.loads(proc.stdout)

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

    def test_handoff_dropped_ack(self):
        from http.client import HTTPConnection

        body = self.handoff_setup()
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
                    if self.path.endswith("/commands"):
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

            do_POST = do_GET

        with HTTPServer(("127.0.0.1", 0), Handler) as fixture:
            loop = threading.Thread(target=fixture.serve_forever, kwargs=dict(poll_interval=0.02))
            loop.start()
            try:
                self.connect_client(fixture.server_address, self.server)
                self.identity = self.server + "/member@{}:{}".format(*fixture.server_address)
                for key, target, code in [("recover", "mock-alt", 0), ("bad-receipt", "mock", 6)]:
                    state = self.request(upstream, "sessions/" + self.session + "/snapshot", 200, self.member)[0]
                    draft = dict(body, expectedRevision=state["revision"], targetProfileId=target)
                    held = self.pipe("handoff-preview", draft)
                    result = self.pipe("handoff-confirm", dict(sessionId=self.session, requestId=key,
                                       expectedRevision=held["revision"], previewId=held["previewId"],
                                       confirmDigest=held["confirmDigest"]), status=code)
                    self.assertEqual(result["state"], "unknown" if code else "completed")
                    self.assertEqual(result["requestId"], key)
            finally:
                fixture.shutdown()
                loop.join(timeout=3)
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
        self.assertEqual(admin_sessions(), [created])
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


if __name__ == "__main__":
    test_server.SERVER = Path(sys.argv.pop(1)).resolve()
    test_session_client.CLI = test_server.SERVER.with_name("yiwo" + test_server.SERVER.suffix)
    unittest.main()
