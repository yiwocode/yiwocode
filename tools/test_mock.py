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

    def test_turn_budget(self):
        self.address = self.restart("--project-root", self.parent, "--mock-turns", "1")
        self.member = self.login(self.address, "member")
        other = self.request(self.address, "sessions", 201,
                             {**self.member, "Idempotency-Key": "other"},
                             dict(workspaceId=self.project["workspaceId"], profileId="mock"))[0]["id"]
        path = "sessions/" + other
        target = self.request(self.address, path + "/snapshot", 200, self.member)[0]["binding"]["bindingId"]
        first = self.request(self.address, self.path, 202, self.member, self.command)[0]
        busy = dict(self.command, sessionId=other)
        self.assertEqual(self.request(self.address, path + "/commands", 409, self.member, busy)[0]["code"],
                         "SESSION_BUSY")
        self.assertEqual(self.request(self.address, self.path, 202, self.member, self.command)[0], first)
        waiting = dict(busy, type="queue.add", payload=dict(busy["payload"], bindingId=target))
        self.request(self.address, path + "/commands", 202, self.member, waiting)
        deadline = time.monotonic() + 7
        while time.monotonic() < deadline:
            receipt = self.request(self.address, path + "/commands/send", 200, self.member)[0]
            if receipt["state"] == "completed":
                break
            time.sleep(0.08)
        self.assertEqual(receipt["state"], "completed")
        self.assertEqual(self.request(self.address, self.path + "/send", 200, self.member)[0]["state"],
                         "completed")

    def test_two_slots_with_a_resident_ceiling(self):
        settings = self.parent / "limits.toml"
        settings.write_text('[server]\nmock_turns = "2"\nmock_residents = "1"\n', encoding="utf-8")
        self.address = self.restart("--project-root", self.parent, "--config", settings,
                                    "--mock-residents", "2")
        member = self.login(self.address, "member")
        paths = [self.path]
        for n in range(2):
            sid = self.request(self.address, "sessions", 201,
                               {**member, "Idempotency-Key": f"extra-{n}"},
                               dict(workspaceId=self.project["workspaceId"], profileId="mock"))[0]["id"]
            paths.append("sessions/" + sid + "/commands")
        for i, path in enumerate(paths):
            self.request(self.address, path, 202 if i < 2 else 409, member,
                         dict(self.command, sessionId=path.split("/")[1]))
        deadline = time.monotonic() + 4
        while time.monotonic() < deadline:
            with closing(sqlite3.connect(self.db)) as db:
                if db.execute("SELECT count(*) FROM turns WHERE state='running'").fetchone() == (2,):
                    return
            time.sleep(0.04)
        self.fail("Expected two simultaneous active turns")

    def test_duplicate_parameters(self):
        from http.client import HTTPConnection
        import json

        headers = {**self.member, "Idempotency-Key": "duplicate", "Content-Type": "application/json"}
        session = "sessions/" + self.session
        create = dict(workspaceId=self.project["workspaceId"], profileId="mock", overrides="replace")
        preview = dict(overrides="replace")
        command = dict(self.command, payload=dict(self.command["payload"], overrides="replace"))
        with closing(sqlite3.connect(self.db)) as db:
            tables = ("sessions", "session_creation_audit", "bindings", "session_parameters", "commands",
                      "turn_parameters", "turns", "events", "outbox")
            def counts():
                return [db.execute("SELECT count(*) FROM " + table).fetchone()[0] for table in tables]

            before = counts()
            for path, data in [("sessions", create), (session + "/parameters", preview), (self.path, command)]:
                for raw in ['{"model":null,"model":"compact"}', '{"reasoning":"low","reasoning":"high"}',
                            r'{"model":"compact","m\u006fdel":"deterministic"}', '[]']:
                    body = json.dumps(data).replace('"replace"', raw).encode()
                    with closing(HTTPConnection(*self.address, timeout=5)) as conn:
                        conn.request("POST", "/api/v1/" + path, body, headers if path != self.path else
                                     {**self.member, "Content-Type": "application/json"})
                        response = conn.getresponse()
                        self.assertEqual(response.status, 400, path)
                        self.assertEqual(json.loads(response.read())["code"], "INVALID_ARGUMENT")
            self.assertEqual(counts(), before)

    def test_parameters(self):
        initial = dict(workspaceId=self.project["workspaceId"], profileId="mock",
                       overrides=dict(model="compact", reasoning="high"))
        headers = {**self.member, "Idempotency-Key": "configured"}
        created = self.request(self.address, "sessions", 201, headers, initial)[0]
        self.assertEqual(self.request(self.address, "sessions", 201, headers, initial)[0], created)
        self.request(self.address, "sessions", 409, headers, dict(initial, overrides={}))
        self.session = created["id"]
        self.subscribe["sessionId"] = self.session
        path = "sessions/" + self.session
        preview = path + "/parameters"
        commands = path + "/commands"
        self.request(self.address, preview, 404, self.admin, dict(overrides={}))
        payload = self.command["payload"]

        def settings(overrides):
            return self.request(self.address, preview, 200, self.member, dict(overrides=overrides))[0]

        baseline = dict(model="compact", reasoning="high", restartFields=["model"], restartRequired=True)
        self.assertEqual(settings({}), baseline)
        self.assertEqual(settings(dict(model="deterministic")), dict(baseline, model="deterministic"))
        self.assertEqual(settings(dict(reasoning="low")), dict(baseline, reasoning="low", restartRequired=False))
        for bad in [dict(model="other"), dict(reasoning=None), dict(reasoning="max"),
                    dict(tools=["shell"]), dict(sandbox="off"), dict(permissions="all"),
                    dict(executable="secret-marker"), dict(model=1), dict(reasoning={"x": True})]:
            self.request(self.address, "sessions", 400, headers, dict(initial, overrides=bad))
            self.request(self.address, preview, 400, self.member, dict(overrides=bad))
            response = self.request(self.address, commands, 400, self.member,
                                    dict(self.command, sessionId=self.session, payload=dict(payload, overrides=bad)))[0]
            self.assertNotIn("secret-marker", str(response))
        with closing(sqlite3.connect(self.db)) as db:
            for table in ("commands", "turns", "outbox", "turn_parameters"):
                self.assertEqual(db.execute("SELECT count(*) FROM " + table).fetchone(), (0,))

        self.address = self.restart()
        for index, (overrides, expected) in enumerate([
                (dict(model="deterministic", reasoning="low"), "Mock reply."),
                (None, "Mock deep OK."), (dict(reasoning="low"), "Mock OK.")]):
            state = self.snapshot(self.member)
            ws = self.follow(self.member, state["throughSeq"])
            turn = dict(self.command, sessionId=self.session, id="params-" + str(index),
                        expectedRevision=state["revision"])
            if overrides is not None:
                turn["payload"] = dict(payload, overrides=overrides)
            ack = self.request(self.address, commands, 202, self.member, turn)[0]
            self.assertEqual(self.request(self.address, commands, 202, self.member, turn)[0], ack)
            self.until(ws, "turn.completed")
            self.assertEqual(self.snapshot(self.member)["recentItems"][-1]["text"], expected)
            self.assertEqual(settings({}), baseline)
        with closing(sqlite3.connect(self.db)) as db:
            self.assertEqual(db.execute("SELECT model,reasoning FROM turn_parameters ORDER BY rowid").fetchall(),
                             [("deterministic", "low"), ("compact", "high"), ("compact", "low")])
            with self.assertRaises(sqlite3.IntegrityError):
                db.execute("UPDATE turn_parameters SET model='compact'")
        self.membership(self.project, "member", "view", 2, "read")
        self.request(self.address, preview, 403, self.member, dict(overrides={}))
        self.request(self.address, commands, 403, self.member, turn)

    def test_versioned_profiles(self):
        path = "projects/" + self.project["id"] + "/profiles"
        first = dict(name="First", executable="mock", environment="standard", model="deterministic")
        second = dict(name="Second", executable="mock", environment="alternate", model="compact")

        def save(alias, body, key, edit=None, actor=None, status=200):
            headers = {**(actor or self.admin), "Idempotency-Key": key}
            if edit is not None:
                headers["If-Match"] = f'"{edit}"'
            return self.request(self.address, path + "/" + alias, status, headers, body, method="PUT")[0]

        def start(alias, key):
            session = self.request(self.address, "sessions", 201, {**self.member, "Idempotency-Key": key},
                                   dict(workspaceId=self.project["workspaceId"], profileId=alias))[0]
            self.session = session["id"]
            self.subscribe["sessionId"] = self.session
            ws = self.follow(self.member, 0)
            self.request(self.address, "sessions/" + self.session + "/commands", 202, self.member,
                         dict(self.command, sessionId=self.session))
            self.until(ws, "turn.started")
            return ws, session

        save("mock-a", first, "deny", actor=self.member, status=403)
        for key in ["credential", "credentialRef", "apiKey", "env"]:
            bad = save("mock-a", {**first, key: "secret-marker"}, key, status=400)
            self.assertNotIn("secret-marker", str(bad))
        save("mock-a", dict(first, executable="/bin/sh"), "deny-path", status=400)
        save("mock-a", dict(first, environment="secret-marker"), "deny-env", status=400)
        saved = save("mock-a", first, "one")
        self.assertEqual(saved, save("mock-a", first, "one"))
        save("mock-b", second, "one", status=409)
        save("mock-b", second, "two")
        rename = save("mock-a", dict(first, name="Renamed"), "rename", 1)
        self.assertEqual((rename["editRevision"], rename["revision"]), (2, 1))
        save("mock-a", second, "stale", 1, status=409)
        save("mock-a", second, "member", 2, actor=self.member, status=403)
        ws, old = start("mock-a", "old")
        updated = save("mock-a", dict(second, name="Updated"), "replace", 2)
        self.assertEqual((updated["editRevision"], updated["revision"]), (3, 2))
        self.until(ws, "turn.completed")
        self.assertEqual(self.snapshot(self.member)["recentItems"][-1]["text"], "Mock reply.")
        detail = self.request(self.address, "sessions/" + old["id"], 200, self.member)[0]
        self.assertEqual((detail["profileRevision"], detail["model"]), (1, "deterministic"))
        selected = dict(workspaceId=self.project["workspaceId"], profileId="mock-a",
                        model="deterministic", profileRevision=1)
        headers = {**self.member, "Idempotency-Key": "selection"}
        with closing(sqlite3.connect(self.db)) as db:
            count = db.execute("SELECT count(*) FROM sessions").fetchone()
        self.request(self.address, "sessions", 404, headers, selected)
        self.request(self.address, "sessions", 409, headers, dict(selected, model="compact"))
        for invalid in (None, 0, -1, 9007199254740992, "2"):
            self.request(self.address, "sessions", 400, headers, dict(selected, profileRevision=invalid))
        with closing(sqlite3.connect(self.db)) as db:
            self.assertEqual(db.execute("SELECT count(*) FROM sessions").fetchone(), count)
        self.request(self.address, "sessions", 201, headers, dict(selected, model="compact", profileRevision=2))
        self.address = self.restart()
        choices = self.request(self.address, path, 200, self.member)[0]["items"]
        self.assertEqual([item["id"] for item in choices], ["mock", "mock-a", "mock-b"])
        self.assertNotIn("environment", str(choices))
        self.request(self.address, path + "/mock-a/models/deterministic", 404, self.member)
        self.request(self.address, path + "/mock-a/models/compact", 200, self.member)
        self.request(self.address, "sessions", 409, {**self.member, "Idempotency-Key": "old"},
                     dict(workspaceId=self.project["workspaceId"], profileId="mock-a"))
        (self.parent / "other").mkdir()
        other = self.register("other", "other")
        self.request(self.address, "sessions", 404, {**self.admin, "Idempotency-Key": "cross-project"},
                     dict(workspaceId=other["workspaceId"], profileId="mock-a"))
        previous = self.snapshot(self.member)
        watcher = self.follow(self.member, previous["throughSeq"])
        self.request(self.address, "sessions/" + old["id"] + "/commands", 202, self.member,
                     dict(self.command, id="after-edit", sessionId=old["id"], expectedRevision=previous["revision"]))
        self.until(watcher, "turn.completed")
        self.assertEqual(self.snapshot(self.member)["recentItems"][-1]["text"], "Mock reply.")
        for alias, revision in [("mock-b", 1), ("mock-a", 2)]:
            ws, current = start(alias, alias)
            self.assertEqual((current["profileRevision"], current["model"]), (revision, "compact"))
            self.until(ws, "turn.completed")
            self.assertEqual(self.snapshot(self.member)["recentItems"][-1]["text"], "Alt OK.")
        with closing(sqlite3.connect(self.db)) as db:
            self.assertEqual(db.execute("SELECT count(*) FROM profile_versions").fetchone(), (3,))
            self.assertEqual(db.execute("SELECT reason FROM profile_edits ORDER BY rowid").fetchall(),
                             [("create",), ("create",), ("metadata",), ("launch",)])
            with self.assertRaises(sqlite3.IntegrityError):
                db.execute("UPDATE profile_versions SET model='compact'")
            self.assertEqual(db.execute("PRAGMA foreign_key_check").fetchall(), [])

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
