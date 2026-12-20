"""Drive an independent keyboard login while Playwright holds a competing POST."""

from contextlib import closing
import hashlib
import os
from pathlib import Path
import sqlite3
import sys

import test_terminal


def compete(operation, revision):
    test_terminal.CLI = Path(os.environ["YIWO_RACE_CLI"])
    db = Path(os.environ["YIWO_RACE_DB"])
    own = operation != "approval.respond"
    user = "admin" if own else "member"
    t = test_terminal.TerminalTests()
    t.setUp()
    try:
        t.register("race", ("127.0.0.1", int(os.environ["YIWO_RACE_PORT"])), db, user)
        t.start()
        t.choose()
        t.expect("Enter reopen", b"l")
        frame = t.expect("Esc home   q disconnect", b"\r")
        sid = os.environ["YIWO_RACE_SESSION"]
        t.assertIn(sid.encode(), frame)
        if operation == "inspect":
            frame = t.expect("Reconnected", b"r")
            t.expect("Esc home   q disconnect")
            # A fresh authorized read must agree with the accepted device.
            for kind, actor in [("turn.accepted", "first"), ("queue.updated", "first"),
                                ("approval.resolved", "member")]:
                who = hashlib.sha256((sid + actor).encode()).hexdigest()[:32]
                line = f"{kind} {who}/cli  mock@1  " + os.environ["YIWO_RACE_BINDING"]
                t.assertTrue(line.encode() in frame, f"missing historical source for {kind}")
            t.assertIn(b"turn.interrupted", frame)
        elif operation == "turn.start":
            t.expect("Ctrl-S send", b"e")
            t.expect("turn.start accepted", b"keyboard message\x13")
        else:
            t.expect("Work controls", b"w")
            if operation == "queue.update":
                t.expect("Replacement text", b"e")
                t.expect("y confirm queue.update", b"keyboard update\r")
            else:
                t.assertEqual(operation, "approval.respond")
                t.expect("y confirm approval.respond", b"d")
            t.expect(operation + " verified", b"y")
            if not own:
                t.expect("turn.interrupted", b"\x1b")
            else:
                t.expect("Esc home   q disconnect", b"\x1b")
        t.stop()
        if operation != "inspect":
            with closing(sqlite3.connect(db)) as conn:
                actual = conn.execute("SELECT revision,client,user_id,binding_id FROM commands "
                                      "WHERE session_id=? AND operation=?", (sid, operation)).fetchall()
                t.assertEqual(actual, [(revision + 1, "cli", "first" if own else "member",
                                        os.environ["YIWO_RACE_BINDING"])])
    finally:
        t.doCleanups()


if __name__ == "__main__":
    compete(sys.argv[1], int(sys.argv[2]))
