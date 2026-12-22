"""Drive the installed-style Rust client over real and controlled loopback HTTP."""

from http.server import BaseHTTPRequestHandler, HTTPServer
import json
import os
from pathlib import Path
import subprocess
import sys
import tempfile
import threading
import time
import unittest

import test_server
import test_subscriptions


class Device:
    def connect_client(self, address, server, account="member"):
        root = tempfile.TemporaryDirectory(dir=os.environ["TMP"])
        self.addCleanup(root.cleanup)
        self.env = dict(os.environ, YIWO_CLIENT_DIR=root.name)
        host = "{}:{}".format(*address)
        for args in (["add", "local", "http://" + host, server, account],
                     ["use", "local", "--confirm", server + "/" + account + "@" + host]):
            subprocess.run([CLI, "connection", *args], env=self.env, timeout=4, check=True, capture_output=True)

    def call(self, *args, status=0, group="session", machine=True, project_root=None, review=None,
             confirm=None, reauth=False):
        import pty
        import select
        import termios

        import terminal_fixture

        master, slave = pty.openpty()
        original = termios.tcgetattr(slave)
        transcript = bytearray()

        def record(block):
            transcript.extend(block)
            self.assertLess(len(transcript), 32768)

        def receive():
            block = os.read(master, 4096)
            record(block)
            return block

        try:
            proc = terminal_fixture.spawn([CLI, group, *args, *(["--json"] if machine else [])], env=dict(self.env, YIWO_EPHEMERAL="1"),
                                    stdin=slave, stdout=subprocess.PIPE, stderr=subprocess.PIPE)
            terminal_fixture.drain(proc, master, record)
            try:
                deadline = time.monotonic() + 6
                prompt = b""
                while b"Password: " not in prompt:
                    if proc.poll() is not None or time.monotonic() > deadline:
                        self.fail("session command did not request protected authentication")
                    if select.select([master], [], [], 0.05)[0]:
                        prompt += receive()
                        self.assertLess(len(prompt), 4096)
                self.assertFalse(termios.tcgetattr(slave)[3] & termios.ECHO)
                os.write(master, b"fixture-password\n")
                if confirm is not None:
                    steps = [(b"Type yes: ", confirm.encode())]
                    if reauth:
                        steps += [(b"Current password: ", b"fixture-password"), (b"empty if none: ", b"")]
                    for label, answer in steps:
                        prompt = b""
                        while label not in prompt:
                            if proc.poll() is not None or time.monotonic() > deadline:
                                self.fail("missing protected administration prompt")
                            if select.select([master], [], [], 0.05)[0]:
                                prompt += receive()
                        self.assertFalse(termios.tcgetattr(slave)[3] & termios.ECHO)
                        if label == b"Type yes: ":
                            self.assertIn(self.server.encode(), prompt)
                            self.assertIn(args[2].encode(), prompt)
                        os.write(master, answer if answer == b"\x04" else answer + b"\n")
                if project_root is not None:
                    prompt = b""
                    deadline = time.monotonic() + 6
                    while b"Relative directory: " not in prompt:
                        if proc.poll() is not None or time.monotonic() > deadline:
                            self.fail("project command did not request the directory")
                        if select.select([master], [], [], 0.05)[0]:
                            prompt += receive()
                            self.assertLess(len(prompt), 4096)
                    self.assertFalse(termios.tcgetattr(slave)[3] & termios.ECHO)
                    os.write(master, project_root.encode() + b"\n")
                if review is not None:
                    prompt = b""
                    deadline = time.monotonic() + 6
                    while b"Review input: " not in prompt:
                        if proc.poll() is not None or time.monotonic() > deadline:
                            self.fail("missing protected review prompt")
                        if select.select([master], [], [], 0.05)[0]:
                            prompt += receive()
                    self.assertFalse(termios.tcgetattr(slave)[3] & termios.ECHO)
                    os.write(master, review.encode() + b"\n")
                out, err = proc.communicate(timeout=10)
                while select.select([master], [], [], 0)[0]:
                    if not receive():
                        break
                self.assertEqual(original, termios.tcgetattr(slave))
                self.assertFalse(b"fixture-password" in transcript or b"\x1b" in transcript)
                self.assertFalse(b"Password: " in out + err or b"Type yes: " in out + err)
            finally:
                try:
                    if proc.poll() is None:
                        proc.kill()
                    proc.communicate(timeout=3)
                finally:
                    terminal_fixture.release(proc)
        finally:
            os.close(master)
            os.close(slave)
        self.assertFalse(b"fixture-password" in out + err or b"\x1b" in out + err
                         or b"accessToken" in out + err or b"refreshToken" in out + err)
        if project_root:
            self.assertFalse(project_root.encode() in out + err)
        self.assertEqual(proc.returncode, status, err)
        if status:
            self.assertFalse(out)
            return err
        self.assertFalse(err)
        if machine:
            self.assertEqual(len(out.splitlines()), 1)
        self.assertNotRegex(out.decode(), r"[\x7f-\x9f\u2028-\u202e]")
        return json.loads(out)


