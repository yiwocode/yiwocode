"""A complete Mock session through the public release boundary."""

from concurrent.futures import ThreadPoolExecutor
from contextlib import closing
from http.client import HTTPConnection
import hashlib
import json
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

    def handoff_targets(self):
        for name, model in [("mock-alt", "compact"), ("mock-wide", "deterministic")]:
            path = f"projects/{self.project['id']}/profiles/{name}"
            self.request(self.address, path, 200, {**self.admin, "Idempotency-Key": name},
                         dict(name="Private display", executable="mock", environment="alternate", model=model),
                         method="PUT")
        return f"sessions/{self.session}/handoffs/preview"

    def hold_request(self, route, revision, status=200, body=None, actor=None, method="POST"):
        headers = {**(actor or self.member), "If-Match": f'"{revision}"'}
        return self.request(self.address, route, status, headers, body, method=method)[0]

    def pending_transfer(self, outcome="accept"):
        route = self.handoff_targets().removesuffix("/preview")
        self.address = self.restart("--project-root", self.parent, "--mock-runtime", "paused",
                                    "--mock-handoff", outcome)
        self.member = self.login(self.address, "member")
        binding = self.snapshot(self.member)["binding"]["bindingId"]
        queue = dict(self.command, type="queue.add", payload=dict(bindingId=binding,
                     content=[dict(type="text", text="source-only")]))
        ack = self.request(self.address, self.path, 202, self.member, queue)[0]
        held = self.hold_request(route, ack["revision"], body=dict(targetProfileId="mock-wide",
                                 summary="reviewed text", firstMessage="第一条消息"))
        confirm = dict(self.command, type="handoff.confirm", id="accept", expectedRevision=held["revision"],
                       payload=dict(previewId=held["previewId"]))
        return held, confirm

    def empty_preview(self, profile):
        return self.hold_request(f"sessions/{self.session}/handoffs", self.snapshot(self.member)["revision"],
                                 body=dict(targetProfileId=profile, mode="Empty"))

    def switch(self, held, key):
        command = dict(self.command, id=key, type="handoff.confirm", expectedRevision=held["revision"],
                       payload=dict(previewId=held["previewId"]))
        self.request(self.address, self.path, 202, self.member, command)
        return self.request(self.address, self.path+"/"+key, 200, self.member)[0]

    def test_change_attribution(self):
        route = f"sessions/{self.session}/changes"

        def changes(actor, status=200, suffix=""):
            return self.request(self.address, route + suffix, status, actor)[0]

        self.assertEqual(changes(self.member), dict(items=[], nextCursor=None))
        self.assertEqual(changes(self.member, suffix="?view=turns"), dict(items=[], partial=False))
        changes(self.admin, 404, "?view=turns")
        changes(self.admin, 404)
        self.handoff_targets()
        self.address = self.restart("--project-root", self.parent, "--mock-runtime", "changes")
        source = self.snapshot(self.member)["binding"]["bindingId"]
        watch = self.follow(self.member, 0)
        self.request(self.address, self.path, 202, self.member, self.command)
        self.until(watch, "tool.started")
        # Independent workspace activity cannot supply a tool identity.
        root = self.parent / "timeline"
        (root / "outside.txt").write_bytes(b"independent")
        (root / "mixed.txt").write_bytes(b"concurrent")
        delivered = self.until(watch, "turn.completed")
        replay = self.request(self.address, f"sessions/{self.session}/events?epoch=initial&afterSeq=0",
                              200, self.member)[0]
        for projection in (delivered, replay):
            self.assertIn("tool.completed", str(projection))
            self.assertNotIn("fileEvidence", str(projection))
            self.assertNotIn("reported.txt", str(projection))
        original = changes(self.member)
        self.assertIsNone(original["nextCursor"])
        self.assertTrue(all(item["fixture"] for item in original["items"]))
        self.request(self.address, route + "?cursor=0", 426, self.member, version=2)
        self.assertEqual(changes(self.member, suffix="?cursor=0"), original)
        self.assertEqual(len(original["items"]), 4)
        rows = {row["path"]: row for row in original["items"]}
        self.assertEqual(set(rows), {"reported.txt", "outside.txt", "unknown.txt", "mixed.txt"})
        self.assertEqual(rows["reported.txt"]["bindingId"], source)
        self.assertEqual(rows["reported.txt"]["source"], "toolReported")
        self.assertEqual(rows["outside.txt"]["source"], "external")
        self.assertEqual(rows["unknown.txt"]["source"], "unknown")
        self.assertEqual(rows["mixed.txt"]["source"], "unknown")
        self.assertEqual(rows["mixed.txt"]["evidence"], ["toolReport", "external"])
        for key in ("outside.txt", "mixed.txt", "unknown.txt"):
            self.assertNotIn("bindingId", rows[key])
        self.assertNotIn("independent", str(original))
        changes(self.member, 400, "?cursor=-1")
        self.assertEqual(self.switch(self.empty_preview("mock-alt"), "depart")["state"], "completed")
        self.assertNotEqual(self.snapshot(self.member)["binding"]["bindingId"], source)
        self.assertEqual(changes(self.member), original)
        self.address = self.restart("--project-root", self.parent, "--mock-runtime", "auto")
        self.assertEqual(changes(self.member), original)
        self.membership(self.project, "peer", "view", 2, "access")
        peer = self.login(self.address, "peer")
        self.request(self.address, f"sessions/{self.session}/members/peer", 200,
                     {**self.member, "If-Match": '"2"', "Idempotency-Key": "share"},
                     dict(scope="view", approve=False), method="PUT")
        changes(peer, 403)
        changes(peer, 403, "?view=turns")
        self.membership(self.project, "member", "view", 3, "downgrade")
        changes(self.member, 403)
        changes(self.member, 403, "?view=turns")
        self.membership(self.project, "member", None, 4, "revoke")
        changes(self.member, 404)
        changes(self.member, 404, "?view=turns")

    def test_change_attribution_pages(self):
        route = f"sessions/{self.session}/changes"
        self.handoff_targets()

        def run_turn(key):
            snapshot = self.snapshot(self.member)
            watch = self.follow(self.member, snapshot["throughSeq"])
            request = dict(self.command, id=key, expectedRevision=snapshot["revision"])
            self.request(self.address, self.path, 202, self.member, request)
            self.until(watch, "turn.completed")

        run_turn("ordinary")
        self.assertEqual(self.request(self.address, route, 200, self.member)[0]["items"], [])
        self.address = self.restart("--project-root", self.parent, "--mock-runtime", "changes")
        original = self.snapshot(self.member)["binding"]["bindingId"]
        run_turn("source")
        self.assertEqual(self.switch(self.empty_preview("mock-alt"), "switch")["state"], "completed")
        current = self.snapshot(self.member)["binding"]["bindingId"]
        run_turn("target")
        self.assertNotEqual(original, current)
        result = self.request(self.address, route, 200, self.member)[0]
        self.assertIsNotNone(result["nextCursor"])
        rows = list(result["items"])
        while result["nextCursor"] is not None:
            result = self.request(self.address, route + "?cursor=" + result["nextCursor"], 200, self.member)[0]
            rows.extend(result["items"])
        self.assertEqual(len(rows), 8)
        self.assertEqual([r["bindingId"] for r in rows if "bindingId" in r], [original, current])
        self.assertEqual(len({(r["path"], r["seq"]) for r in rows}), 8)

    def test_display_durable_and_caught_up(self):
        path = "sessions/" + self.session
        headers = {**self.member, "Yiwo-Display-Kinds": "metric,widget,status"}
        def current():
            v = self.request(self.address, path + "/snapshot", 200, headers)[0]
            d = v["display"]
            self.assertEqual((d["sessionId"], d["bindingId"], d["throughSeq"]),
                             (self.session, v["binding"]["bindingId"], v["throughSeq"]))
            return d

        self.handoff_targets()
        initial = current()
        self.assertEqual(initial["items"], [])
        self.assertNotIn("display", self.snapshot(self.member))
        legacy = self.follow(self.member, 0)
        for i in range(2):
            revision = self.snapshot(self.member)["revision"]
            command = dict(self.command, id=f"turn-{i}", expectedRevision=revision)
            self.request(self.address, self.path, 202, self.member, command)
            events = self.until(legacy, "turn.completed")
            self.assertTrue(all(e["kind"] == "event" and "usage" not in e["payload"] for e in events))
        latest = current()
        self.assertGreater(latest["serial"], initial["serial"])
        def totals(d):
            return {(i["key"], i["scope"]): i["value"] for i in d["items"]}
        self.assertEqual(totals(latest)[("usage.output", "binding")], 168)
        self.assertEqual(totals(latest)[("usage.output", "turn")], 84)
        self.assertEqual(totals(latest)[("usage.cost", "turn")], 0)
        self.address = self.restart("--project-root", self.parent, "--mock-runtime", "auto")
        self.assertEqual(current(), latest)
        ws = self.connect(self.member)
        sub = dict(self.subscribe, displayKinds=["metric", "status", "widget", "future"])
        ws.send(sub)
        ack = ws.read()
        self.assertEqual(ack["displayKinds"], ["metric", "status", "widget"])
        # Delay the reader during replay. Only one current frame after catch-up.
        time.sleep(.15)
        page = self.request(self.address, path + "/events?epoch=initial&afterSeq=0", 200, headers)[0]
        self.assertEqual(len(page["items"]), ack["highSeq"])
        for seq, expected in enumerate(page["items"], 1):
            self.assertEqual(expected["seq"], seq)
            self.assertEqual(ws.read(), expected)
        self.assertEqual([e["payload"]["usage"]["items"][0]["value"] for e in page["items"]
                          if e["type"] == "turn.completed"], [84, 84])
        self.assertEqual(ws.read(), latest)
        ws.send(dict(sub, afterSeq=latest["throughSeq"], displayKinds=["widget"]))
        self.assertEqual(ws.read()["displayKinds"], ["widget"])
        self.assertEqual(ws.read()["items"], [])
        held = self.empty_preview("mock-alt")
        self.switch(held, "swap")
        changed = current()
        self.assertNotEqual(changed["bindingId"], latest["bindingId"])
        self.assertEqual(changed["items"], [])
        for _ in range(32):
            msg = ws.read()
            if msg["kind"] == "display" and msg["bindingId"] == changed["bindingId"]:
                self.assertEqual(msg, changed)
                break
        else:
            self.fail("Missing new binding view")
        ws.send(dict(sub, afterSeq=changed["throughSeq"]))
        self.assertEqual(ws.read()["type"], "session.subscribed")
        self.assertEqual(ws.read(), changed)
        ws.send(dict(sub, displayKinds=["metric", "metric"]))
        self.assertEqual(ws.read()["code"], "INVALID_ARGUMENT")
        self.assertGreater(changed["serial"], latest["serial"])
        # A late old-binding replay is historical only. The current
        # snapshot still points to the empty destination.
        old = self.request(self.address, path + "/events?epoch=initial&afterSeq=0", 200, headers)[0]
        for event in old["items"]:
            if event["type"] == "turn.completed":
                self.assertEqual(event["payload"]["usage"]["bindingId"], latest["bindingId"])
        self.assertEqual(current(), changed)
        watcher = self.follow(self.member, changed["throughSeq"])
        self.request(self.address, self.path, 202, self.member,
                     dict(self.command, id="new-profile", expectedRevision=self.snapshot(self.member)["revision"]))
        self.until(watcher, "turn.completed")
        self.assertEqual(totals(current())[("usage.output", "binding")], 84)
        self.request(self.address, path + "/snapshot", 400,
                     {**self.member, "Yiwo-Display-Kinds": "metric,metric"})

    def test_display_bursts_are_independent_of_event_sequence(self):
        self.address = self.restart("--project-root", self.parent, "--mock-runtime", "interactive")
        watcher = self.follow(self.member, 0)
        self.request(self.address, self.path, 202, self.member, self.command)
        self.until(watcher, "input.requested")
        before = self.snapshot(self.member)
        ws = self.connect(self.member)
        sub = dict(self.subscribe, afterSeq=before["throughSeq"], displayKinds=["progress"])
        ws.send(sub)
        self.assertEqual(ws.read()["displayKinds"], ["progress"])
        a = ws.read()
        time.sleep(.35)
        b = ws.read()
        for d in (a, b):
            self.assertEqual((d["kind"], d["throughSeq"]), ("display", before["throughSeq"]))
            self.assertEqual(len(d["items"]), 1)
            self.assertEqual(d["items"][0]["kind"], "progress")
        self.assertGreaterEqual(b["serial"] - a["serial"], 32)
        self.assertEqual(self.snapshot(self.member), before)
        again = self.connect(self.member)
        again.send(sub)
        self.assertEqual(again.read()["highSeq"], before["throughSeq"])
        latest = again.read()
        self.assertGreaterEqual(latest["serial"], b["serial"])
        self.assertEqual(latest["throughSeq"], b["throughSeq"])
        # Queue a replacement while earlier work may still be in TCP.
        again.send(dict(sub, displayKinds=["widget"]))
        for _ in range(32):
            message = again.read()
            if message["type"] == "session.subscribed":
                self.assertEqual(message["displayKinds"], ["widget"])
                break
        else:
            self.fail("Missing replacement acknowledgement")
        self.assertEqual(again.read()["items"][0]["kind"], "widget")
        with closing(sqlite3.connect(self.db)) as db:
            self.assertEqual(db.execute("SELECT count(*) FROM events WHERE payload LIKE '%mock.progress%'").fetchone(), (0,))

    def test_display_private_and_revoked(self):
        self.address = self.restart("--project-root", self.parent, "--mock-runtime", "interactive")
        self.membership(self.project, "peer", "execute", 2, "permit")
        peer = self.login(self.address, "peer")
        path = "sessions/" + self.session
        route = path + "/members/peer"
        self.request(self.address, route, 200, {**self.member, "If-Match": '"1"', "Idempotency-Key": "view"},
                     dict(scope="view", approve=False), method="PUT")
        watch = self.follow(self.member, 0)
        self.request(self.address, self.path, 202, self.member, self.command)
        self.until(watch, "input.requested")
        def current(actor, status=200):
            return self.request(self.address, path + "/snapshot", status,
                                {**actor, "Yiwo-Display-Kinds": "widget,status,metric"})[0]
        owner = current(self.member)["display"]
        self.assertIn("ext.mock.note", str(owner))
        self.assertEqual(owner["contextCoverage"], "partial")
        self.assertIn("context.percent", str(owner))
        view = current(peer)["display"]
        self.assertNotIn("ext.mock.note", str(view))
        self.assertNotIn("context.", str(view))
        ws = self.connect(peer)
        ws.send(dict(self.subscribe, afterSeq=view["throughSeq"], displayKinds=["widget","status","metric"]))
        self.assertEqual(ws.read()["type"], "session.subscribed")
        self.assertEqual(ws.read(), view)
        self.request(self.address, route, 204, {**self.member, "If-Match": '"2"', "Idempotency-Key": "remove"},
                     method="DELETE")
        self.assertIsNone(ws.read())
        current(peer,404)
        with closing(sqlite3.connect(self.db)) as db:
            self.assertEqual(db.execute("SELECT count(*) FROM events WHERE payload LIKE '%ext.mock.note%'").fetchone(), (0,))

    def test_return_to_earlier_provider(self):
        route = self.handoff_targets().removesuffix("/preview")
        watch = self.follow(self.member, 0)
        self.request(self.address, self.path, 202, self.member, self.command)
        self.until(watch, "turn.completed")
        first = self.snapshot(self.member)
        away = self.empty_preview("mock-alt")
        self.assertIsNone(away["previousCoverage"])
        self.assertEqual(away["missingTurnIds"], [])
        self.assertEqual(self.switch(away, "depart")["state"], "completed")
        self.address = self.restart("--project-root", self.parent, "--mock-runtime", "interactive")
        self.membership(self.project, "peer", "execute", 2, "permit")
        members = f"sessions/{self.session}/members"
        self.request(self.address, members+"/peer", 200,
                     {**self.member, "If-Match": '"2"', "Idempotency-Key": "grant"},
                     dict(scope="control", approve=True), method="PUT")
        ids = []
        for index in range(2):
            state = self.snapshot(self.member)
            watch = self.follow(self.member, state["throughSeq"])
            self.request(self.address, self.path, 202, self.member,
                         dict(self.command, id=f"work-{index}", expectedRevision=state["revision"]))
            self.until(watch, "input.requested")
            active = self.snapshot(self.member)
            ids.append(active["activeTurn"]["turnId"])
            self.hold_request(route, active["revision"], 409, dict(targetProfileId="mock", mode="Empty"))
            for op, reply in [("input.respond", dict(inputId=active["inputs"][0]["inputId"], value="private-value")),
                              ("approval.respond", dict(approvalId=active["approvals"][0]["approvalId"], decision="allow"))]:
                self.request(self.address, self.path, 202, self.member,
                             dict(self.command, id=f"{op}-{index}", type=op,
                                  expectedRevision=self.snapshot(self.member)["revision"], payload=reply))
            self.until(watch, "turn.completed")
        self.address = self.restart("--project-root", self.parent, "--mock-runtime", "paused")
        work = self.snapshot(self.member)
        queued = dict(self.command, id="source-queue", type="queue.add", expectedRevision=work["revision"],
                      payload=dict(bindingId=work["binding"]["bindingId"], content=[dict(type="text", text="private-queue")]))
        entry = self.request(self.address, self.path, 202, self.member, queued)[0]
        back = self.empty_preview("mock")
        self.assertEqual(back["previousCoverage"], first["throughSeq"])
        self.assertEqual(back["missingTurnIds"], ids)
        self.assertEqual(back["heldEntryIds"], [entry["entryId"]])
        self.assertTrue(back["newContext"])
        self.assertIn("workspaceVisible", back["risks"])
        self.assertEqual(back["transfer"], dict(mode="Empty"))
        self.assertNotIn("private-", str(back))
        self.assertEqual(self.hold_request(route+"/"+back["previewId"]+"/verify", back["revision"]), back)
        self.assertEqual(self.switch(back, "return")["state"], "completed")
        self.address = self.restart("--project-root", self.parent, "--mock-runtime", "auto")
        result = self.snapshot(self.member)
        self.assertEqual(result["sessionId"], first["sessionId"])
        self.assertEqual(result["binding"]["profileId"], "mock")
        self.assertEqual(result["recentItems"], work["recentItems"])
        self.assertEqual(result["recentItems"][:2], first["recentItems"])
        self.assertEqual([v["attribution"]["execution"]["profileId"] for v in result["recentItems"][::2]],
                         ["mock", "mock-alt", "mock-alt"])
        self.assertEqual(result["approvals"]+result["inputs"], [])
        self.assertEqual(result["queue"][0]["state"], "blocked")
        self.assertEqual(result["queue"][0]["bindingId"], work["binding"]["bindingId"])
        self.assertEqual(self.request(self.address, members, 200, self.member)[0]["items"],
                         [dict(userId="peer", scope="view", approve=False)])
        self.request(self.address, self.path, 409, self.member, dict(self.command, id="old-decision",
                     expectedRevision=result["revision"], type="approval.respond", payload=reply))
        with closing(sqlite3.connect(self.db)) as db:
            self.assertEqual(db.execute("SELECT count(DISTINCT native_id) FROM bindings").fetchone(), (3,))
            self.assertEqual(db.execute("SELECT count(*) FROM available_dispatch").fetchone(), (0,))
            wire = b'{"mode":"Empty"}'
            self.assertEqual(db.execute("SELECT received_hash,received_bytes FROM handoff_outcomes").fetchall(),
                             [(hashlib.sha256(wire).digest(), len(wire))]*2)

    def test_return_coverage_ignores_failed_switches(self):
        route = self.handoff_targets().removesuffix("/preview")
        self.assertEqual(self.switch(self.empty_preview("mock-alt"), "away")["state"], "completed")
        draft = self.empty_preview("mock")
        self.assertEqual(draft["previousCoverage"], 0)
        self.assertEqual(draft["missingTurnIds"], [])
        self.hold_request(route+"/"+draft["previewId"], draft["revision"], method="DELETE")
        state = self.snapshot(self.member)
        watch = self.follow(self.member, state["throughSeq"])
        promoted = self.request(self.address, self.path, 202, self.member,
                                dict(self.command, id="promote", type="queue.add", expectedRevision=state["revision"],
                                     payload=dict(self.command["payload"], bindingId=state["binding"]["bindingId"])))[0]
        self.until(watch, "turn.completed")
        self.address = self.restart("--project-root", self.parent, "--mock-runtime", "paused", "--mock-handoff", "reject")
        self.assertEqual(self.switch(self.empty_preview("mock"), "reject")["state"], "failed")
        self.address = self.restart("--project-root", self.parent, "--mock-runtime", "paused", "--mock-handoff", "lose-reply")
        uncertain = self.switch(self.empty_preview("mock"), "lost")
        self.assertEqual(uncertain["state"], "unknown")
        resolve = dict(self.command, id="closed", type="dispatch.resolve", expectedRevision=self.snapshot(self.member)["revision"],
                       payload=dict(decision="closeWithoutRetry", acknowledgeRisk=True, attemptId=uncertain["attempt"]["attemptId"]))
        self.request(self.address, self.path, 202, self.member, resolve)
        self.address = self.restart("--project-root", self.parent, "--mock-runtime", "auto")
        state = self.snapshot(self.member)
        watch = self.follow(self.member, state["throughSeq"])
        turn = self.request(self.address, self.path, 202, self.member,
                            dict(self.command, expectedRevision=state["revision"]))[0]
        self.until(watch, "turn.completed")
        back = self.empty_preview("mock")
        self.assertEqual(back["previousCoverage"], 0)
        self.assertEqual(back["missingTurnIds"], [promoted["entryId"], turn["turnId"]])
        self.assertEqual(self.switch(back, "back")["state"], "completed")
        alias = f"projects/{self.project['id']}/profiles/mock-alt"
        self.request(self.address, alias, 200, {**self.admin, "Idempotency-Key":"change", "If-Match":'"1"'},
                     dict(name="Other", environment="standard", executable="mock", model="deterministic"), method="PUT")
        again = self.empty_preview("mock-alt")
        self.assertEqual(again["targetProfileRevision"], 2)
        self.assertEqual(again["previousCoverage"], back["sourceThroughSeq"])
        self.assertEqual(again["missingTurnIds"], [])
        self.assertEqual(self.switch(again, "depart-again")["state"], "completed")
        self.assertEqual(self.empty_preview("mock")["missingTurnIds"], [])

    def test_handoff_delivery_race(self):
        held, confirm = self.pending_transfer()
        other = self.login(self.address, "member")
        self.request(self.address, self.path, 404, other, confirm)
        self.request(self.address, self.path, 409, self.member, dict(confirm, expectedRevision=1))
        sock = self.connect(self.member)
        def post():
            with closing(HTTPConnection(*self.address, timeout=5)) as conn:
                conn.request("POST", "/api/v1/"+self.path, json.dumps(confirm),
                             {**self.member, "Content-Type":"application/json"})
                return json.loads(conn.getresponse().read())

        with ThreadPoolExecutor(max_workers=1) as pool:
            http = pool.submit(post)
            sock.send(dict(confirm, id="websocket"))
            replies = [http.result(), sock.read()]
        ack, = [v for v in replies if v["kind"] == "ack"]
        rejected, = [v for v in replies if v["kind"] == "error"]
        self.assertEqual(rejected["code"], "PREVIEW_EXPIRED")
        winner = dict(confirm, id=ack["requestId"])
        self.assertEqual(self.request(self.address, self.path, 202, self.member, winner)[0], ack)
        self.request(self.address, self.path, 409, self.member, dict(winner, payload=dict(previewId="0"*64)))
        receipt = self.request(self.address, self.path+"/"+winner["id"], 200, self.member)[0]
        self.assertEqual(receipt["state"], "completed")
        self.assertEqual(receipt["ack"], ack)
        self.assertEqual(receipt["attempt"], dict(attemptId=ack["handoffAttemptId"], operation="handoff.confirm",
                         bindingId=held["sourceBindingId"], state="completed"))
        self.assertNotIn("turnId", ack)
        self.request(self.address, self.path+"/"+winner["id"], 404, other)
        current = self.snapshot(self.member)
        self.assertIsNone(current["handoff"])
        self.assertEqual(current["sessionId"], self.session)
        self.assertEqual(current["binding"]["profileId"], "mock-wide")
        self.assertNotEqual(current["binding"]["bindingId"], held["sourceBindingId"])
        self.assertEqual(current["queue"][0]["state"], "blocked")
        self.assertEqual(current["queue"][0]["bindingId"], held["sourceBindingId"])
        expected = json.dumps(held["transfer"], sort_keys=True, ensure_ascii=False, separators=(",",":")).encode()
        with closing(sqlite3.connect(self.db)) as db:
            self.assertEqual(db.execute("SELECT received_hash, received_bytes FROM handoff_outcomes").fetchall(),
                             [(hashlib.sha256(expected).digest(), len(expected))])
            self.assertEqual(db.execute("SELECT count(*) FROM handoff_attempts").fetchone(), (1,))
            self.assertEqual(db.execute("SELECT count(DISTINCT native_id) FROM bindings").fetchone(), (2,))
            self.assertEqual(db.execute("PRAGMA foreign_key_check").fetchall(), [])
        for private in (held["previewId"], "reviewed text", "第一条消息"):
            self.assertNotIn(private, json.dumps(receipt, ensure_ascii=False))
            self.assertNotIn(private.encode(), self.db.read_bytes())
        cancel = dict(self.command, type="queue.cancel", id="drop", expectedRevision=current["revision"],
                      payload=dict(entryId=held["heldEntryIds"][0]))
        self.request(self.address, self.path, 202, self.member, cancel)
        self.address = self.restart("--project-root", self.parent, "--mock-runtime", "auto")
        self.assertEqual(self.snapshot(self.member)["binding"], current["binding"])
        self.assertEqual(self.request(self.address, self.path, 202, self.member, winner)[0], ack)
        watch = self.follow(self.member, self.snapshot(self.member)["throughSeq"])
        start = dict(self.command, id="new", expectedRevision=self.snapshot(self.member)["revision"])
        self.request(self.address, self.path, 202, self.member, start)
        self.until(watch, "turn.completed")
        self.assertEqual(len(self.snapshot(self.member)["recentItems"]), 2)

    def test_handoff_delivery_rejection(self):
        held, confirm = self.pending_transfer("reject")
        self.request(self.address, self.path, 202, self.member, confirm)
        self.assertEqual(self.request(self.address, self.path+"/accept", 200, self.member)[0]["state"], "failed")
        state = self.snapshot(self.member)
        self.assertEqual(state["binding"]["bindingId"], held["sourceBindingId"])
        self.assertIsNone(state["handoff"])
        with closing(sqlite3.connect(self.db)) as db:
            self.assertEqual(db.execute("SELECT count(*) FROM available_dispatch").fetchone(), (1,))
            self.assertEqual(db.execute("SELECT received_hash FROM handoff_outcomes").fetchall(), [(None,)])
            self.assertEqual(db.execute("SELECT count(*) FROM bindings").fetchone(), (1,))

    def test_handoff_delivery_lost(self):
        held, confirm = self.pending_transfer("lose-reply")
        ack = self.request(self.address, self.path, 202, self.member, confirm)[0]
        self.address = self.restart("--project-root", self.parent, "--mock-runtime", "auto")
        self.assertEqual(self.request(self.address, self.path, 202, self.member, confirm)[0], ack)
        state = self.snapshot(self.member)
        self.assertEqual(state["handoff"]["state"], "unknown")
        self.assertEqual(state["handoff"]["attemptId"], ack["handoffAttemptId"])
        self.assertEqual(state["binding"]["bindingId"], held["sourceBindingId"])
        pending = self.request(self.address, self.path+"/accept", 200, self.member)[0]
        self.assertEqual(pending["state"], "unknown")
        self.assertEqual(pending["attempt"], dict(attemptId=ack["handoffAttemptId"], operation="handoff.confirm",
                         bindingId=held["sourceBindingId"], state="unknown"))
        self.hold_request(f"sessions/{self.session}/handoffs", state["revision"], 409, dict(targetProfileId="mock-alt"))
        self.request(self.address, self.path, 409, self.member,
                     dict(self.command, id="another", expectedRevision=state["revision"]))
        resolve = dict(self.command, id="close", type="dispatch.resolve", expectedRevision=state["revision"],
                       payload=dict(decision="closeWithoutRetry", acknowledgeRisk=True, attemptId=ack["handoffAttemptId"]))
        closed = self.request(self.address, self.path, 202, self.member, resolve)[0]
        self.assertEqual(self.request(self.address, self.path, 202, self.member, resolve)[0], closed)
        receipt = self.request(self.address, self.path+"/accept", 200, self.member)[0]
        self.assertEqual(receipt["state"], "closed")
        resolution = self.request(self.address, self.path+"/close", 200, self.member)[0]
        self.assertEqual(receipt["attempt"], dict(attemptId=ack["handoffAttemptId"], operation="handoff.confirm",
                         bindingId=held["sourceBindingId"], state="closed"))
        self.assertEqual(receipt["attempt"], resolution["attempt"])
        self.assertNotIn("turnId", resolution["ack"])
        with closing(sqlite3.connect(self.db)) as db:
            self.assertEqual(db.execute("SELECT decision,risk_confirmed,previous_seq FROM handoff_closures").fetchall(),
                             [("closeWithoutRetry", 1, state["throughSeq"])])
        recovered = self.snapshot(self.member)
        self.assertIsNone(recovered["handoff"])
        self.assertEqual(recovered["queue"][0]["state"], "blocked")
        self.assertEqual(recovered["binding"], state["binding"])
        with closing(sqlite3.connect(self.db)) as db:
            self.assertEqual(db.execute("SELECT count(*) FROM handoff_attempts").fetchone(), (1,))
            self.assertEqual(db.execute("SELECT count(received_hash) FROM handoff_outcomes").fetchone(), (1,))
            self.assertEqual(db.execute("SELECT count(*) FROM dispatch_attempts").fetchone(), (0,))

    def test_handoff_delivery_write_failure(self):
        held, confirm = self.pending_transfer()
        def trigger(table):
            with closing(sqlite3.connect(self.db)) as db, db:
                db.execute("DROP TRIGGER IF EXISTS stop_transfer")
                if table:
                    db.execute(f"CREATE TRIGGER stop_transfer BEFORE INSERT ON {table} BEGIN SELECT RAISE(ABORT,'test'); END")
        trigger("handoff_attempts")
        self.request(self.address, self.path, 503, self.member, confirm)
        self.assertEqual(self.snapshot(self.member)["revision"], held["revision"])
        trigger("bindings")
        self.request(self.address, self.path, 504, self.member, confirm)
        trigger(None)
        self.address = self.restart("--project-root", self.parent, "--mock-runtime", "auto")
        state = self.snapshot(self.member)
        self.assertEqual(state["handoff"]["state"], "unknown")
        self.assertEqual(state["binding"]["bindingId"], held["sourceBindingId"])
        self.request(self.address, self.path, 202, self.member, confirm)
        self.request(self.address, self.path, 409, self.member,
                     dict(self.command, id="blocked", type="queue.cancel", expectedRevision=state["revision"],
                          payload=dict(entryId=held["heldEntryIds"][0])))
        with closing(sqlite3.connect(self.db)) as db:
            self.assertEqual(db.execute("SELECT count(*) FROM handoff_attempts").fetchone(), (1,))
            self.assertEqual(db.execute("SELECT count(*) FROM handoff_outcomes").fetchone(), (0,))
            self.assertEqual(db.execute("SELECT count(*) FROM available_dispatch").fetchone(), (0,))
            self.assertEqual(db.execute("SELECT count(*) FROM dispatch_attempts").fetchone(), (0,))

    def test_handoff_delivery_control(self):
        route = self.handoff_targets().removesuffix("/preview")
        self.membership(self.project, "peer", "execute", 2, "permit")
        path = f"sessions/{self.session}/members"
        def share(rev, status=200):
            self.request(self.address, path+"/peer", status,
                         {**self.member, "If-Match": f'"{rev}"', "Idempotency-Key": f"grant-{rev}"},
                         dict(scope="control", approve=True), method="PUT")
        share(1)
        held = self.hold_request(route, 1, body=dict(targetProfileId="mock-alt", mode="Empty"))
        confirm = dict(self.command, id="accept", type="handoff.confirm", expectedRevision=held["revision"],
                       payload=dict(previewId=held["previewId"]))
        self.request(self.address, self.path, 202, self.member, confirm)
        self.assertEqual(self.request(self.address, path, 200, self.member)[0]["items"],
                         [dict(userId="peer", scope="view", approve=False)])
        share(2, 409)
        self.assertEqual(self.request(self.address, path, 200, self.member)[0]["aclRevision"], 3)
        second = self.hold_request(route, self.snapshot(self.member)["revision"], body=dict(targetProfileId="mock-wide"))
        self.request(self.address, self.path, 202, self.member, dict(confirm, id="next", expectedRevision=second["revision"],
                     payload=dict(previewId=second["previewId"])))
        share(3, 409)
        self.assertEqual(self.request(self.address, path, 200, self.member)[0]["aclRevision"], 4)
        share(4)
        self.assertEqual(self.request(self.address, path, 200, self.member)[0]["items"],
                         [dict(userId="peer", scope="control", approve=True)])

    def test_handoff_delivery_full_history(self):
        route = self.handoff_targets().removesuffix("/preview")
        watch = self.follow(self.member, 0)
        self.request(self.address, self.path, 202, self.member, self.command)
        self.until(watch, "turn.completed")
        before = self.snapshot(self.member)
        timeline = f"sessions/{self.session}/events?epoch=initial&afterSeq=0"
        events = self.request(self.address, timeline, 200, self.member)[0]
        ids = [item["itemId"] for item in reversed(before["recentItems"])]
        held = self.hold_request(route, before["revision"], body=dict(targetProfileId="mock-alt", mode="Full",
                                 selection=ids, firstMessage="explicit-only"))
        confirm = dict(self.command, id="accept", type="handoff.confirm", expectedRevision=held["revision"],
                       payload=dict(previewId=held["previewId"]))
        self.request(self.address, self.path, 202, self.member, confirm)
        after = self.snapshot(self.member)
        self.assertEqual(after["binding"]["profileId"], "mock-alt")
        self.assertEqual(after["recentItems"], before["recentItems"])
        self.assertEqual(self.request(self.address, timeline, 200, self.member)[0]["items"], events["items"])
        expected = json.dumps(held["transfer"], sort_keys=True, ensure_ascii=False, separators=(",",":")).encode()
        with closing(sqlite3.connect(self.db)) as db:
            self.assertEqual(db.execute("SELECT received_hash,received_bytes FROM handoff_outcomes").fetchall(),
                             [(hashlib.sha256(expected).digest(), len(expected))])

    def test_handoff_delivery_creation_replay(self):
        route = self.handoff_targets().removesuffix("/preview")
        held = self.hold_request(route, 1, body=dict(targetProfileId="mock-alt"))
        confirm = dict(self.command, id="switch", type="handoff.confirm", expectedRevision=held["revision"],
                       payload=dict(previewId=held["previewId"]))
        self.request(self.address, self.path, 202, self.member, confirm)
        current = self.request(self.address, "sessions/"+self.session, 200, self.member)[0]
        headers = {**self.member, "Idempotency-Key":"new"}
        creation = dict(workspaceId=self.project["workspaceId"], profileId="mock")
        repeated = self.request(self.address, "sessions", 201, headers, creation)[0]
        self.assertEqual(repeated, current)
        self.request(self.address, "sessions", 409, headers, dict(creation, profileId="mock-alt"))

    def start_on_destination(self, runtime):
        route = self.handoff_targets().removesuffix("/preview")
        held = self.hold_request(route, 1, body=dict(targetProfileId="mock-wide"))
        confirm = dict(self.command, id="switch", type="handoff.confirm", expectedRevision=held["revision"],
                       payload=dict(previewId=held["previewId"]))
        self.request(self.address, self.path, 202, self.member, confirm)
        self.address = self.restart("--project-root", self.parent, "--mock-runtime", runtime)
        state = self.snapshot(self.member)
        self.assertEqual(state["binding"]["profileId"], "mock-wide")
        watch = self.follow(self.member, state["throughSeq"])
        ack = self.request(self.address, self.path, 202, self.member,
                           dict(self.command, expectedRevision=state["revision"]))[0]
        self.until(watch, "turn.started")
        return watch, ack

    def test_handoff_delivery_interactive(self):
        watch, _ = self.start_on_destination("interactive")
        self.until(watch, "input.requested")
        state = self.snapshot(self.member)
        self.assertTrue(state["inputs"] and state["approvals"])
        for kind, payload in [("input.respond", dict(inputId=state["inputs"][0]["inputId"], value="synthetic")),
                              ("approval.respond", dict(approvalId=state["approvals"][0]["approvalId"], decision="allow"))]:
            command = dict(self.command, id=kind, type=kind, expectedRevision=self.snapshot(self.member)["revision"],
                           payload=payload)
            self.request(self.address, self.path, 202, self.member, command)
        self.until(watch, "turn.completed")
        for kind in ("input.respond", "approval.respond"):
            self.assertEqual(self.request(self.address, self.path+"/"+kind, 200, self.member)[0]["state"], "completed")

    def test_handoff_delivery_steer(self):
        watch, ack = self.start_on_destination("follow-up")
        steer = dict(self.command, id="guide", type="turn.steer", expectedRevision=ack["revision"],
                     payload=dict(turnId=ack["turnId"], content=[dict(type="text", text="synthetic")]))
        self.request(self.address, self.path, 202, self.member, steer)
        self.until(watch, "turn.completed")
        self.assertEqual(self.request(self.address, self.path+"/guide", 200, self.member)[0]["state"], "completed")

    def test_handoff_delivery_follow_up(self):
        watch, ack = self.start_on_destination("follow-up")
        follow = dict(self.command, id="follow", type="turn.follow_up", expectedRevision=ack["revision"],
                      payload=dict(turnId=ack["turnId"], content=[dict(type="text", text="synthetic")]))
        self.request(self.address, self.path, 202, self.member, follow)
        deadline = time.monotonic()+4
        while time.monotonic() < deadline:
            saved = self.request(self.address, self.path+"/follow", 200, self.member)[0]
            if saved["state"] == "dispatched":
                break
            time.sleep(.04)
        self.assertEqual(saved["state"], "dispatched")
        stop = dict(self.command, id="stop", type="turn.interrupt", expectedRevision=self.snapshot(self.member)["revision"],
                    payload=dict(turnId=ack["turnId"]))
        self.request(self.address, self.path, 202, self.member, stop)
        self.until(watch, "turn.interrupted")
        self.assertEqual(self.request(self.address, self.path+"/follow", 200, self.member)[0]["state"], "completed")

    def test_handoff_delivery_stale(self):
        route = self.handoff_targets().removesuffix("/preview")
        ref = self.parent/"timeline"/"note"
        ref.write_text("before")
        held = self.hold_request(route, 1, body=dict(targetProfileId="mock-wide", references=["note"]))
        ref.write_text("after")
        confirm = dict(self.command, type="handoff.confirm", id="approve", expectedRevision=held["revision"],
                       payload=dict(previewId=held["previewId"]))
        self.request(self.address, self.path, 410, self.member, confirm)
        self.assertIsNone(self.snapshot(self.member)["handoff"])
        with closing(sqlite3.connect(self.db)) as db:
            self.assertEqual(db.execute("SELECT count(*) FROM commands").fetchone(), (0,))
            self.assertEqual(db.execute("SELECT count(*) FROM handoff_attempts").fetchone(), (0,))

    def test_preview_hold_cancel_and_restart(self):
        route = self.handoff_targets().removesuffix("/preview")
        self.address = self.restart("--project-root", self.parent, "--mock-runtime", "paused")
        self.member = self.login(self.address, "member")
        binding = self.snapshot(self.member)["binding"]["bindingId"]
        queue = dict(self.command, type="queue.add", payload=dict(bindingId=binding,
                     content=[dict(type="text", text="queue-private")]))
        ack = self.request(self.address, self.path, 202, self.member, queue)[0]
        body = dict(targetProfileId="mock-wide", summary="review-only", firstMessage="first-only")
        held = self.hold_request(route, ack["revision"], body=body)
        self.assertEqual(held["state"], "previewed")
        self.assertEqual(held["heldEntryIds"], [ack["entryId"]])
        self.assertNotIn("queue-private", json.dumps(held))
        rev = held["revision"]
        self.assertEqual(rev, ack["revision"]+1)
        preview = route + "/" + held["previewId"]
        state = self.snapshot(self.member)
        self.assertEqual(state["handoff"]["mode"], "Summary")
        self.assertEqual(state["revision"], rev)
        for private in (held["previewId"], "review-only", "first-only"):
            self.assertNotIn(private, json.dumps(state))
            self.assertFalse(private.encode() in self.db.read_bytes())
        self.hold_request(route, rev, 409, dict(body, summary="edit"))
        self.hold_request(preview, rev-1, 409, method="DELETE")
        other = self.login(self.address, "member")
        self.hold_request(preview, rev, 404, actor=other, method="DELETE")
        self.hold_request(preview+"/verify", rev, 404, actor=other)
        self.assertEqual(self.hold_request(preview+"/verify", rev), held)
        with closing(sqlite3.connect(self.db)) as db:
            self.assertEqual(db.execute("SELECT count(*) FROM dispatch_candidates").fetchone(), (1,))
            self.assertEqual(db.execute("SELECT count(*) FROM available_dispatch").fetchone(), (0,))
        for kind, payload in [("turn.start", self.command["payload"]), ("queue.cancel", dict(entryId=ack["entryId"]))]:
            self.request(self.address, self.path, 409, self.member,
                         dict(self.command, type=kind, id="blocked", expectedRevision=rev, payload=payload))
        self.assertEqual(self.request(self.address, self.path, 202, self.member, queue)[0], ack)
        self.assertEqual(self.snapshot(self.member), state)
        cancelled = self.hold_request(preview, rev, method="DELETE")
        self.assertEqual(cancelled["revision"], rev+1)
        self.assertEqual(cancelled["state"], "cancelled")
        with closing(sqlite3.connect(self.db)) as db:
            self.assertEqual(db.execute("SELECT count(*) FROM available_dispatch").fetchone(), (1,))
        self.hold_request(preview+"/verify", rev, 410)
        new = self.hold_request(route, rev+1, body=dict(body, summary="edit"))
        self.assertNotEqual(new["previewId"], held["previewId"])
        self.hold_request(preview+"/verify", rev, 410)
        with closing(sqlite3.connect(self.db)) as db:
            self.assertEqual(db.execute("SELECT count(*) FROM dispatch_attempts").fetchone(), (0,))
        self.address = self.restart("--project-root", self.parent, "--mock-runtime", "paused")
        self.member = self.login(self.address, "member")
        recovered = self.snapshot(self.member)
        self.assertIsNone(recovered["handoff"])
        self.assertEqual(recovered["revision"], new["revision"]+1)
        self.assertEqual(recovered["queue"], state["queue"])
        self.hold_request(route+"/"+new["previewId"]+"/verify", new["revision"], 410)

    def test_preview_hold_revalidate(self):
        route = self.handoff_targets().removesuffix("/preview")
        path = self.parent / "timeline" / "ref.txt"
        path.write_text("original")
        def reserve():
            rev = self.snapshot(self.member)["revision"]
            held = self.hold_request(route, rev, body=dict(targetProfileId="mock-wide", references=["ref.txt"]))
            return route+"/"+held["previewId"]+"/verify", rev+1
        verify, rev = reserve()
        path.rename(path.with_suffix(".old"))
        path.write_text("original")
        self.hold_request(verify, rev, 410)
        self.assertIsNone(self.snapshot(self.member)["handoff"])
        verify, rev = reserve()
        path.unlink()
        self.hold_request(verify, rev, 410)
        path.write_text("new")
        verify, rev = reserve()
        alias = f"projects/{self.project['id']}/profiles/mock-wide"
        self.request(self.address, alias, 200, {**self.admin, "Idempotency-Key":"change", "If-Match":'"1"'},
                     dict(name="Other", environment="standard", executable="mock", model="compact"), method="PUT")
        self.hold_request(verify, rev, 410)
        verify, rev = reserve()
        with closing(sqlite3.connect(self.db)) as db, db:
            db.execute("UPDATE handoff_holds SET expires_at=expires_at-120, created_at=created_at-120")
        self.hold_request(verify, rev, 410)
        verify, rev = reserve()
        self.membership(self.project, "member", "view", 2, "revoke")
        self.hold_request(verify, rev, 410)
        with closing(sqlite3.connect(self.db)) as db:
            self.assertEqual(db.execute("SELECT count(*) FROM handoff_holds").fetchone(), (0,))
            self.assertEqual(db.execute("SELECT count(*) FROM commands").fetchone(), (0,))
            self.assertEqual(db.execute("SELECT count(*) FROM dispatch_attempts").fetchone(), (0,))

    def test_preview_hold_history_and_rollback(self):
        route = self.handoff_targets().removesuffix("/preview")
        watch = self.follow(self.member, 0)
        self.request(self.address, self.path, 202, self.member, self.command)
        self.until(watch, "turn.completed")
        state = self.snapshot(self.member)
        rev = state["revision"]
        item = state["recentItems"][0]["itemId"]
        body = dict(targetProfileId="mock-alt", mode="Full", selection=[item])

        def execute(sql, *args):
            with closing(sqlite3.connect(self.db)) as db, db:
                db.execute(sql, args)

        fail = "CREATE TRIGGER reject_log BEFORE INSERT ON handoff_log BEGIN SELECT RAISE(ABORT,'test'); END"
        execute(fail)
        self.hold_request(route, rev, 503, body)
        self.assertEqual(self.snapshot(self.member), state)
        execute("DROP TRIGGER reject_log")
        held = self.hold_request(route, rev, body=body)
        preview = route+"/"+held["previewId"]
        execute(fail)
        self.hold_request(preview, rev+1, 503, method="DELETE")
        execute("DROP TRIGGER reject_log")
        self.assertEqual(self.hold_request(preview+"/verify", rev+1), held)
        execute("UPDATE items SET body='changed' WHERE item_id=?", item)
        self.hold_request(preview+"/verify", rev+1, 410)
        self.assertIsNone(self.snapshot(self.member)["handoff"])
        with closing(sqlite3.connect(self.db)) as db:
            self.assertEqual(db.execute("SELECT action FROM handoff_log ORDER BY revision").fetchall(),
                             [("previewed",), ("invalidated",)])
            self.assertEqual(db.execute("SELECT count(*) FROM dispatch_attempts").fetchone(), (1,))

    def test_preview_hold_offline_expiry(self):
        route = self.handoff_targets().removesuffix("/preview")
        self.address = self.restart("--project-root", self.parent, "--mock-runtime", "paused")
        self.member = self.login(self.address, "member")
        rev = self.snapshot(self.member)["revision"]
        held = self.hold_request(route, rev, body=dict(targetProfileId="mock-alt", mode="Empty"))
        with closing(sqlite3.connect(self.db)) as db, db:
            db.execute("UPDATE handoff_holds SET expires_at=expires_at-120, created_at=created_at-120")
        with closing(sqlite3.connect(self.db)) as db:
            deadline = time.monotonic()+6
            while time.monotonic() < deadline:
                if not db.execute("SELECT 1 FROM handoff_holds").fetchone():
                    break
                time.sleep(.1)
            self.assertEqual(db.execute("SELECT action FROM handoff_log ORDER BY revision").fetchall(),
                             [("previewed",), ("expired",)])
        self.hold_request(route+"/"+held["previewId"]+"/verify", rev+1, 410)
        self.assertEqual(self.snapshot(self.member)["revision"], rev+2)

    def test_preview_hold_control_change(self):
        route = self.handoff_targets().removesuffix("/preview")
        self.membership(self.project, "peer", "execute", 2, "permit")
        share = f"sessions/{self.session}/members/peer"
        def grant(rev, approve):
            self.request(self.address, share, 200,
                         {**self.member, "If-Match": f'"{rev}"', "Idempotency-Key": f"grant-{rev}"},
                         dict(scope="control", approve=approve), method="PUT")
        grant(1, False)
        rev = self.snapshot(self.member)["revision"]
        held = self.hold_request(route, rev, body=dict(targetProfileId="mock-alt", summary="private"))
        peer = self.login(self.address, "peer")
        self.assertIsNone(self.snapshot(peer)["handoff"])
        verify = route+"/"+held["previewId"]+"/verify"
        self.hold_request(verify, rev+1, 404, actor=peer)
        grant(2, True)
        self.hold_request(verify, rev+1, 410)
        self.assertIsNone(self.snapshot(self.member)["handoff"])

    def test_preview_hold_resolved_attempt(self):
        route = self.handoff_targets().removesuffix("/preview")
        self.address = self.restart("--project-root", self.parent, "--mock-runtime", "paused")
        self.request(self.address, self.path, 202, self.member, self.command)
        # Inject the same lost Mock attempt used by explicit resolution.
        with closing(sqlite3.connect(self.db)) as db, db:
            db.execute("PRAGMA foreign_keys=ON")
            db.execute("INSERT INTO native_leases SELECT namespace,native_id,binding_id,1,randomblob(16),0 FROM bindings")
            db.execute("INSERT INTO dispatch_claims SELECT command_id,1,holder,1000 FROM commands JOIN native_leases USING(binding_id)")
            db.execute("INSERT INTO dispatch_attempts SELECT command_id,1,lower(hex(randomblob(16))),1000 FROM commands")
            db.execute("UPDATE outbox SET state='attempting'")
        self.address = self.restart("--project-root", self.parent, "--mock-runtime", "paused")
        state = self.snapshot(self.member)
        rev = state["revision"]
        body = dict(targetProfileId="mock-alt")
        self.hold_request(route, rev, 409, body)
        payload = dict(attemptId=state["dispatches"][0]["attemptId"], decision="closeWithoutRetry", acknowledgeRisk=True)
        resolve = dict(self.command, id="resolve", type="dispatch.resolve", expectedRevision=rev, payload=payload)
        ack = self.request(self.address, self.path, 202, self.member, resolve)[0]
        held = self.hold_request(route, ack["revision"], body=body)
        self.hold_request(route+"/"+held["previewId"], held["revision"], method="DELETE")
        with closing(sqlite3.connect(self.db)) as db:
            self.assertEqual(db.execute("SELECT state FROM outbox").fetchall(), [("unknown",)])
            self.assertEqual(db.execute("SELECT count(*) FROM dispatch_attempts").fetchone(), (1,))

    def test_preview_hold_summary_tail(self):
        route = self.handoff_targets().removesuffix("/preview")
        watch = self.follow(self.member, 0)
        command = dict(self.command, payload=dict(content=[dict(type="text", text="x"*300)]))
        self.request(self.address, self.path, 202, self.member, command)
        self.until(watch, "turn.completed")
        rev = self.snapshot(self.member)["revision"]
        held = self.hold_request(route, rev, body=dict(targetProfileId="mock-alt"))
        self.assertIn("x"*256+"…", held["transfer"]["summary"])
        with closing(sqlite3.connect(self.db)) as db, db:
            db.execute("UPDATE items SET body=? WHERE role='user'", ("x"*299+"y",))
        self.hold_request(route+"/"+held["previewId"]+"/verify", rev+1, 410)
        self.assertIsNone(self.snapshot(self.member)["handoff"])

    def test_preview_hold_approval(self):
        route = self.handoff_targets().removesuffix("/preview")
        self.address = self.restart("--project-root", self.parent, "--mock-runtime", "interactive")
        self.member = self.login(self.address, "member")
        self.request(self.address, self.path, 202, self.member, self.command)
        self.until(self.follow(self.member, 0), "input.requested")
        state = self.snapshot(self.member)
        self.assertTrue(state["approvals"])
        self.hold_request(route, state["revision"], 409, dict(targetProfileId="mock-alt"))
        self.assertEqual(self.snapshot(self.member), state)

    def test_handoff_preview(self):
        endpoint = self.handoff_targets()
        remote = self.parent / "timeline" / "example.txt"
        remote.write_bytes(b"unselected-file-content")
        upload = self.request(self.address, f"sessions/{self.session}/attachments", 201,
                              {**self.member, "Idempotency-Key": "object"},
                              self.base.attachment("unattached.txt", b"unselected"))[0]
        watch = self.follow(self.member, 0)
        self.request(self.address, self.path, 202, self.member, self.command)
        self.until(watch, "turn.completed")
        snapshot = self.snapshot(self.member)
        user, reply = snapshot["recentItems"]
        def preview(status=200, target="mock-alt", **fields):
            return self.request(self.address, endpoint, status, self.member, dict(targetProfileId=target, **fields))[0]

        def effects():
            with closing(sqlite3.connect(self.db)) as db:
                return [db.execute("SELECT count(*) FROM " + table).fetchone()[0]
                        for table in ("commands", "outbox", "dispatch_attempts", "dispatch_audit", "events", "bindings")]
        before = effects()
        summary = preview(references=["example.txt"])
        self.assertEqual(summary["state"], "draft")
        self.assertEqual(summary["sourceBindingId"], snapshot["binding"]["bindingId"])
        self.assertEqual(summary["targetProfileId"], "mock-alt")
        self.assertEqual(summary["targetModel"], "compact")
        self.assertTrue(summary["targetIdentity"])
        self.assertEqual(summary["transfer"]["mode"], "Summary")
        self.assertIn("synthetic", summary["transfer"]["summary"])
        self.assertIn("Mock reply.", summary["transfer"]["summary"])
        self.assertEqual(summary["transfer"]["references"][0]["bytes"], remote.stat().st_size)
        self.assertTrue({"contextLoss", "additionalUsage", "workspaceVisible", "destinationChange",
                         "permissionsChange", "toolsChange"}.issubset(summary["risks"]))
        self.assertGreater(summary["transferBytes"], 0)
        self.assertLessEqual(summary["transferBytes"], summary["capacityBytes"])
        self.assertNotIn("previewId", summary)
        for private in ("Private display", "unselected", upload["attachmentId"], "alternate"):
            self.assertNotIn(private, json.dumps(summary))
        self.assertEqual(preview(references=["example.txt"]), summary)
        remote.write_bytes(b"changed")
        self.assertNotEqual(preview(references=["example.txt"])["digest"], summary["digest"])
        edited = preview(mode="Summary", summary="edited", firstMessage="first")
        self.assertEqual(edited["transfer"], dict(mode="Summary", summary="edited", references=[], firstMessage="first"))
        empty = preview(mode="Empty")
        self.assertEqual(empty["transfer"], dict(mode="Empty"))
        self.assertNotIn("synthetic", json.dumps(empty))
        selected = [reply["itemId"], user["itemId"]]
        full = preview(mode="Full", selection=selected, firstMessage="new")
        self.assertEqual(full["transfer"], dict(mode="Full", firstMessage="new", messages=[
            dict(itemId=item["itemId"], role=item["role"], text=item["text"], attachments=[])
            for item in (reply, user)]))
        single = preview(mode="Full", selection=selected[:1])
        self.assertNotIn("synthetic", json.dumps(single))
        self.assertNotEqual(preview(target="mock-wide", mode="Empty")["digest"], empty["digest"])
        for bad in [dict(mode="Full"), dict(mode="Full", selection=[]), dict(mode="Full", selection=selected * 2),
                    dict(mode="Empty", summary="ignored"), dict(mode="Empty", references=[]), dict(mode=None),
                    dict(selection=selected), dict(summary=None), dict(firstMessage=" "), dict(confirmed=True),
                    dict(references=["../escape"]), dict(references=["example.txt"] * 2)]:
            preview(400, **bad)
        preview(404, target="mock-absent")
        preview(409, target="mock")
        preview(422, mode="Full", selection=["missing"])
        preview(422, mode="Full", selection=[upload["attachmentId"]])
        preview(413, mode="Full", selection=selected, firstMessage="a" * 4096)
        preview(413, mode="Full", selection=selected, firstMessage="中" * 1400)
        self.assertEqual(preview(target="mock-wide", mode="Full", selection=selected,
                                 firstMessage="a" * 4096)["transfer"]["firstMessage"], "a" * 4096)
        self.request(self.address, endpoint, 404, self.admin, dict(targetProfileId="mock-alt"))
        self.assertEqual(effects(), before)
        self.assertEqual(self.snapshot(self.member), snapshot)
        self.membership(self.project, "member", "view", 2, "revoke")
        preview(403)

    def test_handoff_destination_media(self):
        endpoint = self.handoff_targets()
        (self.parent / "timeline" / "blob").write_bytes(b"\x00\xff")
        other = self.request(self.address, "sessions", 201, {**self.member, "Idempotency-Key": "compact"},
                             dict(workspaceId=self.project["workspaceId"], profileId="mock-alt"))[0]["id"]
        parts = dict(parts=[dict(type="file_reference", path="blob")])
        for sid, status in [(self.session, 200), (other, 422)]:
            self.request(self.address, f"sessions/{sid}/inputs/preflight", status, self.member, parts)
        for route, target, expected in [(endpoint, "mock-alt", 422),
                                        (f"sessions/{other}/handoffs/preview", "mock", 200)]:
            with self.subTest(target=target):
                self.request(self.address, route, expected, self.member,
                             dict(targetProfileId=target, references=["blob"]))

    def test_handoff_device_markers(self):
        endpoint = self.handoff_targets()
        synthetic = "a" * 32 + "." + "b" * 64
        watch = self.follow(self.member, 0)
        command = dict(self.command, payload=dict(content=[dict(type="text", text=synthetic)]))
        self.request(self.address, self.path, 202, self.member, command)
        self.until(watch, "turn.completed")
        user = self.snapshot(self.member)["recentItems"][0]
        def preview(status, **fields):
            return self.request(self.address, endpoint, status, self.member,
                                dict(targetProfileId="mock-wide", **fields))[0]
        with self.subTest(mode="Summary"):
            self.assertFalse(synthetic in json.dumps(preview(200)))
        with self.subTest(mode="Full"):
            preview(422, mode="Full", selection=[user["itemId"]])
        for i, marker in enumerate((synthetic, "yiwo_session=sample", "yiwo_refresh=sample")):
            with self.subTest(shape=i):
                preview(422, summary=marker)
                preview(422, firstMessage=marker)
                preview(422, references=[marker])

    def test_handoff_idle_and_capacity(self):
        endpoint = self.handoff_targets()
        watch = self.follow(self.member, 0)
        command = dict(self.command, payload=dict(content=[dict(type="text", text="x" * 4096)]))
        self.request(self.address, self.path, 202, self.member, command)
        self.until(watch, "turn.started")
        self.request(self.address, endpoint, 409, self.member, dict(targetProfileId="mock-alt", mode="Empty"))
        self.until(watch, "turn.completed")
        user = self.snapshot(self.member)["recentItems"][0]
        query = dict(targetProfileId="mock-alt", mode="Full", selection=[user["itemId"]])
        error = self.request(self.address, endpoint, 413, self.member, query)[0]
        self.assertEqual(error["code"], "PAYLOAD_TOO_LARGE")
        wide = self.request(self.address, endpoint, 200, self.member, dict(query, targetProfileId="mock-wide"))[0]
        self.assertEqual(wide["transfer"]["messages"][0]["text"], user["text"])

    def test_handoff_prohibited_content(self):
        endpoint = self.handoff_targets()
        watch = self.follow(self.member, 0)
        marker = "Authorization: Bearer hidden-fixture"
        command = dict(self.command, payload=dict(content=[dict(type="text", text=marker)]))
        self.request(self.address, self.path, 202, self.member, command)
        self.until(watch, "turn.completed")
        user, reply = self.snapshot(self.member)["recentItems"]
        def preview(status, **fields):
            return self.request(self.address, endpoint, status, self.member,
                                dict(targetProfileId="mock-wide", **fields))[0]
        self.assertNotIn(marker, json.dumps(preview(200)))
        preview(422, mode="Full", selection=[reply["itemId"], user["itemId"]])
        preview(422, summary=marker)
        preview(422, mode="Empty", firstMessage=marker)
        self.assertEqual(len(preview(200, mode="Full", selection=[reply["itemId"]])["transfer"]["messages"]), 1)

    def test_live_guidance(self):
        self.address = self.restart("--project-root", self.parent, "--mock-runtime", "follow-up")
        self.member = self.login(self.address, "member")
        watch = self.follow(self.member, 0)
        start = self.request(self.address, self.path, 202, self.member, self.command)[0]
        self.until(watch, "turn.started")
        active = self.snapshot(self.member)["activeTurn"]
        self.assertEqual(active["liveActions"], ["turn.steer", "turn.follow_up"])
        steer = dict(self.command, id="guide", type="turn.steer", expectedRevision=start["revision"],
                     payload=dict(turnId=start["turnId"], content=[dict(type="text", text="private-guidance")]))
        ack = self.request(self.address, self.path, 202, self.member, steer)[0]
        self.assertEqual(self.request(self.address, self.path, 202, self.member, steer)[0], ack)
        self.assertNotIn("liveActions", self.snapshot(self.member)["activeTurn"])
        self.request(self.address, self.path, 409, self.member,
                     dict(steer, id="other", type="turn.follow_up", expectedRevision=ack["revision"]))
        self.until(watch, "turn.completed")
        saved = self.request(self.address, self.path + "/guide", 200, self.member)[0]
        self.assertEqual(saved["state"], "completed")
        self.assertEqual(saved["attempt"]["operation"], "turn.steer")
        self.assertEqual(saved["attempt"]["turnId"], start["turnId"])
        self.assertNotIn("private-guidance", str(saved) + str(self.snapshot(self.member)))
        with closing(sqlite3.connect(self.db)) as db:
            self.assertEqual(db.execute("SELECT count(*) FROM turns").fetchone(), (1,))
            self.assertEqual(db.execute("SELECT count(*) FROM queue_entries").fetchone(), (0,))
            self.assertEqual(db.execute("SELECT d.state FROM dispatch_audit d JOIN commands c USING(command_id)"
                                        " WHERE c.operation='turn.steer' ORDER BY d.seq").fetchall(),
                             [("claimed",), ("attempting",), ("completed",)])

    def test_native_follow_up(self):
        self.address = self.restart("--project-root", self.parent, "--mock-runtime", "follow-up")
        self.member = self.login(self.address, "member")
        watch = self.follow(self.member, 0)
        start = self.request(self.address, self.path, 202, self.member, self.command)[0]
        self.until(watch, "turn.started")
        follow = dict(self.command, type="turn.follow_up", expectedRevision=start["revision"], id="follow",
                      payload=dict(turnId=start["turnId"], content=[dict(type="text", text="private-follow")]))
        self.request(self.address, self.path, 409, self.member,
                     dict(follow, payload=dict(follow["payload"], turnId="stale")))
        ack = self.request(self.address, self.path, 202, self.member, follow)[0]
        self.assertEqual(ack["turnId"], start["turnId"])
        deadline = time.monotonic() + 4
        while time.monotonic() < deadline:
            saved = self.request(self.address, self.path + "/follow", 200, self.member)[0]
            if saved["state"] == "dispatched":
                break
            time.sleep(.03)
        self.assertEqual(saved["state"], "dispatched")
        snapshot = self.snapshot(self.member)
        self.assertEqual(snapshot["queue"], [])
        self.assertIn(saved["attempt"], snapshot["dispatches"])
        stop = dict(self.command, type="turn.interrupt", id="stop", expectedRevision=snapshot["revision"],
                    payload=dict(turnId=start["turnId"]))
        self.request(self.address, self.path, 202, self.member, stop)
        self.until(watch, "turn.interrupted")
        self.assertEqual(self.snapshot(self.member)["queue"], [])
        new = self.login(self.address, "member")
        final = self.request(self.address, self.path + "/follow", 200, new)[0]
        self.assertEqual(final["state"], "completed")
        self.assertEqual(saved["attempt"]["attemptId"], final["attempt"]["attemptId"])
        self.assertEqual(self.request(self.address, self.path, 202, new, follow)[0], ack)
        self.request(self.address, self.path, 409, new, dict(follow, id="stale", expectedRevision=stop["expectedRevision"]+2))
        path = "sessions/" + self.session + "/events?epoch=initial&afterSeq=0"
        events = self.request(self.address, path, 200, new)[0]["items"]
        self.assertNotIn("private-follow", str(events) + str(final))
        self.address = self.restart("--project-root", self.parent)
        self.member = self.login(self.address, "member")
        self.assertEqual(self.request(self.address, self.path, 202, self.member, follow)[0], ack)
        with closing(sqlite3.connect(self.db)) as db:
            self.assertEqual(db.execute("SELECT count(*) FROM queue_entries").fetchone(), (0,))
            self.assertEqual(db.execute("SELECT count(*) FROM dispatch_attempts JOIN commands USING(command_id)"
                                        " WHERE operation='turn.follow_up'").fetchone(), (1,))
            self.assertEqual(db.execute("SELECT d.state FROM dispatch_audit d JOIN commands c USING(command_id)"
                                        " WHERE c.operation='turn.follow_up' ORDER BY d.seq").fetchall(),
                             [("claimed",), ("attempting",), ("dispatched",), ("completed",)])
            self.assertEqual(db.execute("PRAGMA foreign_key_check").fetchall(), [])

    def test_explicit_queue_fallback(self):
        watch = self.follow(self.member, 0)
        start = self.request(self.address, self.path, 202, self.member, self.command)[0]
        self.until(watch, "turn.started")
        follow = dict(self.command, type="turn.follow_up", expectedRevision=start["revision"], id="follow",
                      payload=dict(turnId=start["turnId"], content=[dict(type="text", text="next")]))
        self.request(self.address, self.path, 422, self.member, follow)
        self.request(self.address, self.path, 422, self.member, dict(follow, type="turn.steer"))
        snapshot = self.snapshot(self.member)
        self.assertEqual(snapshot["queue"], [])
        self.assertEqual(snapshot["revision"], start["revision"])
        alternative = dict(follow, type="queue.add", id="explicit",
                           payload=dict(bindingId=snapshot["binding"]["bindingId"], content=follow["payload"]["content"]))
        self.request(self.address, self.path, 202, self.member, alternative)
        self.assertEqual(len(self.snapshot(self.member)["queue"]), 1)

    def test_response_id_conflicts(self):
        self.address = self.restart("--project-root", self.parent, "--mock-runtime", "interactive")
        self.member = self.login(self.address, "member")
        self.request(self.address, self.path, 202, self.member, self.command)
        self.until(self.follow(self.member, 0), "input.requested")
        state = self.snapshot(self.member)
        prompt, = state["inputs"]
        answer = dict(self.command, type="input.respond", expectedRevision=state["revision"],
                      payload=dict(inputId=prompt["inputId"], value="ordinary"))

        def conflict(body):
            result = self.request(self.address, self.path, 409, self.member, body)[0]
            self.assertEqual(result["code"], "IDEMPOTENCY_CONFLICT")

        conflict(answer)
        answer["id"] = "answer"
        ack = self.request(self.address, self.path, 202, self.member, answer)[0]
        clash = dict(self.command, id="answer", expectedRevision=ack["revision"])
        conflict(clash)
        conflict(dict(clash, type="turn.interrupt", payload=dict(turnId=ack["turnId"])))
        self.assertEqual(self.request(self.address, self.path, 202, self.member, answer)[0], ack)
        self.assertEqual(self.snapshot(self.member)["revision"], ack["revision"])
        with closing(sqlite3.connect(self.db)) as db:
            self.assertEqual(db.execute("SELECT count(*) FROM commands").fetchone(), (2,))
            self.assertEqual(db.execute("SELECT count(*) FROM events WHERE kind='input.resolved'").fetchone(), (1,))

    def test_notification_state(self):
        second = self.login(self.address, "member")
        peer = self.login(self.address, "peer")
        self.membership(self.project, "peer", "execute", 2, "permit")
        share = f"sessions/{self.session}/members/peer"

        def grant(rev):
            self.request(self.address, share, 200,
                         {**self.member, "Idempotency-Key": f"share-{rev}", "If-Match": f'"{rev}"'},
                         dict(scope="control", approve=False), method="PUT")

        def page(actor, suffix="", status=200):
            return self.request(self.address, "notifications" + suffix, status, actor)[0]

        def mark(actor, item, status=200):
            return self.request(self.address, "notifications/" + item["id"] + "/read", status,
                                {**actor, "Idempotency-Key": "seen"}, b"")[0]

        grant(1)
        self.assertEqual(page(self.member), dict(items=[], nextCursor=None))
        self.request(self.address, "notifications", 401)
        self.request(self.address, "notifications", 426, second, version=2)
        for query in ["limit=0", "limit=101", "cursor=bad", "limit=2&limit=1", "userId=peer"]:
            page(second, "?" + query, 400)
        owner = self.follow(self.member, 0)
        self.request(self.address, self.path, 202, self.member, self.command)
        self.until(owner, "turn.completed")
        self.request(self.address, self.path, 202, second, self.command)
        owner_first, = page(self.member)["items"]
        shared_first, = page(peer)["items"]
        self.assertEqual(owner_first["kind"], "success")
        self.assertFalse(owner_first["read"])
        self.assertEqual(owner_first["sessionId"], self.session)
        self.assertNotEqual(owner_first["id"], shared_first["id"])
        self.assertEqual(page(self.admin)["items"], [])
        mark(peer, owner_first, 404)
        self.request(self.address, "notifications/" + owner_first["id"] + "/read", 400, second, b"")
        for _ in range(2):
            self.assertEqual(mark(second, owner_first), dict(id=owner_first["id"], read=True))
        self.assertTrue(page(self.member)["items"][0]["read"])
        self.assertFalse(page(peer)["items"][0]["read"])
        replay = self.follow(second, 0)
        self.until(replay, "turn.completed")
        self.assertEqual(len(page(second)["items"]), 1)
        again = dict(self.command, id="again", expectedRevision=self.snapshot(second)["revision"])
        ack = self.request(self.address, self.path, 202, self.member, again)[0]
        self.until(owner, "agent.spawned")
        cancel = dict(self.command, id="cancel", type="turn.interrupt", expectedRevision=ack["revision"],
                      payload=dict(turnId=ack["turnId"]))
        self.request(self.address, self.path, 202, second, cancel)
        self.until(owner, "turn.interrupted")
        self.address = self.restart("--project-root", self.parent, "--mock-runtime", "interactive")
        self.assertEqual([i["kind"] for i in page(second)["items"]], ["failure", "success"])
        again.update(id="interactive", expectedRevision=self.snapshot(second)["revision"])
        self.request(self.address, self.path, 202, second, again)
        deadline = time.monotonic() + 6
        while not self.snapshot(second)["inputs"]:
            self.assertLess(time.monotonic(), deadline)
            time.sleep(0.04)
        items = page(second)["items"]
        self.assertCountEqual([i["kind"] for i in items], ["input", "approval", "failure", "success"])
        self.assertEqual([i["kind"] for i in page(peer)["items"]], ["input", "failure", "success"])
        first = page(peer, "?limit=1")
        self.assertEqual(first["items"] + page(peer, "?cursor=" + first["nextCursor"])["items"],
                         page(peer)["items"])
        page(second, "?cursor=" + first["nextCursor"], 404)
        self.request(self.address, share, 204, {**self.member, "If-Match": '"2"', "Idempotency-Key": "remove"},
                     method="DELETE")
        self.assertEqual(page(peer)["items"], [])
        mark(peer, shared_first, 404)
        page(peer, "?cursor=" + first["nextCursor"], 404)
        grant(3)
        self.assertEqual(page(peer)["items"], [])
        self.request(self.address, "auth/logout", 204, second, b"")
        page(second, status=401)
        mark(second, owner_first, 401)
        self.address = self.restart("--project-root", self.parent, "--mock-runtime", "paused")
        final = page(self.member)["items"]
        self.assertCountEqual([i["kind"] for i in final],
                              ["auth", "service", "input", "approval", "failure", "success"])
        self.assertTrue(final[-1]["read"])
        self.assertEqual(page(peer)["items"], [])
        for item in final:
            fields = {"id", "kind", "read", "recordedAt"}
            if item["kind"] != "auth":
                fields.update(("sessionId", "revision", "seq"))
            self.assertEqual(set(item), fields)
        self.assertNotIn("synthetic", str(final))
        self.address = self.restart()
        self.assertEqual(page(self.member)["items"], final)

    def test_one_shot_requests(self):
        self.membership(self.project, "peer", "execute", 2, "permit")
        def delegate(rev, approve):
            return self.request(self.address, "sessions/" + self.session + "/members/peer", 200,
                                {**self.member, "Idempotency-Key": f"grant-{rev}", "If-Match": f'"{rev}"'},
                                dict(scope="control", approve=approve), method="PUT")[0]

        delegate(1, False)
        self.address = self.restart("--project-root", self.parent, "--mock-runtime", "interactive")
        self.member = self.login(self.address, "member")
        peer = self.login(self.address, "peer")
        self.request(self.address, self.path, 202, self.member, self.command)
        deadline = time.monotonic() + 5
        while time.monotonic() < deadline:
            state = self.snapshot(self.member)
            if state["approvals"] and state["inputs"]:
                break
            time.sleep(.04)
        approval, = state["approvals"]
        prompt, = state["inputs"]
        rev = state["revision"]
        def summary(headers):
            cards = self.request(self.address, "sessions", 200, headers)[0]["items"]
            return next(card for card in cards if card["id"] == self.session)

        self.assertEqual(summary(self.member).get("activity"), "waiting_approval")
        self.assertNotIn("activity", summary(peer))
        observer = self.follow(self.member, state["throughSeq"])
        self.assertEqual(approval["options"], ["allow", "deny"])
        self.assertEqual(self.snapshot(peer)["approvals"], [])
        members = "sessions/" + self.session + "/members"
        self.assertEqual(self.request(self.address, members, 200, self.member)[0],
                         dict(aclRevision=2, items=[dict(userId="peer", scope="control", approve=False)]))
        self.request(self.address, members + "/peer", 409,
                     {**self.member, "Idempotency-Key": "grant-1", "If-Match": '"1"'},
                     dict(scope="control", approve=True), method="PUT")
        decision = dict(self.command, type="approval.respond", id="allow", expectedRevision=rev,
                        payload=dict(approvalId=approval["approvalId"], decision="allow"))
        self.request(self.address, self.path, 403, peer, decision)
        self.request(self.address, self.path, 409, self.member,
                     dict(decision, payload=dict(approvalId=prompt["inputId"], decision="allow")))
        self.request(self.address, self.path, 400, self.member,
                     dict(decision, payload=dict(approvalId=approval["approvalId"], decision="always")))
        answer = dict(self.command, type="input.respond", id="note", expectedRevision=rev,
                      payload=dict(inputId=prompt["inputId"], value="synthetic-answer"))
        self.request(self.address, self.path, 202, peer, answer)
        self.request(self.address, self.path, 409, peer, dict(answer, id="late", expectedRevision=rev+1))
        while time.monotonic() < deadline:
            if self.request(self.address, self.path + "/note", 200, peer)[0]["state"] == "completed":
                break
            time.sleep(.04)
        else:
            self.fail("Input was not consumed")
        delegate(2, True)
        self.assertTrue(self.snapshot(peer)["approvals"][0]["canRespond"])
        decision["expectedRevision"] += 1
        reject = dict(decision, id="deny", payload=dict(decision["payload"], decision="deny"))
        def submit(actor, body):
            with closing(HTTPConnection(*self.address, timeout=8)) as conn:
                conn.request("POST", "/api/v1/" + self.path, json.dumps(body),
                             {"Content-Type": "application/json", **actor})
                response = conn.getresponse()
                self.assertIn(response.status, (202, 409))
                return json.loads(response.read())

        with ThreadPoolExecutor(2) as pool:
            jobs = [pool.submit(submit, self.member, decision), pool.submit(submit, peer, reject)]
            results = [job.result() for job in jobs]
        self.assertEqual(sum(result.get("kind") == "ack" for result in results), 1)
        winner = 0 if results[0].get("kind") == "ack" else 1
        actor, command = [(self.member, decision), (peer, reject)][winner]
        self.assertEqual(self.request(self.address, self.path, 202, actor, command)[0], results[winner])
        deadline = time.monotonic() + 6
        while self.snapshot(self.member)["activeTurn"] and time.monotonic() < deadline:
            time.sleep(.08)
        final = self.snapshot(self.member)
        self.assertNotIn("activity", summary(self.member))
        self.assertIsNone(final["activeTurn"])
        self.assertFalse(final["inputs"] or final["approvals"])
        delivered = self.until(observer, "turn.interrupted" if winner else "turn.completed")
        self.assertEqual(sum(e["type"] == "approval.resolved" for e in delivered), 1)
        self.assertEqual(sum(e["type"] == "tool.started" for e in delivered), 0 if winner else 1)
        self.request(self.address, self.path, 409, self.member,
                     dict(decision, id="stale", expectedRevision=final["revision"]))
        path = "sessions/" + self.session + "/events?epoch=initial&afterSeq=0"
        events = self.request(self.address, path, 200, self.member)[0]["items"]
        kinds = [e["type"] for e in events]
        self.assertEqual(kinds.count("approval.resolved"), 1)
        self.assertEqual(kinds.count("input.resolved"), 1)
        self.assertNotIn("synthetic-answer", str(events) + str(final))
        delegate(3, False)
        self.request(self.address, self.path + "/note", 403, peer)
        self.request(self.address, self.path + "/" + command["id"], 403 if winner else 404, peer)
        self.assertNotIn("approval.", str(self.request(self.address, path, 200, peer)[0]))
        delegate(4, True)
        self.request(self.address, self.path + "/note", 403, peer)
        self.admin = self.login(self.address, "admin")
        self.membership(self.project, "peer", "view", 3, "downgrade")
        self.membership(self.project, "peer", "execute", 4, "restore")
        self.assertEqual(self.request(self.address, members, 200, self.member)[0]["items"],
                         [dict(userId="peer", scope="view", approve=False)])
        hidden = str(self.request(self.address, path, 200, peer)[0])
        self.assertNotIn("approval.", hidden)
        self.assertNotIn("input.", hidden)
        self.assertEqual(delegate(5, True), dict(aclRevision=6))
        self.request(self.address, self.path + "/note", 403, peer)
        self.assertEqual(self.request(self.address, members, 200, self.member)[0]["items"],
                         [dict(userId="peer", scope="control", approve=True)])
        with closing(sqlite3.connect(self.db)) as db:
            self.assertEqual(db.execute("SELECT count(*) FROM commands WHERE operation='approval.respond'").fetchone(), (1,))
            self.assertEqual(db.execute("SELECT count(*) FROM interaction_requests WHERE attempted_at IS NOT NULL AND state='completed'").fetchone(), (2,))
            self.assertEqual(db.execute("PRAGMA foreign_key_check").fetchall(), [])

    def save_runtime(self, revision, **changes):
        server = self.request(self.address, "server", 200, self.admin)[0]["serverId"]
        admin = {**self.admin, "X-Yiwo-Server": server}
        proof = self.request(self.address, "auth/reauth", 200, admin,
                             dict(action="settings", password="fixture-password"))[0]
        headers = {**admin, "Idempotency-Key": f"policy-{revision}", "If-Match": f'"{revision}"',
                   "X-Recent-Auth": proof["recentAuth"]}
        return self.request(self.address, "settings", 200, headers,
                            dict(changes=changes), method="PATCH")[0]["items"]

    def test_disconnect_policy(self):
        self.membership(self.project, "peer", "execute", 2, "permit")
        self.request(self.address, "sessions/" + self.session + "/members/peer", 200,
                     {**self.member, "Idempotency-Key": "view", "If-Match": '"1"'},
                     dict(scope="view", approve=False), method="PUT")
        self.address = self.restart("--project-root", self.parent, "--mock-runtime", "interactive")
        first = self.follow(self.member, 0)
        second = self.follow(self.login(self.address, "member"), 0)
        reader = self.follow(self.login(self.address, "peer"), 0)
        self.request(self.address, self.path, 202, self.member, self.command)
        self.until(first, "approval.requested")
        self.until(second, "approval.requested")

        def detach(ws):
            ws.stream.close()
            ws.conn.close()

        detach(first)
        detach(second)
        time.sleep(1.4)
        self.assertTrue(self.snapshot(self.member)["approvals"])
        self.save_runtime(1, disconnect="interrupt", disconnectGraceSeconds=1)

        def attach():
            return self.follow(self.member, self.snapshot(self.member)["throughSeq"])

        first, second = attach(), attach()
        detach(first)
        time.sleep(1.4)
        self.assertTrue(self.snapshot(self.member)["approvals"])
        detach(second)
        time.sleep(0.35)
        back = attach()
        time.sleep(1.2)
        self.assertTrue(self.snapshot(self.member)["approvals"])
        back.send(dict(type="session.unsubscribe", sessionId=self.session))
        self.assertEqual(back.read()["type"], "session.unsubscribed")
        time.sleep(0.4)
        self.assertTrue(self.snapshot(self.member)["approvals"])
        deadline = time.monotonic() + 4
        while self.snapshot(self.member)["activeTurn"] and time.monotonic() < deadline:
            time.sleep(.08)
        self.assertIsNone(self.snapshot(self.member)["activeTurn"])
        self.until(reader, "turn.interrupted")
        with closing(sqlite3.connect(self.db)) as db:
            self.assertEqual(db.execute("SELECT sum(kind='turn.interrupted'),sum(kind='tool.started'),"
                                        "sum(kind='approval.invalidated') FROM events").fetchone(), (1, 0, 1))

    def test_disconnect_history_holds_queue_edits_without_blocking_fresh_work(self):
        self.address = self.restart("--project-root", self.parent, "--mock-runtime", "paused")
        self.save_runtime(1, restart="historyOnly", activeTurns=1)
        target = self.snapshot(self.member)["binding"]["bindingId"]
        add = dict(self.command, type="queue.add", payload=dict(self.command["payload"], bindingId=target))
        first = self.request(self.address, self.path, 202, self.member, add)[0]
        self.address = self.restart()
        edit = dict(add, id="edit", type="queue.update", expectedRevision=first["revision"],
                    payload=dict(entryId=first["entryId"], content=[dict(type="text", text="replacement")]))
        self.request(self.address, self.path, 202, self.member, edit)
        other = self.request(self.address, "sessions", 201,
                             {**self.member, "Idempotency-Key": "fresh-after-restart"},
                             dict(workspaceId=self.project["workspaceId"], profileId="mock"))[0]["id"]
        self.request(self.address, f"sessions/{other}/commands", 202, self.member,
                     dict(self.command, sessionId=other))
        deadline = time.monotonic() + 6
        with closing(sqlite3.connect(self.db)) as db:
            while time.monotonic() < deadline:
                if db.execute("SELECT count(*) FROM turns WHERE state='completed'").fetchone() == (1,):
                    break
                time.sleep(.08)
            self.assertEqual(db.execute("SELECT session_id,state FROM turns").fetchall(), [(other, "completed")])
            self.assertEqual(db.execute("SELECT count(*) FROM ready_dispatch").fetchone(), (0,))
        item = self.snapshot(self.member)["queue"][0]
        self.assertEqual(item["entryId"], first["entryId"])
        self.assertEqual(item["state"], "queued")

    def test_disconnect_restart(self):
        self.address = self.restart("--project-root", self.parent, "--mock-runtime", "interactive")
        fields = self.save_runtime(1, restart="historyOnly")
        self.request(self.address, self.path, 202, self.member, self.command)
        deadline = time.monotonic() + 5
        while not self.snapshot(self.member)["approvals"] and time.monotonic() < deadline:
            time.sleep(.04)
        self.assertTrue(self.snapshot(self.member)["approvals"])
        self.address = self.restart("--project-root", self.parent, "--mock-runtime", "paused")
        self.assertEqual(self.snapshot(self.member)["activeTurn"]["state"], "unknown")
        other = self.request(self.address, "sessions", 201,
                             {**self.member, "Idempotency-Key": "waiting"},
                             dict(workspaceId=self.project["workspaceId"], profileId="mock"))[0]["id"]
        path = f"sessions/{other}/commands"
        self.request(self.address, path, 202, self.member, dict(self.command, sessionId=other))
        self.address = self.restart()
        time.sleep(.6)
        with closing(sqlite3.connect(self.db)) as db:
            self.assertEqual(db.execute("SELECT count(*) FROM dispatch_attempts").fetchone(), (1,))
        self.assertEqual(fields["restart"]["effective"], "resumeRecoverable")
        saved = self.save_runtime(2, restart="resumeRecoverable")
        self.assertEqual(saved["restart"]["effective"], "historyOnly")
        self.address = self.restart()
        deadline = time.monotonic() + 6
        while time.monotonic() < deadline:
            receipt = self.request(self.address, path + "/send", 200, self.member)[0]
            if receipt["state"] == "completed":
                break
            time.sleep(.08)
        self.assertEqual(receipt["state"], "completed")
        self.assertEqual(self.snapshot(self.member)["activeTurn"]["state"], "unknown")
        with closing(sqlite3.connect(self.db)) as db:
            self.assertEqual(db.execute("SELECT count(*) FROM dispatch_attempts").fetchone(), (2,))
            self.assertEqual(db.execute("SELECT count(*) FROM events WHERE kind='dispatch.unknown'").fetchone(), (1,))

    def test_settings_admission(self):
        server = self.request(self.address, "server", 200, self.admin)[0]["serverId"]
        admin = {**self.admin, "X-Yiwo-Server": server}

        def save(revision, **changes):
            proof = self.request(self.address, "auth/reauth", 200, admin,
                                 dict(action="settings", password="fixture-password"))[0]
            headers = {**admin, "Idempotency-Key": f"limit-{revision}", "If-Match": f'"{revision}"',
                       "X-Recent-Auth": proof["recentAuth"]}
            return self.request(self.address, "settings", 200, headers,
                                dict(changes=changes), method="PATCH")[0]["items"]

        def create(key):
            return self.request(self.address, "sessions", 201, {**self.member, "Idempotency-Key": key},
                                dict(workspaceId=self.project["workspaceId"], profileId="mock"))[0]["id"]

        def start(sid, queued=False, status=202):
            path = f"sessions/{sid}"
            command = dict(self.command, sessionId=sid)
            if queued:
                binding = self.request(self.address, path + "/snapshot", 200, self.member)[0]["binding"]
                command.update(type="queue.add", payload=dict(command["payload"], bindingId=binding["bindingId"]))
            return self.request(self.address, path + "/commands", status, self.member, command)[0]

        def await_counts(running, completed):
            deadline = time.monotonic() + 12
            with closing(sqlite3.connect(self.db)) as db:
                while time.monotonic() < deadline:
                    counts = db.execute("SELECT sum(state='running'), sum(state='completed') FROM turns").fetchone()
                    if counts == (running, completed):
                        return db.execute("SELECT session_id,kind FROM events WHERE kind IN "
                                          "('turn.started','turn.completed') ORDER BY rowid").fetchall()
                    time.sleep(0.04)
            self.fail(f"Unexpected turn counts {counts}")

        second, third = create("second"), create("third")
        start(self.session)
        start(second)
        await_counts(2, 0)
        fields = save(1, activeTurns=1)
        self.assertEqual(fields["activeTurns"]["effective"], 1)
        self.assertEqual(fields["residentAgents"]["effective"], 8)
        self.assertEqual(start(third, status=409)["code"], "SESSION_BUSY")
        start(third, queued=True)
        events = await_counts(0, 3)
        self.assertEqual([kind for _, kind in events],
                         ["turn.started"]*2 + ["turn.completed"]*2 + ["turn.started", "turn.completed"])
        self.assertEqual(events[-2][0], third)
        self.address = self.restart()
        current = self.request(self.address, "settings", 200, admin)[0]
        self.assertEqual(current["items"]["activeTurns"]["effective"], 1)
        # Use a pre-existing session and a new one after the restart.
        fourth = create("fourth")
        snapshot = self.snapshot(self.member)
        self.command.update(id="again", expectedRevision=snapshot["revision"])
        start(self.session)
        self.command.update(expectedRevision=1)
        start(fourth, queued=True)
        events = await_counts(0, 5)
        for i in (6, 8):
            sid, kind = events[i]
            self.assertEqual(kind, "turn.started")
            self.assertEqual(events[i+1], (sid, "turn.completed"))
        self.assertEqual({events[6][0], events[8][0]}, {self.session, fourth})
        self.address = self.restart("--project-root", self.parent, "--mock-turns", "2")
        fields = save(2, activeTurns=8, residentAgents=14)
        self.assertEqual(fields["activeTurns"]["effective"], 2)
        self.assertEqual(fields["activeTurns"]["effectiveSource"], "host")
        self.assertEqual(fields["residentAgents"]["effective"], 14)
        self.assertEqual(fields["residentAgents"]["effectiveSource"], "administrator")
        reset = save(3, activeTurns=None, residentAgents=None)
        self.assertEqual(reset["activeTurns"]["effective"], 2)
        self.assertEqual(reset["residentAgents"]["effective"], 8)
        replay = self.request(self.address, "settings", 200,
                              {**admin, "If-Match": '"2"', "Idempotency-Key": "limit-2"},
                              dict(changes=dict(activeTurns=8, residentAgents=14)), method="PATCH")[0]
        self.assertEqual(replay["revision"], 3)
        self.assertEqual(replay["items"]["activeTurns"]["hostMax"], 2)
        self.assertEqual(replay["items"]["residentAgents"]["value"], 14)
        self.assertEqual(replay["items"]["residentAgents"]["effective"], 8)
        self.assertEqual(self.request(self.address, "settings", 200, admin)[0]["revision"], 4)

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
