"""Verify runtime policy across a disposable browser, CLI and Mock sessions."""

from contextlib import closing
import sqlite3
import time

import test_mock
import test_scripts
import test_server
import test_session_client


def exercise(browser, *, wait_seconds=1.5):
    test_session_client.CLI = test_server.SERVER.with_name("yiwo" + test_server.SERVER.suffix)
    case = test_mock.MockTests()
    try:
        case.setUp()
        location = ("--project-root", case.parent, "--listen", "{}:{}".format(*case.address))
        case.assertEqual(case.restart(*location, "--mock-turns", "2"), case.address)
        server = case.request(case.address, "server", 200, case.admin)[0]["serverId"]
        test_session_client.Device.connect_client(case, case.address, server, "admin")
        identity = server + "/admin@{}:{}".format(*case.address)

        def read():
            return test_scripts.ScriptTests.pipe(case, "settings", {}, actor=case.admin, identity=identity)

        with closing(browser(case.address)) as web:
            web.call("policy-open")
            case.assertEqual(case.restart(*location, "--mock-turns", "8"), case.address)
            case.assertEqual(web.call("policy-stale"), 0)
            case.assertEqual(read()["revision"], 1)
            web.call("policy-lower")
            saved = read()
            case.assertEqual(saved["revision"], 2)
            for name in ("activeTurns", "residentAgents", "idleMinutes"):
                case.assertEqual(saved["items"][name]["effective"], 1)
            case.assertEqual(case.restart(*location, "--mock-turns", "8"), case.address)
            web.call("policy-reload")
            case.assertEqual(read(), saved)
            compete(case, read, saved)
            case.assertEqual(case.restart(*location, "--mock-turns", "8", "--mock-runtime", "interactive"), case.address)
            disconnect(case, web, read, wait_seconds)
    finally:
        case.doCleanups()


def compete(case, read, saved):
    second = case.request(case.address, "sessions", 201, {**case.member, "Idempotency-Key": "second"},
                          dict(workspaceId=case.project["workspaceId"], profileId="mock"))[0]["id"]
    path = f"sessions/{second}"
    binding = case.request(case.address, path + "/snapshot", 200, case.member)[0]["binding"]
    start = time.monotonic()
    case.request(case.address, case.path, 202, case.member, case.command)
    rival = dict(case.command, sessionId=second)
    denied = case.request(case.address, path + "/commands", 409, case.member, rival)[0]
    case.assertEqual(denied["code"], "SESSION_BUSY")
    queued = dict(rival, id="queued", type="queue.add",
                  payload=dict(rival["payload"], bindingId=binding["bindingId"]))
    case.request(case.address, path + "/commands", 202, case.member, queued)
    case.assertEqual(read(), saved)
    times = []
    with closing(sqlite3.connect(case.db)) as db:
        events = []
        while len(times) < 4 and time.monotonic() < start + 12:
            events = db.execute("SELECT session_id,kind FROM events WHERE kind IN "
                                "('turn.started','turn.completed') ORDER BY rowid").fetchall()
            times.extend([round(time.monotonic() - start, 3)] * (len(events) - len(times)))
            time.sleep(0.03)
    case.assertEqual(events, [(sid, kind) for sid in (case.session, second)
                              for kind in ("turn.started", "turn.completed")])
    print("Serial Mock turn intervals in seconds", times[:2], times[2:])


def disconnect(case, web, read, wait_seconds):
    def attach():
        return case.follow(case.member, case.snapshot(case.member)["throughSeq"])

    def detach(client):
        client.stream.close()
        client.conn.close()

    previous = case.snapshot(case.member)["throughSeq"]
    controller = attach()
    command = dict(case.command, id="waiting", expectedRevision=case.snapshot(case.member)["revision"])
    case.request(case.address, case.path, 202, case.member, command)
    case.until(controller, "approval.requested")
    detach(controller)
    pending = case.snapshot(case.member)["approvals"]
    case.assertTrue(pending)
    case.assertEqual(read()["items"]["disconnect"]["effective"], "continue")
    time.sleep(wait_seconds)
    case.assertTrue(case.snapshot(case.member)["approvals"] == pending, "Lost pending approval")
    controller = attach()
    web.call("policy-interrupt")
    policy = read()
    case.assertEqual(policy["revision"], 3)
    case.assertEqual(policy["items"]["disconnect"]["effective"], "interrupt")
    case.assertEqual(policy["items"]["disconnectGraceSeconds"]["effective"], 1)
    start = time.monotonic()
    detach(controller)
    time.sleep(0.35)
    case.assertTrue(case.snapshot(case.member)["approvals"] == pending, "Interrupted before grace")
    while case.snapshot(case.member)["activeTurn"]:
        case.assertLess(time.monotonic() - start, 5)
        time.sleep(0.05)
    elapsed = time.monotonic() - start
    case.assertGreaterEqual(elapsed, 1)
    with closing(sqlite3.connect(case.db)) as db:
        counts = db.execute("SELECT sum(kind='turn.interrupted'),sum(kind='tool.started'),"
                            "sum(kind='approval.invalidated') FROM events WHERE session_id=? AND seq>?",
                            (case.session, previous)).fetchone()
        case.assertEqual(counts, (1, 0, 1))
    print(f"Pending after {wait_seconds}s detached, interrupted after {elapsed:.3f}s under new policy")