@unittest.skipUnless(os.name == "posix", "requires a Unix pseudo-terminal")
class LiveTests(Device, unittest.TestCase):
    base = test_subscriptions.SubscriptionTests
    setUp = base.setUp
    login = base.login
    instance = base.instance
    request = base.request
    register = base.register
    membership = base.membership
    run_mock = True

    def test_review_workspace(self):
        server = self.request(self.address, "server", 200, self.member)[0]["serverId"]
        self.connect_client(self.address, server)
        wid = self.project["workspaceId"]
        (self.parent / "timeline" / "report").write_bytes(b"marker\x1b]2;unsafe-title\x07\n")
        self.assertEqual(self.call("tree", wid, group="file")["items"][0]["name"], "report")
        hit, = self.call("search", wid, group="file", review="marker")["items"]
        self.assertEqual(hit["path"], "report")
        self.assertIn("marker", self.call("read", wid, group="file", review="report", machine=False)["text"])
        self.call("read", wid, group="file", review="absent", status=5)

    def test_probe_login_guidance(self):
        self.address, _ = self.instance("--project-root", self.parent, "--rpi-fixture", "missing-login")
        self.admin = self.login(self.address, "admin")
        server = self.request(self.address, "server", 200, self.admin)[0]["serverId"]
        self.connect_client(self.address, server, "admin")
        project = self.register("timeline", "create")
        report = self.call("probe", project["id"], group="profile")["items"][-1]
        self.assertEqual(report["login"], "signedOut")
        self.assertIn("Sign in on the host", report["guidance"])
        self.assertNotIn("account", report)

    def test_history_commands(self):
        self.address, _ = self.instance("--project-root", self.parent, "--rpi-fixture", "histories")
        self.admin = self.login(self.address, "admin")
        server = self.request(self.address, "server", 200, self.admin)[0]["serverId"]
        self.connect_client(self.address, server, "admin")
        project = self.register("timeline", "target")
        self.membership(project, "member", "view", 1, "see")
        rows = self.call("histories", project["id"])["items"]
        self.assertEqual([r["state"] for r in rows], ["available", "external", "unsupported", "unverified"])
        self.assertTrue(all(set(r) == {"id", "state", "source", "fixture"} for r in rows))
        args = ("import", project["id"], rows[0]["id"], "--workspace", project["workspaceId"], "--key")
        first = self.call(*args, "pick")
        self.assertEqual(first["itemCount"], 2)
        self.address = self.restart()
        self.connect_client(self.address, server, "admin")
        self.assertEqual(self.call(*args, "again"), first)
        sid = first["sessionId"]
        self.assertEqual(self.call("archive", sid, "--revision", "1", "--key", "a")["state"], "archived")
        self.assertEqual(self.call("reopen", sid, "--revision", "2", "--key", "b")["state"], "active")
        self.assertEqual(self.call("resume", sid, "--revision", "3", "--key", "c")["revision"], 4)
        self.assertEqual(self.call("share", sid, "member", "--revision", "1", "--key", "d")["aclRevision"], 2)
        self.assertEqual(self.call("members", sid)["items"], [dict(userId="member", scope="view", approve=False)])
        self.connect_client(self.address, server)
        shared = self.call("attach", sid)
        self.assertTrue(shared["shared"] and shared["readOnly"])
        self.assertEqual(len(shared["items"]), 2)
        self.call("histories", project["id"], status=3)
        self.address = self.restart("--project-root", self.parent, "--rpi-fixture", "histories-busy")
        self.connect_client(self.address, server, "admin")
        self.call("resume", sid, "--revision", "4", "--key", "e", status=4)
        self.assertTrue(self.call("attach", sid)["readOnly"])
        self.assertEqual(self.call("revoke", sid, "member", "--revision", "2", "--key", "f"), {"revoked": True})
        self.connect_client(self.address, server)
        self.call("attach", sid, status=3)
        self.assertEqual(self.call("list")["items"], [])

    def test_profile_commands(self):
        project = self.project["id"]
        server = self.request(self.address, "server", 200, self.admin)[0]["serverId"]
        self.connect_client(self.address, server, "admin")

        def profile(*args, status=0):
            return self.call(*args, group="profile", status=status)

        save = ("save", project, "mock-blue", "--name", "Blue", "--model", "compact",
                "--environment", "standard", "--key")
        created = profile(*save, "save1")
        self.assertEqual(created["editRevision"], 1)
        self.assertEqual(profile(*save, "save1"), created)
        updated = profile(*save, "save2", "--revision", "1")
        self.assertEqual(updated["editRevision"], 2)
        profile(*save, "stale", "--revision", "1", status=4)
        self.assertIn(updated, profile("list", project)["items"])
        self.assertEqual(profile("probe", project)["items"][-1]["model"], "compact")
        self.connect_client(self.address, server)
        profile(*save, "denied", "--revision", "2", status=3)
        profile("probe", project, status=3)
        member = profile("list", project)["items"][-1]
        self.assertNotIn("editRevision", member)
        self.assertNotIn("environment", member)
        item = self.call("create", "--workspace", self.project["workspaceId"], "--profile", member["id"],
                         "--key", "use-blue")
        self.assertEqual(item["model"], "compact")
        result = profile("preview", item["id"], "--model", "deterministic", "--reasoning", "high")
        self.assertTrue(result["restartRequired"])
        self.assertEqual(result["reasoning"], "high")
        self.assertEqual(profile("preview", item["id"])["model"], "compact")

    def test_display_attach(self):
        server = self.request(self.address, "server", 200, self.member)[0]["serverId"]
        self.connect_client(self.address, server)
        self.request(self.address, self.path, 202, self.member, self.command)
        headers = {**self.member, "Yiwo-Display-Kinds": "metric,status,widget,progress"}
        deadline = time.monotonic() + 6
        while (snap := self.request(self.address, "sessions/" + self.session + "/snapshot", 200, headers)[0])["activeTurn"]:
            self.assertLess(time.monotonic(), deadline)
            time.sleep(0.04)
        for machine in (False, True):
            result = self.call("attach", self.session, machine=machine)
            self.assertEqual(result["display"], snap["display"])
            self.assertEqual([i["value"] for i in result["display"]["items"] if i["key"] == "usage.cost"], [0])

    def test_create_list_attach(self):
        server = self.request(self.address, "server", 200, self.member)[0]["serverId"]
        self.connect_client(self.address, server)
        args = ("create", "--workspace", self.project["workspaceId"], "--profile", "mock", "--key", "my-session")
        item = self.call(*args)
        self.assertEqual(self.call(*args), item)
        self.assertIn(item, self.call("list")["items"])
        session = item["id"]
        path = "sessions/" + session
        self.request(self.address, path + "/commands", 202, self.member, dict(self.command, sessionId=session))
        deadline = time.monotonic() + 6
        while (ref := self.request(self.address, path + "/snapshot", 200, self.member)[0])["activeTurn"]:
            self.assertLess(time.monotonic(), deadline)
            time.sleep(0.04)
        view = self.call("attach", session)
        self.assertEqual(view["items"], ref["recentItems"])
        self.assertEqual(view["throughSeq"], ref["throughSeq"])
        self.assertEqual([i["text"] for i in view["items"]], ["synthetic", "Mock reply."])
        self.membership(self.project, "member", None, 2, "revoke")
        self.call("attach", session, status=3)


