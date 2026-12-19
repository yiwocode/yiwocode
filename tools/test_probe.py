"""Linux acceptance build only. Simulate a native peer on an inherited socket."""

from contextlib import closing
import json
import os
from pathlib import Path
import socket
import sqlite3
import sys
import tempfile
import threading
import time
import unittest

import test_projects
import test_server


class Peer:
    def __init__(self, host):
        self.host = host
        self.prompts = self.aborts = 0
        self.error = None
        self.drop = False
        self.drift = False
        self.corrupt = False

    def run(self):
        try:
            with self.host.makefile("rb") as reader:
                for line in reader:
                    self.handle(json.loads(line))
        except (OSError, ValueError, AssertionError) as error:
            self.error = error

    def handle(self, req):
        def send(**frame):
            self.host.sendall(json.dumps(frame).encode() + b"\n")

        def ack(**data):
            send(type="response", command=req["type"], success=True, id=req["id"], data=data)

        assistant = dict(role="assistant", provider="openai", model="test-model")
        if req["type"] == "get_state":
            ack(model=dict(provider="openai", id="test-model"), sessionId="changed" if self.drift else "fixture-native",
                isStreaming=False, pendingMessageCount=0, isCompacting=False)
        elif req["type"] == "get_messages":
            history = [] if not self.prompts else ["system"] + ["user", "assistant"] * self.prompts
            if self.corrupt and history:
                history[-1] = "system"
            ack(messages=[dict(role=role) for role in history])
        elif req["type"] == "prompt":
            self.prompts += 1
            if self.drop:
                self.host.shutdown(socket.SHUT_RDWR)
                return
            ack(disposition="started")
            send(type="agent_start")
            send(type="turn_start")
            send(type="message_start", message=assistant)
            send(type="message_update", assistantMessageEvent=dict(type="text_delta", delta="sample"))
        elif req["type"] == "abort":
            self.aborts += 1
            ack()
            msg = dict(assistant, content=[dict(type="text", text="sample")], stopReason="aborted")
            send(type="message_end", message=msg)
            send(type="turn_end", message=msg, toolResults=[])
            send(type="agent_end", willRetry=False, messages=[msg])
            send(type="agent_settled", aborted=True)
        else:
            raise AssertionError("Unexpected RPC")


