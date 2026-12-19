"""Exercise the acceptance-only bridge with a synthetic, inherited local RPC peer."""

from contextlib import closing
from pathlib import Path
import socket
import sqlite3
import sys
import threading
import time
import unittest

from tools.test_continuity import Browser, boot, test_server, test_terminal, web

import test_probe

SAMPLE = "Count slowly from one to four hundred."


class Handoff(unittest.TestCase):
    def test_local_rpc(self):
        service, remote = socket.socketpair()
        self.addCleanup(remote.close)
        peer = test_probe.Peer(remote)
        thread = threading.Thread(target=peer.run, daemon=True)
        thread.start()
        self.addCleanup(thread.join, 2)
        self.addCleanup(service.close)
        self.exercise(service, "test-model")
        self.assertEqual((peer.prompts, peer.aborts), (2, 2))
        self.assertIsNone(peer.error)

    def exercise(self, service, model):
        self.tui = t = test_terminal.TerminalTests()
        t.setUp()
        self.addCleanup(t.doCleanups)
        t.run_mock = True
        t.service_input = service
        t.service_settings = {"YIWOCODE_TEST_MODEL": model}
        project = t.project("--rpi-fixture", "isolated-rpc")
        service.close()
        created = t.request(t.address, "sessions", 201, {**t.admin, "Idempotency-Key": "lab"},
                            dict(workspaceId=project["workspaceId"], profileId="rpi-probe"))[0]
        self.sid = created["id"]
        self.path = "sessions/" + self.sid
        self.binding = self.get("/snapshot")["binding"]
        self.assertEqual(self.binding["profileId"], "rpi-probe")
        triple = boot.host()
        with web.workspace(triple, boot.environment(boot.BUILD), True) as (work, env, _):
            with closing(Browser(triple, work, env, t.address)) as b:
                b.call("attach", self.sid)
                b.call("send", SAMPLE)
                b.call("close")
                self.open_terminal()
                self.await_turn(True)
                t.expect("Esc home   q disconnect", b"r")
                t.expect("turn.interrupted", b"i")
                t.expect("Esc home   q disconnect")
                self.verify(1, b)
                b.call("close")
                t.expect("Ctrl-S send", b"e")
                t.expect("running", SAMPLE.encode() + b"\x13")
                t.stop()
                b.call("attach", self.sid)
                self.await_turn(True)
                b.call("interrupt")
                self.await_turn(False)
                self.open_terminal()
                self.verify(2, b)
                t.stop()
                with closing(sqlite3.connect(t.db)) as db:
                    self.assertEqual(db.execute("SELECT count(*) FROM dispatch_attempts").fetchone(), (2,))
                    self.assertEqual(db.execute("SELECT count(*) FROM native_leases "
                                                "WHERE holder IS NOT NULL").fetchone(), (0,))

    def get(self, suffix):
        t = self.tui
        return t.request(t.address, self.path + suffix, 200, t.admin)[0]

    def open_terminal(self):
        t = self.tui
        t.start()
        t.choose()
        t.expect("Enter reopen", b"l")
        screen = t.expect("Esc home   q disconnect", b"\r")
        self.assertTrue(self.sid.encode() in screen)

    def await_turn(self, running):
        end = time.monotonic() + 12
        while time.monotonic() < end:
            state = self.get("/snapshot")
            self.assertEqual(state["sessionId"], self.sid)
            self.assertEqual(state["binding"], self.binding)
            if not running and not state["activeTurn"]:
                return state
            if running and state["activeTurn"] and any(m["text"] for m in state["openItems"]):
                return state
            time.sleep(0.04)
        self.fail("No matching native turn state")

    def verify(self, n, browser):
        snap = self.await_turn(False)
        cursor = snap["throughSeq"]
        events = self.get(f"/events?epoch={snap['epoch']}&afterSeq=0&limit=100")["items"]
        self.assertEqual([e["seq"] for e in events], list(range(1, cursor + 1)))
        starts = [e for e in events if e["type"] == "turn.accepted"]
        ends = [e for e in events if e["type"] == "turn.interrupted"]
        self.assertEqual((len(starts), len(ends)), (n, n))
        self.assertEqual(len({e["turnId"] for e in starts}), n)
        for index, event in enumerate(starts):
            self.assertEqual(event["attribution"]["actor"]["clientKind"], ("web", "cli")[index])
            self.assertEqual(event["attribution"]["execution"]["provider"], "rpi")
            receipt = self.get("/commands/" + event["requestId"])
            self.assertEqual(receipt["ack"]["turnId"], event["turnId"])
            self.assertEqual(ends[index]["turnId"], event["turnId"])
            self.assertEqual(receipt["attempt"]["state"], "cancelled")
        ids = [item["itemId"] for item in snap["recentItems"]]
        self.assertEqual(len(set(ids)), n * 2)
        if n == 1:
            browser.call("attach", self.sid)
        self.assertEqual(browser.call("cursor", cursor), ids)
        screen = self.tui.expect("Esc home   q disconnect", b"r")
        self.assertTrue(f"Through {cursor}".encode() in screen)
        self.assertTrue(all(key.encode() in screen for key in ids))
        print(f"turns={n} cursor={cursor} messages={len(ids)} interrupted={len(ends)}", flush=True)


if __name__ == "__main__":
    test_server.SERVER = Path(sys.argv.pop(1)).resolve()
    test_terminal.CLI = test_server.SERVER.with_name("yiwo")
    unittest.main()