@unittest.skipUnless(os.name == "posix", "requires a Unix pseudo-terminal")
class ControlledTests(Device, unittest.TestCase):
    def scenario(self, mode):
        fixture = Path(__file__).resolve().parents[1] / "crates/protocol/tests/fixtures/events-v1.json"
        server, session = "a" * 32, "b" * 32
        data = json.loads(fixture.read_text().replace("srv_1", server).replace("ses_1", session))
        snap, page = data["snapshot"], data["page"]
        message = dict(snap["openItems"][0], text=page["items"][0]["payload"]["text"])
        final = dict(snap, throughSeq=47, revision=6, recentItems=[message], openItems=[], activeTurn=None)
        prefix = dict(page, throughSeq=45, items=page["items"][:1])
        suffix = dict(page, items=page["items"][1:])
        empty = dict(page, items=[])
        snapshots, cursors, logouts = [], [], []

        class Handler(BaseHTTPRequestHandler):
            def log_message(self, *args):
                pass

            def reply(self, status, obj=None, truncate=False):
                body = json.dumps(obj).encode() if obj is not None else b""
                self.send_response(status)
                self.send_header("Content-Length", str(len(body)))
                self.end_headers()
                self.wfile.write(body[:len(body) // 2] if truncate else body)

            def do_POST(self):
                self.rfile.read(int(self.headers.get("Content-Length", 0)))
                if self.path == "/api/v1/auth/login":
                    expiry = "2030-01-01T00:00:00Z"
                    self.reply(200, dict(state="authenticated", clientKind="cli", deviceId="device",
                               accessToken="token", refreshToken="refresh", accessExpiresAt=expiry,
                               refreshExpiresAt=expiry))
                elif self.path == "/api/v1/auth/logout":
                    logouts.append(1)
                    self.reply(503 if mode == "cleanup" else 204)
                else:
                    self.reply(400)

            def do_GET(self):
                if self.path == "/api/v1/auth/target":
                    return self.reply(204)
                if self.headers.get("Authorization") != "Bearer token":
                    return self.reply(401)
                if self.path == "/api/v1/server":
                    return self.reply(200, dict(serverId=server, epoch="e_1"))
                if self.path.endswith("/snapshot"):
                    snapshots.append(1)
                    if mode.startswith("display-"):
                        stale = dict(key="ext.demo.late", kind="status", text="stale-marker")
                        frame = dict(version=1, kind="display", type="display.updated", sessionId=session,
                                     bindingId="b_1", throughSeq=47, serial=5, contextCoverage="partial", items=[stale])
                        if len(snapshots) == 1:
                            return self.reply(200, dict(snap, display=dict(frame, throughSeq=44)))
                        if mode == "display-revoke" and self.headers.get("Yiwo-Display-Kinds"):
                            return self.reply(403)
                        if mode == "display-old":
                            frame["bindingId"] = "old"
                        if mode == "display-control":
                            stale["text"] = "\x1b]2;unsafe-title\x07"
                        if mode == "display-array":
                            frame = list(frame.values())
                        if mode == "display-empty":
                            frame["items"] = []
                        return self.reply(200, dict(final, display=frame))
                    return self.reply(200, snap if len(snapshots) == 1 else final)
                if "/events?" not in self.path:
                    return self.reply(400)
                cursors.append(int(self.path.split("afterSeq=")[1].split("&")[0]))
                if len(snapshots) > 1:
                    return self.reply(200, empty)
                if len(cursors) == 1:
                    return self.reply(200, prefix)
                if mode in ("revoke", "cleanup"):
                    return self.reply(403)
                if mode in ("expired", "unknown", "receipt"):
                    code = {"expired": "CURSOR_EXPIRED", "unknown": "OTHER", "receipt": "RECEIPT_EXPIRED"}[mode]
                    return self.reply(410, dict(version=1, kind="error", requestId="trace:1",
                                                code=code, message="private-marker", retryable=False))
                if mode == "gap" or mode.startswith("display-"):
                    return self.reply(200, dict(suffix, items=suffix["items"][1:]))
                if len(cursors) == 2:
                    return self.reply(200, prefix)
                self.reply(200, suffix, truncate=len(cursors) == 3)

        with HTTPServer(("127.0.0.1", 0), Handler) as fixture:
            loop = threading.Thread(target=fixture.serve_forever, kwargs=dict(poll_interval=0.02))
            loop.start()
            try:
                self.connect_client(fixture.server_address, server)
                status = 3 if mode in ("revoke", "cleanup", "display-revoke") else 5 if mode in ("unknown", "receipt") else 0
                result = self.call("attach", session, status=status)
            finally:
                fixture.shutdown()
                loop.join(timeout=3)
        self.assertEqual(logouts, [1])
        if mode == "display-revoke":
            self.assertNotIn(b"stale-marker", result)
            return
        if mode == "display-empty":
            self.assertEqual(result["display"]["items"], [])
        elif mode.startswith("display-"):
            self.assertNotIn("display", result)
        if status:
            self.assertNotIn(b"private-marker", result)
            if mode == "cleanup":
                self.assertIn(b"logout failed", result)
                self.assertNotIn(b"token", result)
            self.assertEqual(cursors, [44, 45])
            self.assertEqual(len(snapshots), 1)
            return
        self.assertEqual(result["items"], [message])
        self.assertEqual(result["throughSeq"], 47)
        self.assertIsNone(result["activeTurn"])
        self.assertEqual(cursors, [44, 45, 45, 45] if mode == "duplicate" else [44, 45, 47])

    def test_display_recovery(self):
        for case in ("old", "array", "control", "empty", "revoke"):
            with self.subTest(case=case):
                self.scenario("display-" + case)

    def test_duplicate_and_truncated_page(self):
        self.scenario("duplicate")

    def test_dual_failure(self):
        self.scenario("cleanup")

    def test_other_expiry(self):
        self.scenario("unknown")
        self.scenario("receipt")

    def test_gap(self):
        self.scenario("gap")

    def test_expired_cursor(self):
        self.scenario("expired")

    def test_revocation_during_catchup(self):
        self.scenario("revoke")


if __name__ == "__main__":
    test_server.SERVER = Path(sys.argv.pop(1)).resolve()
    CLI = test_server.SERVER.with_name("yiwo" + test_server.SERVER.suffix)
    unittest.main()
