"""Live replay against disposable stores with a controlled concurrent writer."""

from concurrent.futures import ThreadPoolExecutor
from contextlib import closing
import base64
import hashlib
import json
import os
import threading
import sqlite3
from pathlib import Path
import sys
import unittest

import test_projects
import test_server
import test_socket
from test_socket import Socket


class SubscriptionTests(unittest.TestCase):
    login = test_socket.SocketTests.login
    instance = test_socket.SocketTests.instance
    request = test_socket.SocketTests.request
    ticket = test_socket.SocketTests.ticket
    register = test_projects.ProjectTests.register
    membership = test_projects.ProjectTests.membership

    def setUp(self):
        test_socket.SocketTests.setUp(self)
        (self.parent / "timeline").mkdir()
        self.project = self.register("timeline", "create")
        self.membership(self.project, "member", "execute", 1, "grant")
        self.session = self.request(self.address, "sessions", 201, {**self.member, "Idempotency-Key": "new"},
                                    dict(workspaceId=self.project["workspaceId"], profileId="mock"))[0]["id"]
        self.subscribe = dict(type="session.subscribe", sessionId=self.session, epoch="initial", afterSeq=0)
        self.command = dict(version=1, kind="command", sessionId=self.session, id="send",
                            type="turn.start", expectedRevision=1,
                            payload={"content": [{"type": "text", "text": "synthetic"}]})
        self.path = "sessions/" + self.session + "/commands"

    def connect(self, actor):
        client = Socket(self, self.address)
        self.assertEqual(client.auth(self.ticket(actor))["type"], "auth.authenticated")
        return client

    @staticmethod
    def attachment(name, data, media="text/plain"):
        return dict(name=name, mediaType=media, size=len(data), sha256=hashlib.sha256(data).hexdigest(),
                    data=base64.b64encode(data).decode())

    def test_attachment_reader_version_lookup_and_cleanup(self):
        path = f"sessions/{self.session}/attachments"
        key = "upload-once"
        headers = {**self.member, "Idempotency-Key": key}
        body = self.attachment("same.txt", b"private input")
        grant = f"sessions/{self.session}/members/first"
        self.request(self.address, grant, 200, {**self.member, "If-Match": '"1"', "Idempotency-Key": "view"},
                     dict(scope="view", approve=False), method="PUT")
        self.request(self.address, path, 409, headers, dict(body, aclRevision=1))
        lookup = path + "/lookup"
        self.request(self.address, lookup, 404, self.member, dict(key=key))
        uploaded = self.request(self.address, path, 201, headers, dict(body, aclRevision=2))[0]
        self.assertEqual(uploaded, self.request(self.address, lookup, 200, self.member, dict(key=key))[0])
        target = path + "/" + uploaded["attachmentId"]
        self.request(self.address, lookup, 404, self.admin, dict(key=key))
        self.request(self.address, target, 404, self.admin, method="DELETE")
        self.assertEqual(self.request(self.address, target+"?offset=0", 200, self.admin)[0]["data"], body["data"])
        self.request(self.address, grant, 204, {**self.member, "If-Match": '"2"', "Idempotency-Key": "stop"}, method="DELETE")
        self.request(self.address, target+"?offset=0", 404, self.admin)
        self.request(self.address, target, 204, self.member, method="DELETE")
        self.request(self.address, lookup, 404, self.member, dict(key=key))
        self.request(self.address, path, 409, headers, dict(body, aclRevision=3))

    def test_attachment_pages_and_revocation(self):
        path = f"sessions/{self.session}/attachments"
        png = base64.b64decode("iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAQAAAC1HAwCAAAAC0lEQVR42mNk+A8AAQUBAScY42YAAAAASUVORK5CYII=")
        for bad in (png[:-1], png[:-1]+bytes([png[-1]^1]), png+b"extra"):
            self.request(self.address, path, 400, {**self.member, "Idempotency-Key": "png"},
                         self.attachment("broken.png", bad, "image/png"))
        files = [self.attachment("message.txt", b"synthetic"),
                 self.attachment("pixel.png", png, "image/png"),
                 self.attachment("data.bin", bytes(range(256))*1024, "application/octet-stream")]
        ids = []
        for i, body in enumerate(files):
            headers = {**self.member, "Idempotency-Key": f"upload-{i}"}
            item = self.request(self.address, path, 201, headers, body)[0]
            self.assertEqual(item, self.request(self.address, path, 201, headers, body)[0])
            self.request(self.address, path, 409, headers, dict(body, name="other"+body["name"]))
            ids.append(item["attachmentId"])
            self.assertEqual(item, dict(sessionId=self.session, attachmentId=ids[-1], state="ready",
                                        **{k: v for k, v in body.items() if k != "data"}))
        self.assertEqual(len(set(ids)), len(files))
        self.address = self.restart()
        for aid, body in zip(ids, files):
            buf = bytearray()
            while len(buf) < body["size"]:
                page = self.request(self.address, f"{path}/{aid}?offset={len(buf)}", 200, self.member)[0]
                self.assertEqual(page["attachmentId"], aid)
                self.assertEqual(page["sessionId"], self.session)
                self.assertEqual(page["sha256"], body["sha256"])
                self.assertEqual(page["offset"], len(buf))
                chunk = base64.b64decode(page["data"], validate=True)
                self.assertEqual(len(chunk), min(8192, body["size"]-len(buf)))
                buf.extend(chunk)
            self.assertEqual(hashlib.sha256(buf).hexdigest(), body["sha256"])
        first = f"{path}/{ids[-1]}?offset=0"
        second = f"{path}/{ids[-1]}?offset=8192"
        for offset in ("1", "-1", "8192&offset=0", "262144", "18446744073709551615"):
            self.request(self.address, f"{path}/{ids[-1]}?offset={offset}", 400, self.member)
        self.request(self.address, first, 404, self.admin)
        grant = f"sessions/{self.session}/members/first"
        self.request(self.address, grant, 200, {**self.member, "If-Match": '"1"', "Idempotency-Key": "share"},
                     dict(scope="view", approve=False), method="PUT")
        self.request(self.address, path, 404, {**self.admin, "Idempotency-Key": "viewer"}, files[0])
        self.request(self.address, first, 200, self.admin)
        foreign = self.request(self.address, "sessions", 201, {**self.member, "Idempotency-Key": "private"},
                               dict(workspaceId=self.project["workspaceId"], profileId="mock"))[0]["id"]
        other = f"sessions/{foreign}/attachments"
        secret = self.request(self.address, other, 201, {**self.member, "Idempotency-Key": "upload-0"}, files[0])[0]
        for base in (path, other):
            self.request(self.address, f"{base}/{secret['attachmentId']}?offset=0", 404, self.admin)
        self.request(self.address, f"{path}/{secret['attachmentId']}?offset=0", 404, self.member)
        self.request(self.address, grant, 204, {**self.member, "If-Match": '"2"', "Idempotency-Key": "stop"},
                     method="DELETE")
        for page in (second, first, second):
            self.request(self.address, page, 404, self.admin)
        self.request(self.address, second, 200, self.member)
        self.membership(self.project, "member", "view", 2, "downgrade")
        self.request(self.address, path, 403, {**self.member, "Idempotency-Key": "upload-0"}, files[0])
        self.request(self.address, first, 200, self.member)

    def test_attachment_authority_at_publication(self):
        from http.client import HTTPConnection

        path = f"sessions/{self.session}/attachments"
        body = self.attachment("report.txt", b"test"*5000)
        headers = {**self.member, "Idempotency-Key": "one"}
        with closing(HTTPConnection(*self.address, timeout=5)) as client:
            payload = json.dumps(body).encode()
            client.request("POST", "/api/v1/"+path, payload[:1024],
                           {**headers, "Content-Type": "application/json", "Content-Length": str(len(payload))})
            self.membership(self.project, "member", "view", 2, "downgrade")
            client.send(payload[1024:])
            response = client.getresponse()
            self.assertEqual(response.status, 403)
            self.assertNotIn(b"report.txt", response.read())
        with closing(sqlite3.connect(self.db)) as db:
            self.assertEqual(db.execute("SELECT count(*) FROM attachments").fetchone(), (0,))
        self.membership(self.project, "member", "execute", 3, "restore")
        with ThreadPoolExecutor(max_workers=2) as pool:
            results = [pool.submit(self.request, self.address, path, 201, headers, body) for _ in range(2)]
        self.assertEqual(results[0].result()[0], results[1].result()[0])
        with closing(sqlite3.connect(self.db)) as db:
            self.assertEqual(db.execute("SELECT count(*) FROM attachments").fetchone(), (1,))
            for table in ("events", "commands", "outbox"):
                self.assertEqual(db.execute(f"SELECT count(*) FROM {table}").fetchone(), (0,))

    def test_attachment_rejection_and_interrupted_upload(self):
        from http.client import HTTPConnection

        path = f"sessions/{self.session}/attachments"
        headers = {**self.member, "Idempotency-Key": "partial"}
        body = self.attachment("file.txt", b"synthetic"*5000)
        with closing(HTTPConnection(*self.address, timeout=5)) as client:
            payload = json.dumps(body).encode()
            client.request("POST", "/api/v1/"+path, payload[:len(payload)//2],
                           {**headers, "Content-Type": "application/json", "Content-Length": str(len(payload))})
        for invalid in [dict(size=1), dict(sha256="a"*64), dict(data="!"), dict(name="../escape"),
                        dict(name="a\\b"), dict(name="a\n.txt"), dict(mediaType="text/html"),
                        dict(mediaType="image/png", name="fake.png"), dict(owner="admin")]:
            self.request(self.address, path, 400, headers, dict(body, **invalid))
        self.request(self.address, path, 413, headers, self.attachment("limit.txt", b"x"*262145))
        self.request(self.address, path, 413, headers, self.attachment("limit.txt", b"x"*300000))
        self.address = self.restart()
        with closing(sqlite3.connect(self.db)) as db, db:
            self.assertEqual(db.execute("SELECT count(*) FROM attachments").fetchone(), (0,))
            db.execute("CREATE TRIGGER abort_attachment AFTER INSERT ON attachments "
                       "BEGIN SELECT RAISE(ABORT,'test'); END")
        self.request(self.address, path, 503, headers, body)
        with closing(sqlite3.connect(self.db)) as db, db:
            self.assertEqual(db.execute("SELECT count(*) FROM attachments").fetchone(), (0,))
            db.execute("DROP TRIGGER abort_attachment")
        item = self.request(self.address, path, 201, headers, body)[0]
        with closing(sqlite3.connect(self.db)) as db, db:
            # Simulate storage damage only inside the disposable test instance.
            db.execute("DROP TRIGGER attachment_immutable")
            db.execute("UPDATE attachments SET content=zeroblob(size)")
        self.request(self.address, f"{path}/{item['attachmentId']}?offset=0", 503, self.member)
        self.request(self.address, path, 503, headers, body)

    def test_preflight_source_identity_and_target(self):
        path = f"sessions/{self.session}"
        target = path+"/inputs/preflight"
        local = self.attachment("same.txt", b"local upload")
        remote = self.parent / "timeline" / "same.txt"
        remote.write_bytes(b"workspace")
        def upload(key, body):
            return self.request(self.address, path+"/attachments", 201,
                                {**self.member, "Idempotency-Key": key}, body)[0]["attachmentId"]
        png = base64.b64decode("iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAQAAAC1HAwCAAAAC0lEQVR42mNk+A8AAQUBAScY42YAAAAASUVORK5CYII=")
        parts = [dict(type="file", attachmentId=upload("one", local)),
                 dict(type="file_reference", path="same.txt"),
                 dict(type="image", attachmentId=upload("two", self.attachment("pixel.png", png, "image/png")))]
        def check(status, **fields):
            return self.request(self.address, target, status, self.member, {"parts": parts, **fields})[0]
        first = check(200)
        self.assertEqual(first["state"], "preview")
        self.assertEqual(first["model"], "deterministic")
        self.assertEqual(first["sessionId"], self.session)
        self.assertEqual(first["totalBytes"], local["size"]+len(png)+len(b"workspace"))
        self.assertEqual([p["name"] for p in first["parts"]], ["same.txt", "same.txt", "pixel.png"])
        self.assertEqual([p["sha256"] for p in first["parts"]],
                         [local["sha256"], hashlib.sha256(b"workspace").hexdigest(), hashlib.sha256(png).hexdigest()])
        for source, item in zip(parts, first["parts"]):
            self.assertEqual(item, dict(source, name=item["name"], mediaType=item["mediaType"],
                                        size=item["size"], sha256=item["sha256"]))
        self.assertEqual(check(200, expectedDigest=first["digest"]), dict(first, state="verified"))
        check(409, parts=parts[::-1], expectedDigest=first["digest"])
        check(422, overrides=dict(model="compact"))
        check(400, parts=[dict(parts[-1], type="file")])
        text = check(200, parts=parts[:2], overrides=dict(model="compact"))
        self.assertEqual(text["model"], "compact")
        check(409, parts=parts[:2], expectedDigest=text["digest"])
        remote.write_bytes(b"different")
        check(409, expectedDigest=first["digest"])
        replacement = remote.with_name("replacement")
        replacement.write_bytes(b"workspace")
        replacement.replace(remote)
        check(409, expectedDigest=first["digest"])
        revised = check(200)
        self.assertNotEqual(revised["digest"], first["digest"])
        other_device = self.login(self.address, "member")
        self.request(self.address, target, 409, other_device, dict(parts=parts, expectedDigest=revised["digest"]))
        self.request(self.address, target, 404, self.admin, dict(parts=parts))
        other = self.request(self.address, "sessions", 201, {**self.member, "Idempotency-Key": "other"},
                             dict(workspaceId=self.project["workspaceId"], profileId="mock"))[0]["id"]
        self.request(self.address, f"sessions/{other}/inputs/preflight", 404, self.member, dict(parts=parts))
        self.membership(self.project, "member", "view", 2, "view-only")
        check(403, expectedDigest=first["digest"])
        self.membership(self.project, "member", "execute", 3, "restore")
        check(409, expectedDigest=revised["digest"])
        self.assertEqual(check(200)["parts"], revised["parts"])
        with closing(sqlite3.connect(self.db)) as db:
            for table in ("events", "commands", "outbox", "dispatch_attempts"):
                self.assertEqual(db.execute(f"SELECT count(*) FROM {table}").fetchone(), (0,))

    @unittest.skipUnless(os.name == "posix", "requires Unix symlinks")
    def test_workspace_substitution_hides_outside_metadata(self):
        nested = self.parent / "timeline" / "nested"
        outside = self.parent / "outside"
        nested.mkdir()
        outside.mkdir()
        (nested / "note").write_bytes(b"inside")
        (outside / "note").write_bytes(b"outside sentinel")
        self.register("timeline/NUL.txt", "unsafe", 400)
        (nested.parent / "CON.txt").mkdir()
        self.register("timeline/CON.txt", "device", 400)

        def inspect(status):
            body = dict(parts=[dict(type="file_reference", path="nested/note")])
            return self.request(self.address, f"sessions/{self.session}/inputs/preflight",
                                status, self.member, body)[0]

        self.assertEqual(inspect(200)["parts"][0]["sha256"], hashlib.sha256(b"inside").hexdigest())
        nested.rename(nested.with_name("prior"))
        missing = inspect(400)
        nested.symlink_to(outside, target_is_directory=True)
        denied = inspect(400)
        self.assertEqual(denied["code"], "INVALID_ARGUMENT")
        for error in (missing, denied):
            del error["requestId"]
        self.assertEqual(denied, missing)
        self.assertEqual((outside / "note").read_bytes(), b"outside sentinel")
        self.membership(self.project, "member", None, 2, "remove")
        inspect(404)

    def test_preflight_containment_and_limits(self):
        root = self.parent / "timeline"
        nested = root / "nested"
        nested.mkdir()
        outside = self.parent / "outside.txt"
        outside.write_bytes(b"private")
        for name in ["a", "b"]:
            (nested / name).write_bytes(b"r"*262144)
        (nested / "c").write_bytes(b"s")
        (nested / "large").write_bytes(b"x"*262145)
        path = f"sessions/{self.session}/inputs/preflight"

        def check(status, *paths):
            data = dict(parts=[dict(type="file_reference", path=p) for p in paths])
            return self.request(self.address, path, status, self.member, data)[0]

        for invalid in ["../outside.txt", "/etc", "a//b", "nested/../x", "C:relative", "folder\\file",
                        "x/./y", "NUL.txt", "test.", "a\n"]:
            check(400, invalid)
        check(400)
        check(400, *(str(i) for i in range(9)))
        for invalid in [dict(type=3, path="nested/a"), ["file_reference", "nested/a"],
                        dict(type="file_reference", path="nested/a", extra=True)]:
            self.request(self.address, path, 400, self.member, dict(parts=[invalid]))
        check(400, "nested/a", "nested/a")
        check(400, "nested/large")
        check(400, "nested/a", "nested/b", "nested/c")
        self.assertEqual(check(200, "nested/a", "nested/b")["totalBytes"], 524288)
        if os.name == "posix":
            (root / "link").symlink_to(outside)
            (root / "dir").symlink_to(self.parent, target_is_directory=True)
            os.link(outside, root / "linked")
            os.mkfifo(root / "pipe")
            for bad in ("link", "dir/outside.txt", "linked", "pipe", "nested"):
                check(400, bad)
        root.rename(self.parent / "prior")
        root.mkdir()
        (root / "new").write_bytes(b"unrelated")
        check(400, "new")
        with closing(sqlite3.connect(self.db)) as db:
            self.assertEqual(db.execute("SELECT count(*) FROM commands").fetchone(), (0,))

    def test_native_catalog_preserves_receipt_path(self):
        ack = self.request(self.address, self.path, 202, self.member, dict(self.command, id="native"))[0]
        self.assertEqual(self.request(self.address, self.path + "/native", 200, self.member)[0]["ack"], ack)

    def test_native_catalog_and_status(self):
        path = f"sessions/{self.session}"
        endpoint = path + "/native"
        snapshot = self.request(self.address, path + "/snapshot", 200, self.member)[0]
        binding = snapshot["binding"]["bindingId"]
        target = dict(sessionId=self.session, bindingId=binding, revision=snapshot["revision"],
                      profileId="mock", profileRevision=snapshot["binding"]["profileRevision"])
        catalog = self.request(self.address, endpoint, 200, self.member)[0]
        self.assertEqual(catalog, dict(target, owner="adapter", state="available", entries=[
            dict(kind=kind, name=name, status=status) for kind, name, status in [
                ("mcp", "fixture", "connected"), ("skill", "summary", "enabled"),
                ("hook", "before-turn", "enabled"), ("plugin", "sample", "enabled"),
                ("extension", "metrics", "enabled"), ("command", "/status", "available")]]))
        query = dict(requestId="query", bindingId=binding, command="/status", expectedRevision=target["revision"])
        reply = self.request(self.address, endpoint, 200, self.member, query)[0]
        self.assertEqual(reply, dict(target, owner="adapter", requestId="query", command="/status",
                                     result=dict(model="deterministic", reasoning="low")))
        for action in ["/install", "summary", "fixture", "metrics", "sh", "/status extra",
                       "/status\n", "/status; ignored", "/status && ignored", "/Status"]:
            self.request(self.address, endpoint, 422, self.member, dict(query, command=action))
        for extra in [dict(shell="ignored"), dict(arguments=[]), dict(requestId=".."),
                      dict(actor="admin"), dict(command=0), dict(command=["/status"])]:
            self.request(self.address, endpoint, 400, self.member, dict(query, **extra))
        self.request(self.address, endpoint, 409, self.member, dict(query, expectedRevision=0))
        self.request(self.address, endpoint, 404, self.admin)
        self.request(self.address, endpoint, 404, self.admin, query)

        def create(key, **settings):
            body = dict(workspaceId=self.project["workspaceId"], profileId="mock", overrides=settings)
            sid = self.request(self.address, "sessions", 201, {**self.member, "Idempotency-Key": key}, body)[0]["id"]
            url = f"sessions/{sid}/native"
            return url, self.request(self.address, url, 200, self.member)[0]

        second, other = create("other", reasoning="high")
        self.request(self.address, second, 409, self.member, query)
        self.request(self.address, endpoint, 409, self.member, dict(query, bindingId=other["bindingId"]))
        high = self.request(self.address, second, 200, self.member, dict(query, bindingId=other["bindingId"]))[0]
        self.assertEqual(high["bindingId"], other["bindingId"])
        self.assertEqual(high["result"], dict(model="deterministic", reasoning="high"))
        compact, empty = create("compact", model="compact")
        self.assertEqual((empty["state"], empty["reason"], empty["entries"]), ("unavailable", "unsupported", []))
        self.request(self.address, compact, 422, self.member, dict(query, bindingId=empty["bindingId"]))
        self.membership(self.project, "peer", "execute", 2, "member")
        peer = self.login(self.address, "peer")
        self.request(self.address, path + "/members/peer", 200,
                     {**self.member, "If-Match": '"1"', "Idempotency-Key": "share"},
                     dict(scope="view", approve=False), method="PUT")
        self.request(self.address, endpoint, 404, peer)
        self.request(self.address, endpoint, 404, peer, query)
        self.membership(self.project, "member", "view", 3, "revoke")
        self.request(self.address, endpoint, 403, self.member)
        self.request(self.address, endpoint, 403, self.member, query)
        with closing(sqlite3.connect(self.db)) as db:
            for table in ("commands", "events", "outbox", "dispatch_attempts", "turns"):
                self.assertEqual(db.execute(f"SELECT count(*) FROM {table}").fetchone(), (0,))

    def test_editable_queue(self):
        path = "sessions/" + self.session
        self.membership(self.project, "peer", "execute", 2, "member")
        peer = self.login(self.address, "peer")
        self.request(self.address, path + "/members/peer", 200,
                     {**self.member, "If-Match": '"1"', "Idempotency-Key": "share"},
                     dict(scope="view", approve=False), method="PUT")
        other = self.request(self.address, "sessions", 201, {**peer, "Idempotency-Key": "new"},
                             dict(workspaceId=self.project["workspaceId"], profileId="mock"))[0]["id"]

        def snapshot(actor, session):
            return self.request(self.address, "sessions/" + session + "/snapshot", 200, actor)[0]

        target = snapshot(self.member, self.session)["binding"]["bindingId"]
        foreign = snapshot(peer, other)["binding"]["bindingId"]
        self.assertNotEqual(target, foreign)
        add = dict(self.command, type="queue.add", payload=dict(self.command["payload"], bindingId=target))
        self.request(self.address, "sessions/" + other + "/commands", 409, peer, dict(add, sessionId=other))
        socket = self.connect(self.member)
        socket.send(add)
        first = socket.read()
        self.assertEqual(first, self.request(self.address, self.path, 202, self.member, add)[0])
        self.assertNotIn("turnId", first)
        self.request(self.address, self.path, 202, self.member, dict(add, id="second", expectedRevision=2))
        foreign_add = dict(add, sessionId=other, payload=dict(add["payload"], bindingId=foreign))
        other_ack = self.request(self.address, "sessions/" + other + "/commands", 202, peer, foreign_add)[0]
        edit = dict(add, id="edit", type="queue.update", expectedRevision=3,
                    payload=dict(entryId=first["entryId"], content=[dict(type="text", text="replacement")]))
        self.request(self.address, self.path, 404, peer, edit)
        self.request(self.address, self.path, 409, self.member, dict(edit, expectedRevision=2))
        self.request(self.address, self.path, 409, self.member,
                     dict(edit, payload=dict(edit["payload"], entryId=other_ack["entryId"])))
        self.request(self.address, self.path, 202, self.member, edit)
        self.assertEqual(snapshot(peer, self.session)["queue"], [])
        events = path + "/events?epoch=initial&afterSeq=0"
        hidden = self.request(self.address, events, 200, peer)[0]["items"]
        self.assertEqual([e["type"] for e in hidden], ["event.redacted"] * 3)
        owner = self.request(self.address, events, 200, self.member)[0]["items"]
        self.assertEqual([e["type"] for e in owner], ["queue.added", "queue.added", "queue.updated"])
        self.assertNotIn("replacement", str(owner))
        self.assertNotIn("turnId", owner[0])
        self.assertEqual(owner[2]["payload"]["entryId"], first["entryId"])
        before = snapshot(self.member, self.session)
        self.assertEqual([e["revision"] for e in before["queue"]], [4, 3])
        self.assertEqual(before["queue"][0]["bindingId"], target)
        self.assertIsNone(before["activeTurn"])
        self.assertNotIn("replacement", str(before))
        self.address = self.restart()
        member = self.login(self.address, "member")
        peer = self.login(self.address, "peer")
        self.assertEqual(before, snapshot(member, self.session))
        separate, = snapshot(peer, other)["queue"]
        self.assertEqual(separate["bindingId"], foreign)
        self.assertEqual(separate["entryId"], other_ack["entryId"])
        self.request(self.address, self.path, 409, member, dict(self.command, id="skip", expectedRevision=4))
        cancel = dict(edit, id="drop", type="queue.cancel", expectedRevision=4, payload=dict(entryId=first["entryId"]))
        self.request(self.address, self.path, 202, member, cancel)
        self.request(self.address, self.path, 409, member, dict(cancel, id="again", expectedRevision=5))
        self.assertEqual(snapshot(member, self.session)["queue"], before["queue"][1:])
        with closing(sqlite3.connect(self.db)) as db:
            self.assertEqual(db.execute("SELECT DISTINCT user_id,binding_id FROM commands ORDER BY user_id").fetchall(),
                             [("member", target), ("peer", foreign)])
            self.assertEqual(db.execute("PRAGMA foreign_key_check").fetchall(), [])

    def test_session_share(self):
        path = "sessions/" + self.session
        peer = self.login(self.address, "peer")
        first = self.connect(peer)
        second = self.connect(self.login(self.address, "peer"))

        def change(revision, key, grant=True, status=None, actor=None, target="peer", **fields):
            headers = {**(actor or self.member), "Idempotency-Key": key, "If-Match": f'"{revision}"'}
            body = {"scope": "view", "approve": False, **fields} if grant else None
            return self.request(self.address, path + "/members/" + target,
                                status or (200 if grant else 204), headers, body,
                                method="PUT" if grant else "DELETE")[0]

        def denied(actor):
            self.assertEqual(self.request(self.address, "sessions", 200, actor)[0]["items"], [])
            for suffix in ("", "/snapshot", "/events?epoch=initial&afterSeq=0", "/members"):
                self.request(self.address, path + suffix, 404, actor)

        self.assertEqual(self.request(self.address, path + "/members", 200, self.member)[0],
                         dict(aclRevision=1, items=[]))
        denied(self.admin)
        denied(peer)
        change(1, "no-membership", status=404)
        self.membership(self.project, "peer", "view", 2, "member")
        change(1, "control", scope="control", status=403)
        change(1, "approve", approve=True, status=400)
        change(1, "not-owner", actor=self.admin, status=404)
        with closing(sqlite3.connect(self.db)) as db:
            db.execute("CREATE TRIGGER block_share BEFORE INSERT ON session_shares "
                       "BEGIN SELECT RAISE(ABORT,'private-detail'); END")
            self.assertNotIn("private-detail", str(change(1, "grant", status=503)))
            self.assertEqual(self.request(self.address, path + "/members", 200, self.member)[0],
                             dict(aclRevision=1, items=[]))
            denied(peer)
            db.execute("DROP TRIGGER block_share")
        self.assertEqual(change(1, "grant"), dict(aclRevision=2))
        self.assertEqual(change(1, "grant"), dict(aclRevision=2))
        change(1, "stale", status=409)
        change(2, "delegate", actor=peer, status=404, target="first")
        self.request(self.address, path + "/members", 404, peer)
        self.request(self.address, path + "/state", 404,
                     {**peer, "Idempotency-Key": "hide", "If-Match": '"1"'}, dict(action="archive"), method="PUT")
        self.request(self.address, self.path, 404, peer, self.command)
        self.assertTrue(self.request(self.address, path, 200, peer)[0]["shared"])
        self.assertTrue(self.request(self.address, path + "/snapshot", 200, peer)[0]["shared"])
        listed = self.request(self.address, "sessions", 200, peer)[0]["items"]
        self.assertEqual([item["id"] for item in listed], [self.session])
        for ws in (first, second):
            ws.send(self.subscribe)
            self.assertEqual(ws.read()["highSeq"], 0)
        self.request(self.address, self.path, 202, self.member, self.command)
        for ws in (first, second):
            self.assertEqual(ws.read()["seq"], 1)
        self.request(self.address, self.path + "/send", 404, peer)
        replay = self.request(self.address, path + "/events?epoch=initial&afterSeq=0", 200, peer)[0]
        self.assertEqual(replay["items"][0]["seq"], 1)
        self.assertNotIn("execution", replay["items"][0]["attribution"])
        change(2, "revoke", False)
        change(2, "revoke", False)
        change(1, "grant", status=409)
        denied(peer)
        self.assertEqual(change(3, "again"), dict(aclRevision=4))
        self.append(2, 3)
        for ws in (first, second):
            self.assertIsNone(ws.read())
        fresh = self.connect(peer)
        fresh.send(dict(self.subscribe, afterSeq=1))
        self.assertEqual(fresh.read()["highSeq"], 3)
        self.assertEqual([fresh.read()["seq"], fresh.read()["seq"]], [2, 3])
        self.membership(self.project, "peer", None, 3, "remove")
        self.membership(self.project, "peer", "execute", 4, "rejoin")
        denied(peer)
        self.assertIsNone(fresh.read())
        change(4, "explicit")
        self.request(self.address, self.path, 404, peer, self.command)
        self.membership(self.project, "member", "view", 5, "lower-owner")
        denied(peer)
        change(5, "leak", status=403)
        self.membership(self.project, "member", "execute", 6, "raise-owner")
        denied(peer)
        change(5, "confirm")
        self.membership(self.project, "member", None, 7, "remove-owner")
        self.membership(self.project, "member", "execute", 8, "return-owner")
        denied(peer)
        denied(self.admin)

    def test_http_ack_lost_then_socket_retry(self):
        from http.client import HTTPConnection
        import json

        with closing(HTTPConnection(*self.address, timeout=8)) as conn:
            conn.request("POST", "/api/v1/" + self.path, json.dumps(self.command),
                         {**self.member, "Content-Type": "application/json"})
            # Check only the status. Drop the connection without reading the ack.
            with closing(conn.getresponse()) as reply:
                self.assertEqual(reply.status, 202)
        ws = self.connect(self.member)
        ws.send(dict(reversed(list(self.command.items()))))
        ack = ws.read()
        self.assertEqual(ack["kind"], "ack")
        self.assertEqual(ack["requestId"], "send")
        self.assertEqual(self.request(self.address, self.path + "/send", 200, self.member)[0]["ack"], ack)
        other = self.connect(self.login(self.address, "member"))
        other.send(self.command)
        self.assertEqual(other.read(), ack)
        for altered, expected in [
                (dict(expectedRevision=2), "IDEMPOTENCY_CONFLICT"),
                (dict(payload={"content": [{"type": "text", "text": "different"}]}), "IDEMPOTENCY_CONFLICT"),
                (dict(version=2), "VERSION_UNSUPPORTED"),
                (dict(idempotencyKey="other"), "INVALID_ARGUMENT")]:
            other.send({**self.command, **altered})
            error = other.read()
            self.assertEqual((error["requestId"], error["code"]), ("send", expected))
            self.assertNotIn("turnId", error)
        self.request(self.address, self.path, 400, {**self.member, "Idempotency-Key": "other"}, self.command)
        self.membership(self.project, "member", None, 2, "revoke")
        other.send(self.command)
        denied = other.read()
        self.assertEqual((denied["requestId"], denied["code"]), ("send", "NOT_FOUND"))
        self.assertNotIn(ack["turnId"], str(denied))
        with closing(sqlite3.connect(self.db)) as db:
            for table in ["commands", "turns", "events", "outbox"]:
                self.assertEqual(db.execute(f"SELECT count(*) FROM {table}").fetchone()[0], 1)

    def test_simultaneous_http_and_socket_commands(self):
        socket = self.connect(self.login(self.address, "member"))
        gate = threading.Barrier(2, timeout=4)

        def post():
            gate.wait()
            return self.request(self.address, self.path, 202, self.member, self.command)[0]

        with ThreadPoolExecutor(1) as pool:
            accepted = pool.submit(post)
            gate.wait()
            socket.send(self.command)
            self.assertEqual(socket.read(), accepted.result())
        with closing(sqlite3.connect(self.db)) as db:
            self.assertEqual(db.execute("SELECT count(*) FROM outbox").fetchone()[0], 1)
        rejected = self.connect(self.admin)
        rejected.send(self.command)
        self.assertEqual(rejected.read()["code"], "NOT_FOUND")

    def test_control_trace_cannot_match_command_id(self):
        ws = self.connect(self.member)
        ws.send(dict(self.subscribe, epoch="old"))
        ws.send(dict(self.command, id="http-1"))
        error, ack = ws.read(), ws.read()
        self.assertEqual(error["code"], "CURSOR_EXPIRED")
        self.assertEqual(ack["requestId"], "http-1")
        self.assertNotEqual(error["requestId"], ack["requestId"])
        self.assertIn(":", error["requestId"])

    def test_socket_start_then_http_retry(self):
        ws = self.connect(self.member)
        ws.send(self.subscribe)
        self.assertEqual(ws.read()["highSeq"], 0)
        ws.send(self.command)
        ack = ws.read()
        self.assertEqual(ack["requestId"], "send")
        event = ws.read()
        self.assertEqual((event["seq"], event["turnId"], event["requestId"]), (1, ack["turnId"], "send"))
        self.assertEqual(self.request(self.address, self.path, 202, self.member, self.command)[0], ack)
        ws.send(b'{"kind":"command","id":"a","id":"b"}')
        invalid = ws.read()
        self.assertEqual(invalid["code"], "INVALID_ARGUMENT")
        self.assertNotIn(invalid["requestId"], ["a", "b"])
        ws.send(dict(self.command, id="new", expectedRevision=2))
        busy = ws.read()
        self.assertEqual((busy["code"], busy["requestId"]), ("SESSION_BUSY", "new"))

    def test_explicit_resolution(self):
        self.request(self.address, self.path, 202, self.member, self.command)
        # Synthetic lost attempt. Only startup recovery can fence it.
        with closing(sqlite3.connect(self.db)) as db, db:
            db.execute("PRAGMA foreign_keys=ON")
            db.execute("INSERT INTO native_leases SELECT namespace,native_id,binding_id,1,randomblob(16),0 FROM bindings")
            db.execute("INSERT INTO dispatch_claims SELECT command_id,1,holder,1000 FROM commands JOIN native_leases USING(binding_id)")
            db.execute("INSERT INTO dispatch_attempts SELECT command_id,1,lower(hex(randomblob(16))),1000 FROM commands")
            db.execute("UPDATE outbox SET state='attempting'")
        self.address = self.restart()
        original = self.request(self.address, self.path + "/send", 200, self.member)[0]
        attempt = original["attempt"]["attemptId"]
        root = "sessions/" + self.session
        snapshot = self.request(self.address, root + "/snapshot", 200, self.member)[0]
        self.request(self.address, root + "/members/first", 200,
                     {**self.member, "Idempotency-Key": "read", "If-Match": '"1"'},
                     dict(scope="view", approve=False), method="PUT")
        shared = self.request(self.address, root + "/snapshot", 200, self.admin)[0]
        self.assertEqual(shared["dispatches"], [])
        self.assertNotIn("execution", shared["activeTurn"]["attribution"])
        payload = dict(attemptId=attempt, decision="closeWithoutRetry", acknowledgeRisk=True)
        close = dict(self.command, id="resolve", type="dispatch.resolve", payload=payload,
                     expectedRevision=snapshot["revision"])
        self.request(self.address, self.path, 404, self.admin, close)
        for invalid in (dict(acknowledgeRisk=False), dict(decision="retry")):
            self.request(self.address, self.path, 400, self.member, dict(close, payload={**payload, **invalid}))
        self.request(self.address, self.path, 409, self.member, dict(close, payload=dict(payload, attemptId="invalid")))
        ws = self.connect(self.member)
        ws.send(close)
        ack = ws.read()
        self.assertEqual(ack["kind"], "ack")
        self.assertEqual(self.request(self.address, self.path, 202, self.member, close)[0], ack)
        self.request(self.address, self.path, 409, self.member, dict(close, id="different"))
        self.address = self.restart()
        for key in ("send", "resolve"):
            receipt = self.request(self.address, self.path + "/" + key, 200, self.member)[0]
            self.assertEqual(receipt["state"], "closed")
            self.assertEqual(receipt["attempt"], dict(original["attempt"], state="closed"))
        events = self.request(self.address, root + "/events?epoch=initial&afterSeq=1", 200, self.member)[0]["items"]
        self.assertEqual([e["type"] for e in events], ["dispatch.unknown", "dispatch.resolved"])
        redacted = self.request(self.address, root + "/events?epoch=initial&afterSeq=1", 200, self.admin)[0]["items"]
        self.assertEqual([e["type"] for e in redacted], ["event.redacted"] * 2)
        self.assertEqual(events[-1]["requestId"], "resolve")
        self.assertEqual(events[-1]["payload"]["attemptId"], attempt)
        self.assertEqual(events[-1]["payload"]["operation"], "turn.start")
        self.assertIsNone(self.request(self.address, root + "/snapshot", 200, self.member)[0]["activeTurn"])
        self.membership(self.project, "member", "view", 2, "view")
        self.request(self.address, self.path, 403, self.member, close)
        hidden = self.request(self.address, root + "/events?epoch=initial&afterSeq=1", 200, self.member)[0]["items"]
        self.assertEqual([e["type"] for e in hidden], ["event.redacted"] * 2)

    def append(self, first, last):
        with closing(sqlite3.connect(self.db)) as db, db:
            db.execute("PRAGMA foreign_keys=ON")
            db.executemany("INSERT INTO events SELECT session_id,?,command_id,turn_id,'item',"
                           "recorded_at,'message.delta',revision,? FROM events WHERE seq=1",
                           ((i, '{"text":"fixture"}') for i in range(first, last + 1)))
            db.execute("UPDATE sessions SET last_seq=?", (last,))

    def test_replay_and_revoke(self):
        self.request(self.address, self.path, 202, self.member, self.command)
        self.append(2, 144)
        a = self.connect(self.member)
        b = self.connect(self.login(self.address, "member"))
        for ws in (a, b):
            ws.send(dict(self.subscribe, afterSeq=44))
            self.assertEqual(ws.read()["highSeq"], 144)
            self.assertEqual(ws.read()["seq"], 45)
        self.request(self.address, "auth/logout", 204, self.member, b"")
        self.append(145, 147)
        self.assertEqual([b.read()["seq"] for _ in range(102)], list(range(46, 148)))
        # Data already handed to TCP can still precede the close.
        while (event := a.read()) is not None:
            self.assertLess(event["seq"], 144)
        b.send(self.subscribe)
        self.assertEqual(b.read()["highSeq"], 147)
        self.assertEqual(b.read()["seq"], 1)
        self.membership(self.project, "member", None, 2, "revoke")
        self.append(148, 149)
        while (event := b.read()) is not None:
            self.assertLess(event["seq"], 147)
        self.membership(self.project, "member", "view", 3, "restore")
        c = self.connect(self.login(self.address, "member"))
        c.send(dict(self.subscribe, afterSeq=147))
        self.assertEqual(c.read()["highSeq"], 149)
        self.assertNotIn("execution", c.read()["attribution"])

    def test_concurrent_subscribe_and_append(self):
        ws = self.connect(self.member)
        gate = threading.Barrier(2, timeout=4)

        def append():
            gate.wait()
            return self.request(self.address, self.path, 202, self.member, self.command)[0]

        with ThreadPoolExecutor(1) as pool:
            accepted = pool.submit(append)
            gate.wait()
            ws.send(self.subscribe)
            self.assertIn(ws.read()["highSeq"], (0, 1))
            event = ws.read()
            self.assertEqual((event["seq"], event["turnId"]), (1, accepted.result()["turnId"]))
        self.append(2, 3)
        self.assertEqual([ws.read()["seq"] for _ in range(2)], [2, 3])

    def test_regrant_requires_new_subscription(self):
        ws = self.connect(self.member)
        ws.send(self.subscribe)
        self.assertEqual(ws.read()["highSeq"], 0)
        self.membership(self.project, "member", None, 2, "gone")
        self.membership(self.project, "member", "execute", 3, "back")
        self.request(self.address, self.path, 202, self.member, self.command)
        self.assertIsNone(ws.read())
        fresh = self.connect(self.member)
        fresh.send(self.subscribe)
        self.assertEqual(fresh.read()["highSeq"], 1)
        self.assertEqual(fresh.read()["seq"], 1)

    def test_live_and_unsubscribe(self):
        ws = self.connect(self.member)
        ws.send(dict(self.subscribe, epoch="old"))
        self.assertEqual(ws.read()["code"], "CURSOR_EXPIRED")
        ws.send(self.subscribe)
        initial = ws.read()
        self.assertEqual(initial["type"], "session.subscribed")
        self.assertEqual(initial["highSeq"], 0)
        self.request(self.address, self.path, 202, self.member, self.command)
        event = ws.read()
        self.assertEqual(event["seq"], 1)
        self.assertEqual(event["type"], "turn.accepted")
        ws.send(dict(type="session.unsubscribe", sessionId=self.session))
        self.assertEqual(ws.read()["type"], "session.unsubscribed")
        self.append(2, 4)
        ws.send(dict(self.subscribe, afterSeq=4))
        self.assertEqual(ws.read()["highSeq"], 4)
        denied = self.connect(self.admin)
        denied.send(self.subscribe)
        self.assertEqual(denied.read()["code"], "NOT_FOUND")


if __name__ == "__main__":
    test_server.SERVER = Path(sys.argv.pop(1))
    unittest.main()
