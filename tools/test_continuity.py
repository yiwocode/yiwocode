"""Match visible Web and TUI effects to receipts on an isolated Mock service."""

from contextlib import closing
import hashlib
import json
import os
import re
from pathlib import Path
import select
import shutil
import sqlite3
import subprocess
import sys
import time
import unittest

from tools import bootstrap as boot, web

sys.path.insert(0, str(boot.ROOT / "tools"))
import test_projects
import test_server
import test_terminal


class Browser:
    def __init__(self, triple, work, env, address, *, viewer=False):
        if viewer:
            env = dict(env, YIWO_VIEWER="peer")
        else:
            env["YIWO_VIEWER"] = "admin"
            env["YIWO_CHROMIUM"] = str(web.browser(triple, boot.BUILD / "cache", work / ".tmp"))
        env["YIWO_ORIGIN"] = "http://%s:%s" % address
        self.proc = subprocess.Popen(
            [shutil.which("node", path=env["PATH"]), "integration/control.ts"],
            cwd=work, env=env, stdin=subprocess.PIPE, stdout=subprocess.PIPE,
            stderr=subprocess.DEVNULL, text=True)

    def call(self, op, arg=""):
        self.proc.stdin.write(f"{op} {arg}\n")
        self.proc.stdin.flush()
        if not select.select([self.proc.stdout], [], [], 15)[0]:
            raise TimeoutError(f"Browser timed out during {op}")
        result = self.proc.stdout.readline()
        if not result:
            raise AssertionError(f"Browser failed during {op}")
        return json.loads(result)

    def close(self):
        with self.proc:
            if self.proc.poll() is None:
                self.proc.stdin.close()
                try:
                    self.proc.wait(timeout=8)
                except subprocess.TimeoutExpired:
                    self.proc.kill()
            if self.proc.wait(timeout=5) and sys.exc_info()[0] is None:
                raise AssertionError("Browser control failed")


def matches_messages(screen, items):
    # These fixtures are short, single-line messages on a wide PTY.
    rows = re.split(rb"\x1b\[\d+;2H", screen)[2:]
    if len(rows) < len(items) * 2:
        return False
    for index, item in enumerate(items):
        key = item["itemId"].encode()
        heading, body = rows[index * 2:index * 2 + 2]
        if screen.count(key) != 1 or not heading.endswith(b"   " + key):
            return False
        if body != b"  " + item["text"].encode():
            return False
    return True