class ProbeTests(unittest.TestCase):
    instance = test_projects.ProjectTests.instance
    request = test_projects.ProjectTests.request
    login = test_projects.ProjectTests.login
    register = test_projects.ProjectTests.register
    membership = test_projects.ProjectTests.membership
    run_mock = True

    def setUp(self):
        tmp = tempfile.TemporaryDirectory(dir=os.environ["TMP"])
        self.addCleanup(tmp.cleanup)
        parent = Path(tmp.name)
        (parent / "work").mkdir()
        self.service_input, remote = socket.socketpair()
        self.addCleanup(remote.close)
        self.peer = Peer(remote)
        thread = threading.Thread(target=self.peer.run, daemon=True)
        thread.start()
        self.addCleanup(thread.join, 2)
        self.addCleanup(self.service_input.close)
        self.service_settings = {"YIWOCODE_TEST_MODEL": "test-model"}
        self.address, self.db = self.instance("--project-root", parent, "--rpi-fixture", "isolated-rpc")
        self.service_input.close()
        self.admin = self.login(self.address, "admin")
        self.second = self.login(self.address, "admin")
        project = self.register("work", "register")
        self.membership(project, "peer", "execute", 1, "grant")
        peer = self.login(self.address, "peer")
        body = dict(workspaceId=project["workspaceId"], profileId="rpi-probe")
        self.request(self.address, "sessions", 404, {**peer, "Idempotency-Key": "peer"}, body)
        session = self.request(self.address, "sessions", 201, {**self.admin, "Idempotency-Key": "create"}, body)[0]
        self.sid = session["id"]
        self.path = "sessions/" + self.sid
        self.request(self.address, self.path + "/snapshot", 404, peer)
        self.request(self.address, "sessions", 409, {**self.admin, "Idempotency-Key": "again"}, body)

    def start(self, index, revision, status=202):
        body = dict(version=1, kind="command", type="turn.start", id=f"start-{index}",
                    sessionId=self.sid, expectedRevision=revision,
                    payload={"content": [{"type": "text", "text": "Count slowly from one to four hundred."}]})
        return self.request(self.address, self.path + "/commands", status, self.admin, body)[0]

    def observe(self, running):
        end = time.monotonic() + 5
        while time.monotonic() < end:
            state = self.request(self.address, self.path + "/snapshot", 200, self.second)[0]
            if bool(state["activeTurn"]) == running and (not running or state["openItems"]):
                return state
            time.sleep(0.05)
        self.fail("No matching projection")

    def assert_idle_failure(self):
        self.assertNotEqual(self.server_process.wait(timeout=2), 0)
        self.assertEqual(self.peer.prompts, 0)
        with closing(sqlite3.connect(self.db)) as db:
            self.assertEqual(db.execute("SELECT count(*) FROM dispatch_attempts").fetchone(), (0,))

    def test_idle_eof(self):
        self.peer.host.shutdown(socket.SHUT_WR)
        self.assert_idle_failure()

    def test_idle_partial_frame(self):
        self.peer.host.sendall(b"{")
        self.assert_idle_failure()

    def test_idle_frame_after_interrupt(self):
        ack = self.start(1, 1)
        self.observe(True)
        body = dict(version=1, kind="command", type="turn.interrupt", id="stop",
                    sessionId=self.sid, expectedRevision=ack["revision"], payload={"turnId": ack["turnId"]})
        self.request(self.address, self.path + "/commands", 202, self.second, body)
        self.observe(False)
        self.peer.host.sendall(b'{"type":"agent_start"}\n')
        self.assertNotEqual(self.server_process.wait(timeout=2), 0)
        self.assertEqual((self.peer.prompts, self.peer.aborts), (1, 1))
        with closing(sqlite3.connect(self.db)) as db:
            self.assertEqual(db.execute("SELECT count(*) FROM dispatch_attempts").fetchone(), (1,))

    def test_wrong_text(self):
        body = dict(version=1, kind="command", type="turn.start", id="unapproved",
                    sessionId=self.sid, expectedRevision=1,
                    payload={"content": [{"type": "text", "text": "unapproved"}]})
        self.request(self.address, self.path + "/commands", 400, self.admin, body)
        self.assertEqual(self.peer.prompts, 0)
        self.assertEqual(self.observe(False)["throughSeq"], 0)

    def assert_fenced(self):
        self.assertNotEqual(self.server_process.wait(timeout=6), 0)
        self.assertEqual(self.peer.prompts, 1)
        with closing(sqlite3.connect(self.db)) as db:
            self.assertEqual(db.execute("SELECT count(*) FROM dispatch_attempts").fetchone(), (1,))
            self.assertEqual(db.execute("SELECT count(*) FROM native_leases "
                                        "WHERE holder IS NOT NULL").fetchone(), (1,))
            self.assertEqual(db.execute("SELECT state FROM outbox").fetchone(), ("attempting",))

    def test_drop_preserves_attempt(self):
        self.peer.drop = True
        self.start(1, 1)
        self.assert_fenced()

    def test_identity_drift_never_commits_terminal(self):
        ack = self.start(1, 1)
        self.observe(True)
        self.peer.drift = True
        self.stop_and_fence(ack)

    def test_history_mismatch_never_commits_terminal(self):
        ack = self.start(1, 1)
        self.observe(True)
        self.peer.corrupt = True
        self.stop_and_fence(ack)

    def stop_and_fence(self, ack):
        body = dict(version=1, kind="command", type="turn.interrupt", id="stop",
                    sessionId=self.sid, expectedRevision=ack["revision"], payload={"turnId": ack["turnId"]})
        self.request(self.address, self.path + "/commands", 202, self.second, body)
        self.assert_fenced()

    def test_revoke_owner_interrupts_without_redelivery(self):
        self.start(1, 1)
        self.observe(True)
        self.request(self.address, "auth/logout", 204, self.admin, method="POST")
        self.observe(False)
        self.assertEqual((self.peer.prompts, self.peer.aborts), (1, 1))

    def test_two_interrupts(self):
        revision = 1
        for n in (1, 2):
            ack = self.start(n, revision)
            state = self.observe(True)
            self.assertEqual(state["binding"]["profileId"], "rpi-probe")
            self.assertEqual(self.start(n, revision), ack)
            body = dict(version=1, kind="command", type="turn.interrupt", id=f"stop-{n}",
                        sessionId=self.sid, expectedRevision=ack["revision"], payload={"turnId": ack["turnId"]})
            self.request(self.address, self.path + "/commands", 202, self.second, body)
            state = self.observe(False)
            self.assertEqual(self.start(n, revision), ack)
            revision = state["revision"]
            self.assertEqual((self.peer.prompts, self.peer.aborts), (n, n))
        self.start(3, revision, 409)
        self.assertIsNone(self.peer.error)
        with closing(sqlite3.connect(self.db)) as db:
            self.assertEqual(db.execute("SELECT count(*) FROM dispatch_attempts").fetchone(), (2,))
            self.assertEqual(db.execute("SELECT count(*) FROM turns WHERE state='interrupted'").fetchone(), (2,))


if __name__ == "__main__":
    test_server.SERVER = Path(sys.argv.pop(1)).resolve()
    unittest.main()
