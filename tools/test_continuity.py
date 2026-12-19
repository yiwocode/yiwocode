"""Match visible Web and TUI effects to receipts on an isolated Mock service."""

from contextlib import closing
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
    def __init__(self, triple, work, env, address):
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