@unittest.skipUnless(os.name == "posix", "requires PTY and selectable pipes")
class Continuity(unittest.TestCase):
    @staticmethod
    def projections(member):
        sample = boot.ROOT / "crates/protocol/tests/fixtures/display-stream.json"
        data = json.loads(sample.read_text())
        sources = data["sources"]
        labels = {"A only", "B only", "Reviewing", "Finished", "Unknown origin", "8000 tokens", "0 USD"}
        replacements = []
        for projection in data["projections"]:
            items = [sources[key]["item"] for key in projection[member]]
            visible = [i["text"] if "text" in i else f"{i['value']} {i['unit']}" for i in items]
            replacements.append(dict(items=items, visible=visible or ["Unknown"], absent=sorted(labels-set(visible))))
        replacements.insert(1, dict(items=[dict(key="context.state", kind="status", text="compressing")],
                                    visible=["Compressing"], absent=sorted(labels)))
        return json.dumps(replacements)

    def test_preferences(self):
        from datetime import datetime, timedelta, timezone

        t = test_terminal.TerminalTests()
        t.setUp()
        self.addCleanup(t.doCleanups)
        t.run_mock = True
        t.project()
        t.register("other", t.address, t.db, "peer")
        t.env.update(TZ="Asia/Singapore", YIWO_LOCALE="en", YIWO_THEME="system")
        t.env.pop("NO_COLOR", None)
        triple = boot.host()
        with web.workspace(triple, boot.environment(boot.BUILD), True) as (work, env, _):
            with closing(Browser(triple, work, env, t.address)) as web_device:
                t.start()
                t.choose()
                t.profiles()
                sid = t.create()
                t.expect("Ctrl-S send", b"e")
                t.expect("turn.completed", b"first\x13")

                def alerts():
                    return t.request(t.address, "notifications", 200, t.admin)[0]["items"]

                alert, = alerts()
                self.assertEqual((alert["sessionId"], alert["kind"], alert["read"]), (sid, "success", False))
                web_device.call("preferences-open", alert["recordedAt"])
                t.expect("1 unread on latest page", b"\x1b")
                t.expect("F3 Light", b"\x1bOR")
                page = t.expect("Enter open", b"n")
                clock = datetime.fromtimestamp(alert["recordedAt"], timezone(timedelta(hours=8)))
                self.assertIn(clock.strftime("%Y-%m-%d %H:%M:%S +08:00").encode(), page)
                self.assertIn(alert["id"].encode(), page)
                t.expect("> read   Turn completed", b"m")
                self.assertEqual(alerts(), [dict(alert, read=True)])
                t.expect("0 unread on latest page", b"\x1b")
                web_device.call("preferences-online")
                with self.subTest(device="terminal"):
                    t.expect("F2 中文", b"\x1bOQ")
                    t.expect("Enter choose", b"s")
                    other = t.choose(b"j")
                    self.assertIn(b"F2 English   F3 System", other)
                    self.assertIn(b"0 unread on latest page", other)
                    t.expect("No notifications", b"n")
                    t.expect("s switch", b"\x1b")
                    t.expect("Enter choose", b"s")
                    restored = t.expect("F2 中文   F3 浅色", b"k\r")
                    self.assertNotIn(b"y confirm", restored)
                    self.assertNotIn(b"Password: ", restored)
                t.stop()
                web_device.call("preferences-switch")
                self.assertIn(dict(alert, read=True), alerts())

    def test_policy_effects(self):
        from tools.policy_effects import exercise

        triple = boot.host()
        with web.workspace(triple, boot.environment(boot.BUILD), True) as (work, env, _):
            exercise(lambda address: Browser(triple, work, env, address))

    def test_git_contention(self):
        from tools.git_contention import exercise

        triple = boot.host()
        with web.workspace(triple, boot.environment(boot.BUILD), True) as (work, env, _):
            for winner in ("web", "cli"):
                with self.subTest(winner=winner):
                    exercise(lambda address: Browser(triple, work, env.copy(), address), winner)

    def test_display_recovery(self):
        import fcntl
        import struct
        import termios
        import test_socket

        triple = boot.host()
        t = self.tui = test_terminal.TerminalTests()
        t.setUp()
        self.addCleanup(t.doCleanups)
        t.run_mock = True
        project = t.project("--mock-runtime", "interactive")
        t.request(t.address, f"projects/{project['id']}/profiles/mock-alt", 200,
                  {**t.admin, "Idempotency-Key": "target"},
                  dict(name="Other", executable="mock", environment="alternate", model="compact"), method="PUT")
        test_projects.ProjectTests.membership(t, project, "peer", "execute", 1, "peer")
        peer = test_projects.ProjectTests.login(t, t.address, "peer")
        t.start()
        t.choose()
        t.profiles()
        self.sid = t.create()
        self.path = "sessions/" + self.sid
        path = self.path + "/members/peer"

        def wide():
            fcntl.ioctl(t.slave, termios.TIOCSWINSZ, struct.pack("HHHH", 64, 260, 0, 0))

        wide()
        t.request(t.address, path, 200, {**t.admin, "Idempotency-Key": "grant", "If-Match": '"1"'},
                  dict(scope="control", approve=False), method="PUT")
        with web.workspace(triple, boot.environment(boot.BUILD), True) as (work, env, _):
            with closing(Browser(triple, work, env, t.address)) as owner:
                owner.call("attach", self.sid)
                owner.call("send", "first")
                owner.call("private")
                t.expect("waiting_approval")
                t.expect("Private turn note", b"u")
                t.expect("Esc home", b"\x1b")
                with closing(Browser(triple, work, env, t.address, viewer=True)) as viewer:
                    viewer.call("attach", self.sid)
                    viewer.call("restricted")
                    owner.call("replacements", self.projections("A"))
                    viewer.call("replacements", self.projections("B"))
                    viewer.call("answer")
                    viewer.call("delay")
                    shadow = t.request(t.address, self.path+"/snapshot", 200,
                                       {**peer, "Yiwo-Display-Kinds": "metric,status,widget"})[0]
                    public = shadow["display"]
                    self.assertTrue([i["kind"] for i in public["items"]] == ["status"], "Unexpected viewer kinds")
                    socket = test_socket.Socket(t, t.address)
                    socket.auth(test_socket.SocketTests.ticket(t, peer))
                    socket.send(dict(type="session.subscribe", sessionId=self.sid, epoch=shadow["epoch"],
                                     afterSeq=public["throughSeq"], displayKinds=["widget", "status", "metric"]))
                    self.assertTrue(socket.read()["type"] == "session.subscribed", "Subscription not acknowledged")
                    self.assertTrue(socket.read() == public, "Viewer transports disagree")
                    t.request(t.address, path, 204, {**t.admin, "Idempotency-Key": "stop", "If-Match": '"2"'},
                              method="DELETE")
                    self.assertTrue(socket.read() is None, "Delivery after revocation")
                    t.request(t.address, self.path+"/snapshot", 404, {**peer, "Yiwo-Display-Kinds": "widget"})
                    viewer.call("removed")
                owner.call("allow")
                t.expect("turn.completed")
                first = self.compare_display(owner, 1, [])
                digest = owner.call("switch")
                t.expect("/  mock-alt  /")
                t.expect("Ctrl-S send", b"e")
                t.expect("turn.start accepted", b"second\x13")
                t.expect("waiting_approval")
                owner.call("private")
                owner.call("answer")
                owner.call("allow")
                t.expect("turn.completed")
                t.expect("Esc home   q disconnect")
                both = self.compare_display(owner, 2, first)
                t.stop()
                owner.call("close")
                old = t.server_process
                self.assertEqual(t.address, t.restart())
                self.assertTrue(b"Private turn note" not in b"".join(old.communicate()), "Private output in service logs")
                t.start()
                t.choose()
                wide()
                t.expect("\x1b[64;2H\x1b[7m")
                t.expect("Enter reopen", b"l")
                t.expect("Esc home   q disconnect", b"\r")
                owner.call("attach", self.sid)
                self.compare_display(owner, 2, both)
                t.stop()
                with closing(sqlite3.connect(t.db)) as db:
                    receipts = db.execute("SELECT lower(hex(received_hash)) FROM handoff_outcomes").fetchall()
                    self.assertTrue(receipts == [(digest,)], "Transfer receipt mismatch")
                    self.assertEqual(db.execute("SELECT count(*) FROM events WHERE payload LIKE '%Private turn note%'"
                                                " OR payload LIKE '%ext.mock.note%'").fetchone(), (0,))
        print("Display recovery verified two profiles, two channels, one shared response, one revocation and one transfer")

    def compare_display(self, browser, count, prior):
        t = self.tui
        snapshot = self.snapshot()
        page = t.request(t.address, self.path+f"/events?epoch={snapshot['epoch']}&afterSeq=0&limit=100", 200,
                         {**t.admin, "Yiwo-Display-Kinds": "metric"})[0]
        rows = [e for e in page["items"] if e["type"] == "turn.completed"]
        self.assertEqual(len(rows), count)
        self.assertTrue(rows[:len(prior)] == prior, "Historical completion changed")
        self.assertEqual(len({e["payload"]["usage"]["bindingId"] for e in rows}), count)
        # test_http creates the admin fixture with the user ID "first".
        owner = hashlib.sha256((self.sid + "first").encode()).hexdigest()[:32]
        self.assertTrue(rows[-1]["attribution"]["execution"]["bindingId"] == snapshot["binding"]["bindingId"],
                        "Latest completion has the wrong binding")
        expected = []
        for event, kind, profile in zip(rows, ["web", "cli"], ["mock", "mock-alt"]):
            origin = event["attribution"]
            actor, execution = origin["actor"], origin["execution"]
            self.assertTrue((actor["actorId"], actor["clientKind"], execution["profileId"], execution["profileRevision"])
                            == (owner, kind, profile, 1), "Unexpected completion attribution")
            self.assertTrue(event["payload"]["usage"]["bindingId"] == execution["bindingId"], "Usage binding mismatch")
            expected.append([owner+"/"+kind, profile+"@1", execution["bindingId"], "output turn 84 tokens native",
                             "output binding 84 tokens calculated", "cost turn 0 USD native"])
        self.assertTrue([i["attribution"] for i in snapshot["recentItems"][::2]] == [e["attribution"] for e in rows],
                        "Message attribution differs from completion")
        screen = t.expect("Reconnected", b"r")
        completed = [line for line in re.split(rb"\x1b\[\d+;2H", screen) if b"turn.completed" in line][-count:]
        self.assertEqual(len(completed), count)
        for line, fields in zip(completed, expected):
            self.assertTrue(all(f.encode() in line for f in fields), "Missing terminal history field")
        browser.call("totals", json.dumps(expected))
        return rows

    def test_handoffs(self):
        triple = boot.host()
        base = boot.environment(boot.BUILD)
        self.tui = t = test_terminal.TerminalTests()
        t.run_mock = True
        t.setUp()
        self.addCleanup(t.doCleanups)
        other, _ = t.instance()
        project = t.project()
        t.request(other, "server", 401, t.admin)
        test_projects.ProjectTests.membership(t, project, "peer", "execute", 1, "peer")
        peer = test_projects.ProjectTests.login(t, t.address, "peer")
        t.start()
        t.choose()
        t.profiles()
        self.sid = t.create()
        self.path = "sessions/" + self.sid
        t.request(t.address, self.path + "/snapshot", 404, peer)
        with web.workspace(triple, base, True) as (work, env, _):
            with closing(Browser(triple, work, env, t.address)) as browser:
                self.browser = browser
                browser.call("attach", self.sid)
                browser.call("send", "first")
                browser.call("close")
                self.assertIsNotNone(self.snapshot()["activeTurn"])
                t.expect("turn.completed")
                t.stop()
                self.resume(1)

                t.expect("Ctrl-S send", b"e")
                t.expect("running", b"second\x13")
                t.stop()
                self.assertIsNotNone(self.snapshot()["activeTurn"])
                self.compare(2, terminal=False)
                browser.call("close")
                self.resume(2)

                browser.call("revoke")
                self.compare(2, browser=False)
                t.stop()
                with closing(sqlite3.connect(t.db)) as db:
                    self.assertEqual(db.execute("SELECT count(*) FROM device_families "
                                                "WHERE client='web' AND revoked_at IS NOT NULL").fetchone(), (1,))
                    self.assertEqual(db.execute("SELECT count(*) FROM dispatch_attempts").fetchone(), (2,))
                    self.assertEqual(db.execute("SELECT count(*) FROM native_leases "
                                                "WHERE holder IS NOT NULL").fetchone(), (0,))
                print("Mock continuity: two attempts, two terminal effects, one revoked browser, no held leases")

    def get(self, suffix):
        t = self.tui
        return t.request(t.address, self.path + suffix, 200, t.admin)[0]

    def snapshot(self):
        return self.get("/snapshot")

    def resume(self, turns):
        t = self.tui
        before = self.snapshot()
        self.assertIsNone(before["activeTurn"])
        self.assertEqual(t.address, t.restart())
        self.assertEqual(before, self.snapshot())
        t.start()
        t.choose()
        t.expect("Enter reopen", b"l")
        t.expect("Esc home   q disconnect", b"\r")
        self.browser.call("attach", self.sid)
        self.compare(turns)

    def compare(self, turns, terminal=True, browser=True):
        deadline = time.monotonic() + 6
        while (state := self.snapshot())["activeTurn"] is not None:
            self.assertLess(time.monotonic(), deadline)
            time.sleep(0.04)
        self.assertEqual(state["sessionId"], self.sid)
        items = state["recentItems"]
        ids = [m["itemId"] for m in items]
        self.assertEqual(len(set(ids)), turns * 2)
        self.assertTrue([m["text"] for m in items] == ["first", "Mock reply.", "second", "Mock reply."][:2 * turns])
        cursor = state["throughSeq"]
        self.assertEqual(cursor, turns * 17)
        page = self.get(f"/events?epoch={state['epoch']}&afterSeq=0&limit=100")
        events = page["items"]
        self.assertEqual([e["seq"] for e in events], list(range(1, cursor + 1)))
        for kind in ("turn.accepted", "turn.started", "turn.completed"):
            matches = [e for e in events if e["type"] == kind]
            self.assertEqual(len(matches), turns)
            self.assertEqual([e["attribution"]["actor"]["clientKind"] for e in matches], ["web", "cli"][:turns])
            for n, e in enumerate(matches):
                receipt = self.get("/commands/" + e["requestId"])
                self.assertEqual(receipt["ack"]["turnId"], e["turnId"])
                self.assertEqual(receipt["attempt"]["state"], "completed")
                self.assertEqual(receipt["state"], "completed")
                self.assertTrue(all(m["turnId"] == e["turnId"] for m in items[2*n:2*n+2]))
        self.assertEqual(len({e["requestId"] for e in events if e["type"] == "turn.accepted"}), turns)
        if browser:
            self.assertEqual(self.browser.call("read", cursor), ids)
        if terminal:
            screen = self.tui.expect("Esc home   q disconnect", b"r")
            self.assertEqual(screen.count(b"Mock reply."), turns)
            self.assertEqual(screen.count(b"turn.completed"), turns)
            self.assertTrue(matches_messages(screen, items), "Terminal item order or text mismatch")
            self.assertFalse(matches_messages(screen, items[::-1]))
            self.assertFalse(matches_messages(screen, [dict(m, text="wrong") if m["role"] == "user"
                                                        else m for m in items]))
            self.assertFalse(matches_messages(screen + ids[0].encode(), items))
            for value in [self.sid, f"Through {cursor}"]:
                self.assertTrue(value.encode() in screen, "Missing terminal identity or cursor")
        print(f"turns={turns} cursor={cursor} messages={len(ids)} terminal={terminal} browser={browser}")


if __name__ == "__main__":
    test_server.SERVER = Path(sys.argv.pop(1)).resolve()
    test_terminal.CLI = test_server.SERVER.with_name("yiwo" + test_server.SERVER.suffix)
    unittest.main()
