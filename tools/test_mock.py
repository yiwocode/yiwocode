"""A complete Mock session through the public release boundary."""

from concurrent.futures import ThreadPoolExecutor
from contextlib import closing
import socket
from pathlib import Path
import sqlite3
import sys
import time
import unittest

import test_server
import test_subscriptions


class MockTests(unittest.TestCase):
    run_mock = True
    base = test_subscriptions.SubscriptionTests
    setUp = base.setUp
    login = base.login
    instance = base.instance
    request = base.request
    ticket = base.ticket
    register = base.register
    membership = base.membership
    connect = base.connect

    def follow(self, headers, after):
        ws = self.connect(headers)
        ws.send(dict(self.subscribe, afterSeq=after))
        self.assertGreaterEqual(ws.read()["highSeq"], after)
        return ws

    def until(self, ws, kind):
        events = []
        while len(events) < 30:
            event = ws.read()
            self.assertIsNotNone(event)
            events.append(event)
            if event["type"] == kind:
                return events
        self.fail("Missing event")

    def snapshot(self, headers):
        return self.request(self.address, "sessions/" + self.session + "/snapshot", 200, headers)[0]

    def test_shutdown_during_pending_observation(self):
        idle = self.connect(self.member)
        watcher = self.follow(self.member, 0)
        self.request(self.address, self.path, 202, self.member, self.command)
        self.until(watcher, "turn.started")
        with closing(sqlite3.connect(self.db)) as db, ThreadPoolExecutor(1) as pool:
            db.execute("BEGIN IMMEDIATE")
            # Only playback is a writer here. Observe a blocked authenticated
            # read while the listener remains capable of accepting connections.
            deadline = time.monotonic() + 3
            while True:
                with closing(socket.create_connection(self.address, timeout=1)) as probe:
                    probe.settimeout(0.20)
                    host = f"{self.address[0]}:{self.address[1]}"
                    probe.sendall((f"GET /api/v1/server HTTP/1.1\r\nHost: {host}\r\n"
                                   f"Authorization: {self.member['Authorization']}\r\n\r\n").encode())
                    try:
                        self.assertTrue(probe.recv(256))
                    except socket.timeout:
                        break
                self.assertLess(time.monotonic(), deadline)
                time.sleep(0.02)
            restart = pool.submit(self.restart)
            try:
                while True:
                    try:
                        with closing(socket.create_connection(self.address, timeout=0.2)):
                            pass
                    except (ConnectionRefusedError, ConnectionResetError, socket.timeout):
                        break
                    self.assertLess(time.monotonic(), deadline)
                    time.sleep(0.01)
            finally:
                db.rollback()
                db.close()
            self.address = restart.result(timeout=6)
        self.assertEqual(idle.read(), {"type": "server.draining"})
        snap = self.snapshot(self.member)
        self.assertEqual(snap["activeTurn"]["state"], "unknown")
        self.assertEqual(snap["dispatches"][0]["state"], "unknown")

    def test_revoke_during_active_turn(self):
        other = self.login(self.address, "member")
        ws = self.follow(other, 0)
        ack = self.request(self.address, self.path, 202, self.member, self.command)[0]
        self.until(ws, "turn.started")
        self.membership(self.project, "member", None, 2, "revoke")
        self.request(self.address, self.path, 404, other,
                     dict(self.command, type="turn.interrupt", id="stale", expectedRevision=ack["revision"],
                          payload=dict(turnId=ack["turnId"])))
        while (event := ws.read()) is not None:
            self.assertNotEqual(event["type"], "turn.completed")
        deadline = time.monotonic() + 4
        with closing(sqlite3.connect(self.db)) as db:
            while db.execute("SELECT state FROM turns").fetchone() != ("interrupted",):
                self.assertLess(time.monotonic(), deadline)
                time.sleep(0.02)
            self.assertEqual(db.execute("SELECT count(*) FROM commands").fetchone(), (1,))
            self.assertEqual(db.execute("SELECT count(*) FROM native_leases WHERE holder IS NOT NULL").fetchone(), (0,))

    def test_continue_interrupt_and_reopen(self):
        other = self.login(self.address, "member")
        ws = self.follow(self.member, 0)
        ack = self.request(self.address, self.path, 202, self.member, self.command)[0]
        prefix = self.until(ws, "message.started")
        cursor = prefix[-1]["seq"]
        ws.stream.close()
        ws.conn.close()
        # No active subscription while the server finishes the turn.
        deadline = time.monotonic() + 5
        while (snapshot := self.snapshot(other))["activeTurn"] is not None:
            self.assertLess(time.monotonic(), deadline)
            time.sleep(0.04)
        resumed = self.follow(other, cursor)
        events = prefix + self.until(resumed, "turn.completed")
        self.assertEqual([event["seq"] for event in events], list(range(1, snapshot["throughSeq"] + 1)))
        self.assertEqual([item["text"] for item in snapshot["recentItems"]], ["synthetic", "Mock reply."])
        self.assertEqual([e["itemId"] for e in events if e["type"] == "message.started"],
                         [item["itemId"] for item in snapshot["recentItems"]])
        self.assertEqual([e["type"] for e in events if e["type"].startswith(("tool.", "agent."))],
                         ["tool.started", "agent.spawned", "tool.delta", "agent.completed", "tool.completed"])
        self.assertEqual(self.request(self.address, self.path, 202, other, self.command)[0], ack)
        control = self.connect(other)
        control.send(dict(self.command, id="two", expectedRevision=snapshot["revision"]))
        second = control.read()
        self.assertEqual(second["kind"], "ack")
        self.until(resumed, "agent.spawned")
        cancel = dict(self.command, type="turn.interrupt", id="cancel", expectedRevision=second["revision"],
                      payload=dict(turnId=second["turnId"]))
        self.request(self.address, self.path, 409, self.member, dict(cancel, payload=dict(turnId=ack["turnId"])))
        control.send(cancel)
        cancel_ack = control.read()
        self.assertEqual(cancel_ack["kind"], "ack")
        final = self.until(resumed, "turn.interrupted")
        self.assertTrue(any(e["type"] == "tool.failed" for e in final))
        self.assertEqual(self.request(self.address, self.path, 202, self.member, cancel)[0], cancel_ack)
        start_receipt = self.request(self.address, self.path + "/two", 200, self.member)[0]
        self.assertEqual(start_receipt["state"], "cancelled")
        self.assertEqual(start_receipt["attempt"]["state"], "cancelled")
        cancel_receipt = self.request(self.address, self.path + "/cancel", 200, self.member)[0]
        self.assertEqual(cancel_receipt, dict(operation="turn.interrupt", state="interrupted", ack=cancel_ack))
        snap = self.snapshot(other)
        self.assertIsNone(snap["activeTurn"])
        self.assertEqual(snap["openItems"], [])
        self.address = self.restart()
        self.assertEqual(self.snapshot(other), snap)
        with closing(sqlite3.connect(self.db)) as db:
            self.assertEqual(db.execute("SELECT count(*) FROM dispatch_attempts").fetchone(), (2,))
            self.assertEqual(db.execute("SELECT count(*) FROM native_leases WHERE holder IS NOT NULL").fetchone(), (0,))
        self.membership(self.project, "member", None, 2, "revoke")
        self.request(self.address, self.path, 404, other, cancel)
        self.request(self.address, self.path, 404, other, self.command)


if __name__ == "__main__":
    test_server.SERVER = Path(sys.argv.pop(1)).resolve()
    unittest.main()
