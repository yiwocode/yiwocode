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
    def connect_client(self, address, server):
        root = tempfile.TemporaryDirectory(dir=os.environ["TMP"])
        self.addCleanup(root.cleanup)
        self.env = dict(os.environ, YIWO_CLIENT_DIR=root.name)
        host = "{}:{}".format(*address)
        for args in (["add", "local", "http://" + host, server, "member"],
                     ["use", "local", "--confirm", server + "/member@" + host]):
            subprocess.run([CLI, "connection", *args], env=self.env, timeout=4, check=True, capture_output=True)

    def call(self, *args, status=0):
        import fcntl
        import pty
        import select
        import termios

        def control():
            os.setsid()
            fcntl.ioctl(0, termios.TIOCSCTTY, 0)

        master, slave = pty.openpty()
        try:
            proc = subprocess.Popen([CLI, "session", *args, "--json"], env=self.env, preexec_fn=control,
                                    stdin=slave, stdout=subprocess.PIPE, stderr=subprocess.PIPE)
            try:
                deadline = time.monotonic() + 6
                prompt = b""
                while b"Password: " not in prompt:
                    if proc.poll() is not None or time.monotonic() > deadline:
                        self.fail("session command did not request protected authentication")
                    if select.select([master], [], [], 0.05)[0]:
                        prompt += os.read(master, 4096)
                        self.assertLess(len(prompt), 4096)
                self.assertFalse(termios.tcgetattr(slave)[3] & termios.ECHO)
                os.write(master, b"fixture-password\n")
                out, err = proc.communicate(timeout=10)
            finally:
                if proc.poll() is None:
                    proc.kill()
                proc.communicate(timeout=3)
        finally:
            os.close(master)
            os.close(slave)
        self.assertFalse(b"fixture-password" in out + err or b"\x1b" in out + err)
        self.assertEqual(proc.returncode, status, err)
        if status:
            self.assertFalse(out)
            return err
        self.assertFalse(err)
        self.assertEqual(len(out.splitlines()), 1)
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
                if mode == "gap":
                    return self.reply(200, dict(suffix, items=suffix["items"][1:]))
                if len(cursors) == 2:
                    return self.reply(200, prefix)
                self.reply(200, suffix, truncate=len(cursors) == 3)

        with HTTPServer(("127.0.0.1", 0), Handler) as fixture:
            loop = threading.Thread(target=fixture.serve_forever, kwargs=dict(poll_interval=0.02))
            loop.start()
            try:
                self.connect_client(fixture.server_address, server)
                status = 3 if mode in ("revoke", "cleanup") else 5 if mode in ("unknown", "receipt") else 0
                result = self.call("attach", session, status=status)
            finally:
                fixture.shutdown()
                loop.join(timeout=3)
        self.assertEqual(logouts, [1])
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
