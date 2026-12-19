"""Live replay against disposable stores with a controlled concurrent writer."""

from concurrent.futures import ThreadPoolExecutor
from contextlib import closing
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
