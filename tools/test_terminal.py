"""Drive the full-screen client on disposable loopback identities."""

from contextlib import closing
import hashlib
import json
import os
import re
from pathlib import Path
import shutil
import sqlite3
import subprocess
import sys
import tempfile
import time
import unittest

import test_http
import test_server


@unittest.skipUnless(os.name == "posix", "requires a Unix pseudo-terminal")
class TerminalTests(unittest.TestCase):
    instance = test_http.HttpTests.instance
    request = test_http.HttpTests.request

    def setUp(self):
        tmp = tempfile.TemporaryDirectory(dir=os.environ["TMP"])
        self.addCleanup(tmp.cleanup)
        self.root = Path(tmp.name)
        self.env = dict(os.environ, YIWO_EPHEMERAL="1", YIWO_CLIENT_DIR=str(self.root / "client"))
        # Opening a project now checks host login. Never use the developer's Codex home.
        self.service_settings = {"CODEX_HOME": str(self.root / "codex-home")}

    def register(self, name, address, db, account="admin"):
        with closing(sqlite3.connect(db)) as conn:
            server = conn.execute("SELECT server_id FROM server_meta").fetchone()[0]
        subprocess.run([CLI, "connection", "add", name, "http://%s:%s" % address, server, account],
                       env=self.env, timeout=5, capture_output=True, check=True)
        return server

    def start(self, marker="Enter choose", wrapper=(), args=()):
        import fcntl
        import pty
        import struct
        import termios

        import terminal_fixture

        self.master, self.slave = pty.openpty()
        for fd in (self.master, self.slave):
            self.addCleanup(os.close, fd)
        fcntl.ioctl(self.slave, termios.TIOCSWINSZ, struct.pack("HHHH", 32, 114, 0, 0))
        self.original = termios.tcgetattr(self.slave)
        self.client = terminal_fixture.spawn([*wrapper, CLI, *args], env=self.env,
                                       stdin=self.slave, stdout=self.slave, stderr=self.slave)
        self.addCleanup(terminal_fixture.release, self.client)

        def cleanup():
            if self.client.poll() is None:
                self.client.kill()
            self.client.wait(timeout=5)

        self.addCleanup(cleanup)
        self.pending = b""
        self.modes = {}
        self.expect(marker)

    def expect(self, label, keys=b""):
        import select

        if keys:
            os.write(self.master, keys)
        end = time.monotonic() + 6
        marker = label.encode()
        while marker not in self.pending:
            if self.client.poll() is not None and not select.select([self.master], [], [], 0)[0]:
                self.fail("unexpected terminal exit")
            if time.monotonic() >= end:
                self.fail("missing screen marker " + label)
            if select.select([self.master], [], [], 0.05)[0]:
                self.pending += os.read(self.master, 65536)
                self.assertFalse(b"fixture-password" in self.pending or b"\x1b]2;unsafe-title" in self.pending)
        before, _, self.pending = self.pending.partition(marker)
        for mode, state in re.findall(rb"\x1b\[\?(1049|25|2004)([hl])", before + marker):
            initial, _ = self.modes.get(mode, (state, state))
            self.modes[mode] = (initial, state)
        return before

    def choose(self, movement=b"", cached=False):
        if cached:
            screen = self.expect("s switch", movement + b"\r")
            self.assertNotIn(b"y confirm", screen)
            self.assertNotIn(b"Password: ", screen)
            return screen
        self.expect("y confirm", movement + b"\r")
        self.expect("Password: ", b"y")
        return self.expect("s switch", b"fixture-password\r")

    def after_preview(self, label, key):
        # A marker can arrive during painting. Model a separate keypress
        # after the preview settles, not a confirmation queued during redraw.
        import select

        deadline = time.monotonic() + 2
        while select.select([self.master], [], [], .05)[0]:
            self.assertLess(time.monotonic(), deadline)
            data = os.read(self.master, 65536)
            self.assertTrue(data)
            self.pending += data
            self.assertNotIn(b"fixture-password", self.pending)
            self.assertNotIn(b"\x1b]2;unsafe-title", self.pending)
        self.assertNotIn(label.encode(), self.pending)
        return self.expect(label, key)

    def stop(self, keys=b"q"):
        import termios

        self.expect("\x1b[?1049l", keys)
        self.assertEqual(self.client.wait(timeout=6), 0)
        self.assertEqual(self.original, termios.tcgetattr(self.slave))

    def project(self, *options):
        import socket
        import test_projects

        with socket.socket() as sock:
            sock.bind(("127.0.0.1", 0))
            port = sock.getsockname()[1]
        parent = self.root / "projects"
        (parent / "demo").mkdir(parents=True)
        self.address, self.db = self.instance("--project-root", parent, "--listen",
                                              f"127.0.0.1:{port}", *options)
        self.register("dev", self.address, self.db)
        self.admin = test_projects.ProjectTests.login(self, self.address, "admin")
        return test_projects.ProjectTests.register(self, "demo", "demo", name="Example")

    def sessions(self):
        return self.request(self.address, "sessions", 200, self.admin)[0]["items"]

    def profiles(self):
        self.assertIn(b"Example", self.expect("Enter project", b"p"))
        self.expect("f fixtures", b"\r")
        self.assertIn(b"deterministic", self.expect("Enter profile", b"f"))

    def create(self):
        self.expect("y create private", b"\r")
        screen = self.expect("Esc home   q disconnect", b"y")
        session, = self.sessions()
        self.assertIn(session["id"].encode(), screen)
        self.assertIn(b"mock", screen)
        return session["id"]

    def test_brief_requires_session(self):
        self.start("usage: yiwo file", args=("file", "changes"))
        self.assertEqual(self.client.wait(timeout=5), 2)

    def test_brief_commands(self):
        self.env.pop("YIWO_EPHEMERAL", None)
        project = self.project()
        self.start()
        self.choose()
        self.stop()

        def call(*args, status=0):
            result = subprocess.run([CLI, *args], env=self.env, capture_output=True,
                                    stdin=subprocess.DEVNULL, start_new_session=True, timeout=10)
            self.assertEqual(result.returncode, status, result.stderr)
            self.assertNotIn(b"fixture-password", result.stdout + result.stderr)
            return result

        lock, = (self.root / "client").glob("login-*.lock")
        lock.chmod(0o644)
        self.assertIn(b"Cannot read protected login", call("status", "--json", status=5).stderr)
        lock.chmod(0o600)
        state = json.loads(call("status", "--json").stdout)
        self.assertEqual(state["address"], "http://%s:%s" % self.address)
        self.assertTrue(state["authenticated"] and state["projectRootConfigured"] and state["web"])
        self.assertNotIn(str(self.root), str(state))
        self.start("f fixtures", args=("project", "open", "Example"))
        self.stop(b"\x03")
        self.start("Selected", args=("project", "use", "Example"))
        self.assertEqual(self.client.wait(timeout=5), 0)
        (self.root / "projects/second").mkdir()
        self.start("Relative directory: ", args=("project", "register", "Other"))
        self.assertIn(b"secon", self.expect("Request ID", b"seconX\x7fd\r"))
        self.assertEqual(self.client.wait(timeout=5), 0)
        self.assertEqual(len(json.loads(call("project", "list", "--json").stdout)["items"]), 2)
        self.start("Request ID", args=("session", "create", "--profile", "mock", "--title", "Daily"))
        self.assertEqual(self.client.wait(timeout=6), 0)
        item, = self.sessions()
        self.assertEqual((item["workspaceId"], item["title"]), (project["workspaceId"], "Daily"))
        self.start("owned", args=("session", "list"))
        self.assertEqual(self.client.wait(timeout=5), 0)
        self.start("Esc home", args=("session", "open", "Daily"))
        self.stop(b"\x03")
        report = self.root / "projects/demo/report"
        report.write_text("sample")
        self.start("Review input: ", args=("file", "read"))
        self.assertIn(b"report", self.expect("sample", b"report\r"))
        self.assertEqual(self.client.wait(timeout=6), 0)
        self.start("Request ID", args=("session", "create", "Other", "--profile", "mock", "--title", "Daily"))
        self.assertEqual(self.client.wait(timeout=6), 0)
        self.start("Multiple matches", args=("session", "open", "Daily"))
        self.assertNotEqual(self.client.wait(timeout=5), 0)
        self.assertEqual(len(self.sessions()), 2)
        call("session", "create", "Other", "--profile", "mock", status=2)
        call("project", "register", "Other", "--json", status=2)
        call("logout")
        self.assertFalse(json.loads(call("status", "--json").stdout)["authenticated"])

    def test_brief_lost_receipt(self):
        from http.client import HTTPConnection
        from http.server import BaseHTTPRequestHandler, HTTPServer
        import threading

        self.env.pop("YIWO_EPHEMERAL", None)
        self.project()
        upstream = self.address
        writes = []

        class DropReceipt(BaseHTTPRequestHandler):
            def log_message(self, *args):
                pass

            def do_GET(self):
                size = int(self.headers.get("Content-Length", 0))
                headers = {k: v for k, v in self.headers.items() if k.lower() != "host"}
                with closing(HTTPConnection(*upstream, timeout=5)) as client:
                    client.request(self.command, self.path, self.rfile.read(size) if size else None, headers)
                    response = client.getresponse()
                    data = response.read()
                    if self.command == "POST" and self.path.endswith("/sessions"):
                        writes.append((self.headers["idempotency-key"], response.status))
                        self.close_connection = True
                        return
                    self.send_response(response.status)
                    self.end_headers()
                    self.wfile.write(data)

            do_POST = do_GET

        with HTTPServer(("127.0.0.1", 0), DropReceipt) as fixture:
            loop = threading.Thread(target=fixture.serve_forever, kwargs=dict(poll_interval=0.02))
            loop.start()
            try:
                self.env["YIWO_CLIENT_DIR"] = str(self.root / "receipt")
                self.register("test", fixture.server_address, self.db)
                self.start()
                self.choose()
                self.stop()
                self.start("Request ID ", args=("session", "create", "Example", "--profile", "mock"))
                request = self.expect("Check before retrying").strip().decode()
                self.assertRegex(request, r"^[0-9a-f]{32}$")
                self.assertNotEqual(self.client.wait(timeout=6), 0)
                self.assertEqual(writes, [(request, 201)])
                self.assertEqual(len(self.sessions()), 1)
            finally:
                fixture.shutdown()
                loop.join(timeout=3)

    def test_brief_missing_root(self):
        self.env.pop("YIWO_EPHEMERAL", None)
        self.register("test", *self.instance())
        self.start()
        self.choose()
        self.stop()
        self.start("--project-root", args=("project", "register", "Example"))
        self.assertNotEqual(self.client.wait(timeout=5), 0)
        state = json.loads(subprocess.check_output([CLI, "status", "--json"], env=self.env, timeout=5))
        self.assertIs(state["projectRootConfigured"], False)
        self.assertNotIn(str(self.root), str(state))

    def test_shared_terminal_login(self):
        self.env.pop("YIWO_EPHEMERAL", None)
        self.env.update(SSH_TTY="/dev/pts/fixture", DISPLAY="", DBUS_SESSION_BUS_ADDRESS="")
        self.project()
        self.start()
        self.choose()
        self.stop()
        self.start("s switch")
        self.stop()

        def command(*args, status=0):
            result = subprocess.run([CLI, *args, "--json"], env=self.env, capture_output=True,
                                    stdin=subprocess.DEVNULL, start_new_session=True, timeout=12)
            self.assertFalse(any(secret in result.stdout + result.stderr
                                 for secret in (b"fixture-password", b"accessToken", b"refreshToken")))
            self.assertEqual(result.returncode, status, result.stderr)
            return json.loads(result.stdout) if not status else None

        command("project", "list")
        command("session", "list")
        with closing(sqlite3.connect(self.db)) as db, db:
            db.execute("UPDATE device_tokens SET issued_at=1,access_until=901 WHERE login_id IN "
                       "(SELECT login_id FROM device_families WHERE client='cli')")
        import concurrent.futures
        with concurrent.futures.ThreadPoolExecutor(3) as pool:
            list(pool.map(lambda _: command("project", "list"), range(3)))
        with closing(sqlite3.connect(self.db)) as db:
            self.assertEqual(db.execute("SELECT count(*) FROM device_audit WHERE action='device.refresh' "
                                        "AND outcome='success'").fetchone(), (1,))
        self.restart()
        self.start("s switch")
        command("logout")
        self.stop()
        self.start("y confirm")
        self.stop()
        self.assertFalse(any(b"fixture-password" in f.read_bytes() for f in (self.root / "client").iterdir()
                             if f.is_file()))

    def test_shared_terminal_factor_and_local_logout(self):
        import test_cli_auth

        self.env.pop("YIWO_EPHEMERAL", None)
        key = self.root / "key"
        key.write_bytes(os.urandom(32))
        key.chmod(0o600)
        address, db = self.instance("--mfa-key-file", key)
        server = self.register("one", address, db)
        codes = test_cli_auth.enroll_admin(self, address, server)
        self.start()
        self.expect("y confirm", b"\r")
        self.expect("Password: ", b"y")
        self.expect("Factor or recovery code: ", b"fixture-password\r")
        self.expect("s switch", codes[0].encode() + b"\r")
        self.stop()
        command = [CLI, "login", "--json"]
        response = subprocess.run(command, env=self.env, capture_output=True, timeout=8, check=True)
        self.assertEqual(json.loads(response.stdout), {"state": "authenticated", "storage": "protected"})
        self.start("s switch")
        self.expect("Signed out of CLI and TUI", b"X")
        self.stop()
        self.assertFalse(list((self.root / "client").glob("login-*.bin")))
        with closing(sqlite3.connect(db)) as conn:
            self.assertEqual(conn.execute("SELECT count(*) FROM device_families WHERE revoked_at IS NULL").fetchone(), (0,))

    def test_shared_terminal_offline_and_storage_failure(self):
        self.env.pop("YIWO_EPHEMERAL", None)
        self.project()
        self.start()
        self.choose()
        self.stop()
        directory = self.root / "client"
        record, = directory.glob("login-*.bin")
        self.assertEqual(record.stat().st_mode & 0o077, 0)
        key, = directory.glob("login-*.key")
        before = record.read_bytes()
        key.chmod(0o644)
        failure = subprocess.run([CLI, "login", "--json"], env=self.env, start_new_session=True,
                                 capture_output=True, timeout=8)
        self.assertFalse(failure.stdout)
        self.assertIn(b"protected login", failure.stderr)
        key.chmod(0o600)
        self.server_process.terminate()
        self.server_process.wait(timeout=5)
        outcome = subprocess.run([CLI, "project", "list", "--json"], env=self.env,
                                 capture_output=True, timeout=8)
        self.assertNotEqual(outcome.returncode, 0)
        self.assertTrue(before == record.read_bytes())
        outcome = subprocess.run([CLI, "logout", "--json"], env=self.env,
                                 capture_output=True, timeout=8)
        self.assertNotEqual(outcome.returncode, 0)
        self.assertIn(b"Remote revocation unconfirmed", outcome.stderr)
        self.assertFalse(record.exists())

    def test_shared_terminal_storage_unavailable(self):
        self.env.pop("YIWO_EPHEMERAL", None)
        self.project()
        self.start()
        self.expect("y confirm", b"\r")
        self.expect("Password: ", b"y")
        directory = self.root / "client"
        lock, = directory.glob("login-*.lock")
        lock.with_suffix(".key").mkdir()
        self.expect("Temporary login only", b"fixture-password\r")
        self.expect("s switch")
        self.stop()
        self.assertFalse(list(directory.glob("login-*.bin")))

    def test_shared_terminal_switch_and_revocation(self):
        self.env.pop("YIWO_EPHEMERAL", None)
        project = self.project()
        (self.root / "projects/demo/example.txt").write_text("fixture-document")
        self.start()
        self.choose()
        self.stop()
        self.start("Review input: ", args=("file", "read", project["workspaceId"], "--json"))
        self.expect("fixture-document", b"example.txt\r")
        self.assertEqual(self.client.wait(timeout=6), 0)
        server = self.register("other", self.address, self.db, "member")
        self.start("y confirm", args=("connect", "other"))
        self.expect("Password: ", b"y")
        self.expect("s switch", b"fixture-password\r")
        self.stop()
        second, db = self.instance()
        self.register("lab", second, db)
        self.start("y confirm", args=("connect", "lab"))
        self.expect("Password: ", b"y")
        self.expect("s switch", b"fixture-password\r")
        self.stop()
        for name in ("dev", "other", "lab"):
            self.start("s switch", args=("connect", name))
            self.stop()
        with closing(sqlite3.connect(self.db)) as conn, conn:
            conn.execute("UPDATE password_policy SET disabled=1 WHERE user_id='member'")
        self.start("y confirm", args=("connect", "other"))
        self.stop()
        self.start("s switch")
        self.stop()
        with closing(sqlite3.connect(self.db)) as conn, conn:
            conn.execute("UPDATE device_families SET revoked_at=unixepoch() WHERE user_id='first'")
        self.start("y confirm")
        self.stop()
        self.start("s switch", args=("connect", "lab"))
        self.stop()
        with closing(sqlite3.connect(db)) as conn, conn:
            conn.execute("UPDATE server_meta SET server_id=?", (server,))
        self.start("Enter choose", args=("connect", "lab"))
        self.stop()

    def test_shared_terminal_slow_renewal_and_interrupted_logout(self):
        self.env.pop("YIWO_EPHEMERAL", None)
        self.project()
        self.start()
        self.choose()
        record, = (self.root / "client").glob("login-*.bin")
        with closing(sqlite3.connect(self.db)) as db:
            db.execute("UPDATE device_tokens SET issued_at=1,access_until=901")
            db.commit()
            db.execute("BEGIN IMMEDIATE")
            os.write(self.master, b"d\x1b")
            deadline = time.monotonic() + 9
            while record.exists() and time.monotonic() < deadline:
                time.sleep(.02)
            self.assertFalse(record.exists())
            time.sleep(.72)
            db.rollback()
        self.expect("s switch")
        self.stop()
        result = subprocess.run([CLI, "login", "--json"], env=self.env, capture_output=True,
                                start_new_session=True, timeout=8)
        self.assertEqual(result.returncode, 0)
        import signal
        os.kill(self.server_process.pid, signal.SIGSTOP)
        try:
            with subprocess.Popen([CLI, "logout"], env=self.env, stdout=subprocess.PIPE,
                                  stderr=subprocess.PIPE) as proc:
                try:
                    deadline = time.monotonic() + 3
                    while record.exists() and time.monotonic() < deadline:
                        time.sleep(.02)
                    self.assertFalse(record.exists())
                finally:
                    proc.kill()
        finally:
            os.kill(self.server_process.pid, signal.SIGCONT)

    def test_locale_system_and_denial(self):
        self.project()
        self.env.update(LC_ALL="zh_CN.UTF-8", LANG="en_US.UTF-8", YIWO_LOCALE="system")
        self.start("Enter 选择")
        self.expect("y 确认", b"\r")
        self.expect("密码：", b"y")
        result = self.expect("认证或目标核验失败", b"incorrect-secret\r")
        self.assertNotIn(b"incorrect-secret", result)
        self.stop()

    def test_locale_transfer_consent(self):
        self.env.update(TZ="Asia/Singapore", YIWO_LOCALE="en")
        self.handoff_target()
        self.expect("s switch", b"\x1b")
        self.expect("F2 中文", b"\x1bOQ")
        self.expect("Enter 重新打开", b"l")
        self.expect("e 编辑", b"\r")
        self.expect("v 预览", b"b")
        self.expect("目标配置 ID", b"p")
        self.expect("v 预览", b"mock-alt\r")
        screen = self.expect("y 确认切换", b"v")
        self.assertIn(b"+08:00", screen)
        self.assertIn(b'Z"', screen)
        for label in ["隐私", "工作目录", "费用", "控制权与审批"]:
            self.assertIn(label.encode(), screen)
        self.expect("已取消预览", b"\x1b")
        self.stop(b"\x03")
        with closing(sqlite3.connect(self.db)) as db:
            self.assertEqual(db.execute("SELECT count(*) FROM handoff_attempts").fetchone(), (0,))

    def test_locale_presentation(self):
        import re
        self.project()
        self.env.update(YIWO_LOCALE="en", YIWO_THEME="system", TZ="Asia/Singapore")
        self.env.pop("NO_COLOR", None)
        self.request(self.address, "auth/logout", 204, self.admin, b"")
        with closing(sqlite3.connect(self.db)) as db, db:
            db.execute("UPDATE notifications SET recorded_at=1704067200")
        self.start()
        self.choose()
        self.expect("F2 中文", b"\x1bOQ")
        light = self.expect("F3 浅色", b"\x1bOR")
        dark = self.expect("F3 深色", b"\x1bOR")
        for frame in [light, dark]:
            self.assertRegex(frame, rb"\x1b\[48;")
        self.assertNotEqual(re.findall(rb"\x1b\[48;[^m]+m", light)[-1],
                            re.findall(rb"\x1b\[48;[^m]+m", dark)[-1])
        self.expect("F4 无色", b"\x1bOS")
        page = self.expect("m 标为已读", b"n")
        self.assertIn(b"2024-01-01 08:00:00 +08:00", page)
        self.assertIn("登录已结束".encode(), page)
        self.assertNotRegex(page, rb"\x1b\[(?:38|48);")
        self.expect("F2 中文", b"\x1b")
        self.expect("F3 跟随系统", b"\x1bOR")
        self.expect("F2 English", b"\x1bOQ")
        self.stop()

    def test_saved_appearance(self):
        self.project()
        self.env.update(YIWO_LOCALE="en", YIWO_THEME="system")
        self.env.pop("NO_COLOR", None)
        self.start()
        self.choose()
        self.expect("Enter save", b",")
        self.expect("Appearance   Light", b"jl")
        self.expect("F3 System", b"\x1b")
        self.expect("Enter save", b",")
        self.expect("Appearance   Dark", b"jh")
        self.expect("F3 Dark", b"\r")
        self.stop()
        self.start()
        self.assertIn(b"F3 Dark", self.choose())
        self.stop()

    def test_locale_composition_and_json(self):
        import test_session_client
        self.run_mock = True
        self.project()
        self.env.update(YIWO_LOCALE="en", YIWO_THEME="dark", NO_COLOR="1", TZ="America/Los_Angeles")
        self.start()
        self.choose()
        self.profiles()
        sid = self.create()
        self.expect("Ctrl-S send", b"e")
        text = "中文e\u0301\nConnections\x13\x1b]2;unsafe-title\x07\u009b31m\u202e\u2028最后"
        keys = "中文e\u0301".encode() + b"\r\x1b[200~" + text.split("\n")[1].encode() + b"\x1b[201~"
        draft = self.expect("最后", keys)
        self.assertNotRegex(draft, rb"\x1b\[(?:38|48);")
        path = f"sessions/{sid}"
        self.assertEqual(self.request(self.address, path + "/snapshot", 200, self.admin)[0]["throughSeq"], 0)
        self.expect("turn.completed", b"\x13")
        self.expect("Esc home   q disconnect")
        self.expect("s switch", b"\x1b")
        self.expect("F2 中文", b"\x1bOQ")
        self.expect("Enter 重新打开   Esc 首页", b"l")
        screen = self.expect("Esc 首页", b"\r")
        self.assertIn(b"Connections", screen)
        self.assertIn(b"Mock reply.", screen)
        self.assertRegex(screen, rb" -0[78]:00")
        self.stop()
        server = self.request(self.address, "server", 200, self.admin)[0]["serverId"]
        test_session_client.CLI = CLI
        test_session_client.Device.connect_client(self, self.address, server, "admin")
        self.env.update(YIWO_THEME="dark", YIWO_LOCALE="en")
        for machine in [True, False]:
            result = test_session_client.Device.call(self, "attach", sid, machine=machine)
            self.assertEqual([item["text"] for item in result["items"]], [text, "Mock reply."])

    def test_notification_keyboard_and_cli(self):
        import test_session_client

        self.run_mock = True
        self.project("--mock-runtime", "interactive")
        self.start()
        self.choose()
        self.profiles()
        sid = self.create()
        self.expect("Ctrl-S send", b"e")
        self.expect("turn.start accepted", b"private-notice-text\x13")
        self.expect("waiting_approval")
        self.expect("s switch", b"\x1b")

        def alerts():
            return self.request(self.address, "notifications", 200, self.admin)[0]["items"]

        def select(items):
            row = next(i for i, item in enumerate(items) if item["kind"] == "approval")
            view = self.expect("Enter open", b"n")
            self.assertNotIn(b"private-notice-text", view)
            for _ in range(row):
                self.expect("Enter open", b"j")
            return items[row]

        approval = select(alerts())
        self.assertFalse(approval["read"])
        self.assertIn(sid.encode(), self.expect("Esc home   q disconnect", b"\r"))
        self.expect("Work controls", b"w")
        self.expect("y confirm approval.respond", b"a")
        self.expect("Esc back to timeline", b"\x1b")
        self.expect("Esc home   q disconnect", b"\x1b")
        self.expect("s switch", b"\x1b")
        select(alerts())
        test_session_client.CLI = CLI
        server = self.request(self.address, "server", 200, self.admin)[0]["serverId"]
        test_session_client.Device.connect_client(self, self.address, server, "admin")

        def cli(*args, status=0):
            return test_session_client.Device.call(self, *args, status=status, group="notifications")

        self.assertIn(approval, cli("list")["items"])
        self.assertEqual(cli("read", approval["id"]), dict(id=approval["id"], read=True))
        self.assertIn(dict(approval, read=True), alerts())
        self.expect("> read   Approval needed")
        self.assertIn(dict(approval, read=True), cli("list")["items"])
        state = self.request(self.address, f"sessions/{sid}/snapshot", 200, self.admin)[0]
        self.request(self.address, f"sessions/{sid}/commands", 202, self.admin,
                     dict(kind="command", version=1, sessionId=sid, id="elsewhere", type="approval.respond",
                          expectedRevision=state["revision"],
                          payload=dict(approvalId=state["approvals"][0]["approvalId"], decision="deny")))
        deadline = time.monotonic() + 6
        while self.request(self.address, f"sessions/{sid}/snapshot", 200, self.admin)[0]["activeTurn"]:
            self.assertLess(time.monotonic(), deadline)
            time.sleep(.04)
        self.expect("Request no longer pending", b"\r")
        self.expect("s switch", b"\x1b")
        cli("read", "0"*32, status=3)
        self.stop()
        with closing(sqlite3.connect(self.db)) as db:
            self.assertEqual(db.execute("SELECT count(*) FROM commands WHERE operation='approval.respond'").fetchone(), (1,))

    def test_notification_usage(self):
        for args in [[], ["read", "../x"], ["list", "--cursor", "abc"], ["list", "--json", "extra"]]:
            proc = subprocess.run([CLI, "notifications", *args], env=self.env, stdin=subprocess.DEVNULL,
                                  capture_output=True, timeout=4)
            self.assertEqual(proc.returncode, 2)
            self.assertFalse(proc.stdout)
            self.assertIn(b"yiwo notifications", proc.stderr)

    def administration_fixture(self):
        import test_administration
        import test_projects

        self.account_ids = test_administration.AdministrationTests.account_ids
        self.login = test_projects.ProjectTests.login.__get__(self)
        self.get = test_administration.AdministrationTests.get.__get__(self)
        self.proof = test_administration.AdministrationTests.proof.__get__(self)
        project = self.project()
        self.server = self.get("server")["serverId"]
        self.user = self.account_ids["member"]
        return project["id"]

    def test_administration_keyboard(self):
        project = self.administration_fixture()
        member = self.login(self.address, "member")
        login = self.get("devices", member)["items"][0]["loginId"]
        path = f"projects/{project}/members"
        self.start()
        self.choose()
        self.expect("Enter project", b"p")
        self.assertIn(project.encode(), self.expect("g grant", b"m"))
        self.expect("Tab project members", b"\t")
        self.assertIn(project.encode(), self.expect("Tab my devices", b"\t"))
        self.expect("1 view", b"g")
        self.expect(self.user, b"j")
        review = self.expect("y confirm change", b"2y")
        self.assertIn(self.server.encode(), review)
        self.assertIn(b"execute", review)
        self.expect("y confirm change", b"\x1b[200~y\x1b[201~")
        self.assertEqual(self.get(path)["items"], [])
        self.expect("g grant", b"\x1b")
        self.expect("1 view", b"g")
        self.expect(self.user, b"j")
        self.expect("y confirm change", b"2")
        self.expect("Change saved", b"y")
        self.assertEqual(self.get(path)["items"], [dict(userId=self.user, scope="execute")])
        self.expect("y confirm change", b"x")
        self.expect("Change saved", b"y")
        self.assertFalse(self.get(path)["items"])
        self.expect("s switch", b"\x1b")
        self.expect("d devices", b"u")
        self.expect(self.user, b"j")
        self.expect(login, b"d")
        self.assertIn(login.encode(), self.expect("y confirm change", b"x"))
        self.expect("Current password: ", b"y")
        self.expect("Change saved", b"fixture-password\r")
        self.get("devices", member, 401)
        self.expect("s switch", b"\x1b")
        for _ in range(65):
            self.get("devices")
        audit = self.expect("j/k move", b"i")
        self.assertIn(b"Audit", audit)
        self.assertIn(b"decision", audit)
        self.expect("n next page")
        self.assertIn(b"decision", self.expect("j/k move", b"n"))
        self.stop()

    def downgrade_controller(self):
        self.administration_fixture()

        def role(actor, user, desired):
            headers = {**self.proof("role", actor), "If-Match": '"1"'}
            self.request(self.address, "users/" + user, 200, headers, dict(role=desired), method="PATCH")

        role(self.admin, self.user, "Admin")
        other = self.login(self.address, "member")
        self.start()
        self.choose()
        self.expect("d devices", b"u")
        self.expect(self.user, b"j")
        self.expect("d devices")
        role(other, self.account_ids["admin"], "Viewer")

    def test_administration_quit_after_downgrade(self):
        self.downgrade_controller()
        self.stop()

    def test_administration_interrupt_after_downgrade(self):
        self.downgrade_controller()
        self.stop(b"\x03")

    def test_administration_downgrade(self):
        self.downgrade_controller()
        cleared = self.expect("Enter choose", b"k")
        self.assertIn(b"Administration unavailable", cleared)
        self.assertIn(b"\x1b[2J", cleared)
        self.assertNotIn(self.user.encode(), cleared)
        self.assertNotIn(b"username", cleared)
        self.stop()

    def test_administration_current_device(self):
        self.administration_fixture()
        self.register("viewer", self.address, self.db, "peer")
        self.start()
        self.choose(b"j")
        self.expect("x revoke", b"b")
        self.assertIn(b"Current login", self.expect("y confirm change", b"x"))
        self.expect("Current password: ", b"y")
        self.assertIn(b"Login revoked", self.expect("Enter choose", b"fixture-password\r"))
        self.stop()

    def test_administration_viewer(self):
        self.administration_fixture()
        self.register("viewer", self.address, self.db, "peer")
        self.start()
        self.choose(b"j")
        self.expect("x revoke", b"b")
        self.expect("s switch", b"\x1b")
        self.expect("Administration unavailable", b"i")
        self.stop()

    def test_administration_commands(self):
        import test_session_client as client

        project = self.administration_fixture()
        client.CLI = CLI
        connect = client.Device.connect_client.__get__(self)
        call = client.Device.call.__get__(self)
        connect(self.address, self.server, "admin")
        users = call("list", group="user")
        self.assertEqual(users["items"][1]["userId"], self.user)
        self.assertTrue(call("list", group="audit")["items"])
        member = self.login(self.address, "member")
        login = call("list", self.user, group="device")["items"][0]["loginId"]
        grant = ("grant", project, self.user, "view", "1")
        call(*grant, group="member", confirm="no", status=3)
        self.assertFalse(call("list", project, group="member")["items"])
        self.assertEqual(call(*grant, group="member", confirm="yes")["aclRevision"], 2)
        call("remove", project, self.user, "1", group="member", confirm="yes", status=4)
        self.assertEqual(call("list", project, group="member")["items"][0]["scope"], "view")
        call("remove", project, self.user, "2", group="member", confirm="yes")
        call("revoke", self.user, login, group="device", confirm="yes", reauth=True)
        self.get("devices", member, 401)
        connect(self.address, self.server, "peer")
        self.assertTrue(call("list", "self", group="device")["items"])
        call("list", group="audit", status=3)
        call("list", group="user", status=3)
        call("list", self.user, group="device", status=3)
        call("list", project, group="member", status=3)
        call("grant", project, self.user, "execute", "3", group="member", confirm="yes", status=3)
        self.assertFalse(self.get(f"projects/{project}/members")["items"])

    @unittest.skipUnless(shutil.which("openssl"), "Requires OpenSSL")
    def test_https_settings_identity(self):
        self.https_settings_identity(legacy_enrollment=False)

    @unittest.skipUnless(shutil.which("openssl"), "Requires OpenSSL")
    def test_https_settings_identity_with_legacy_enrollment(self):
        self.https_settings_identity(legacy_enrollment=True)

    @unittest.skipUnless(shutil.which("openssl"), "Requires OpenSSL")
    def test_https_settings_identity_with_bound_factor(self):
        self.https_settings_identity(legacy_enrollment=True, bound=True)

    def https_settings_identity(self, *, legacy_enrollment, bound=False):
        import ssl

        import test_cli_auth

        address, db = self.instance(*test_http.tls_fixture(self.root))
        with closing(sqlite3.connect(db)) as conn, conn:
            server = conn.execute("SELECT server_id FROM server_meta").fetchone()[0]
            if legacy_enrollment:
                conn.execute("UPDATE password_policy SET enroll_required=1 WHERE user_id='first'")
        ca = self.root / "ca.pem"
        if bound:
            self.test_tls = ssl.create_default_context(cafile=str(ca))
            codes = test_cli_auth.enroll_admin(self, address, server)
            with closing(sqlite3.connect(db)) as conn, conn:
                conn.execute("UPDATE password_policy SET enroll_required=1 WHERE user_id='first'")
        digest = hashlib.sha256(ssl.PEM_cert_to_DER_cert(ca.read_text())).hexdigest()
        subprocess.run([CLI, "connection", "add", "dev", "https://%s:%s" % address, server,
                        "admin", "--ca-file", ca], env=self.env, timeout=5, capture_output=True, check=True)
        self.start()
        self.expect("y confirm", b"\r")
        self.expect("Password: ", b"y")
        if bound:
            self.expect("Factor or recovery code: ", b"fixture-password\r")
            self.expect("s switch", codes[0].encode() + b"\r")
        else:
            self.expect("s switch", b"fixture-password\r")
        first = self.expect("Enter review", b"o")
        self.assertIn(digest[-12:].encode(), first)
        self.expect("Proposed 4", b"4")
        self.expect("y save policy", b"\r")
        if bound:
            self.expect("Current password: ", b"y")
            self.expect("Factor or recovery code: ", b"fixture-password\r")
            self.expect("Policy saved", codes[1].encode() + b"\r")
        else:
            self.expect("Enter review", b"\x1b")
        self.expect("s switch", b"\x1b")
        self.stop()

    def test_personal_factor_command(self):
        import test_cli_auth

        key = self.root / "key"
        key.write_bytes(os.urandom(32))
        key.chmod(0o600)
        address, db = self.instance("--mfa-key-file", key)
        server = self.register("one", address, db)
        identity = server + "/admin@%s:%s" % address
        subprocess.run([CLI, "connection", "use", "one", "--confirm", identity],
                       env=self.env, timeout=5, capture_output=True, check=True)
        for cancel in (True, False):
            self.start("Password: ", args=("mfa", "enable"))
            self.expect("Current password: ", b"fixture-password\r")
            uri = self.expect("empty to cancel): ", b"fixture-password\r")
            if cancel:
                os.write(self.master, b"\r")
                self.assertEqual(self.client.wait(timeout=5), 0)
                continue
            _, code = test_cli_auth.enrollment_code(self, uri)
            result = self.expect("MFA enabled.", code + b"\r")
            self.assertEqual(self.client.wait(timeout=5), 0)
        codes = re.findall(rb"\b[A-Z2-7]{32}\b", result)
        self.assertEqual(len(codes), 8)
        self.start("Password: ", args=("mfa", "disable"))
        self.expect("Factor or recovery code: ", b"fixture-password\r")
        self.expect("Current password: ", codes[0] + b"\r")
        self.expect("code to disable MFA: ", b"fixture-password\r")
        self.expect("MFA disabled.", codes[1] + b"\r")
        self.assertEqual(self.client.wait(timeout=5), 0)
        with closing(sqlite3.connect(db)) as conn:
            self.assertFalse(conn.execute("SELECT 1 FROM mfa_factors").fetchone())

    def test_personal_factor_workbench(self):
        import test_cli_auth

        key = self.root / "key"
        key.write_bytes(os.urandom(32))
        key.chmod(0o600)
        address, db = self.instance("--mfa-key-file", key)
        self.register("one", address, db)
        self.start()
        self.choose()
        self.expect("MFA is off. Enable", b"m")
        self.expect("s switch", b"\r")
        self.expect("MFA is off. Enable", b"m")
        self.expect("Current password: ", b"y\r")
        uri = self.expect("empty to cancel): ", b"fixture-password\r")
        _, code = test_cli_auth.enrollment_code(self, uri)
        output = self.expect("Press Enter", code + b"\r")
        codes = re.findall(rb"\b[A-Z2-7]{32}\b", output)
        self.assertEqual(len(codes), 8)
        self.expect("Enter choose", b"\r")
        self.expect("y confirm", b"\r")
        self.expect("Password: ", b"y")
        self.expect("Factor or recovery code: ", b"fixture-password\r")
        self.expect("s switch", codes[0] + b"\r")
        self.expect("MFA is on. Disable", b"m")
        self.expect("Current password: ", b"y\r")
        self.expect("code to disable MFA: ", b"fixture-password\r")
        self.expect("Press Enter", codes[1] + b"\r")
        self.expect("Enter choose", b"\r")
        self.stop()

    def test_settings_keyboard(self):
        self.project("--mock-turns", "8")
        self.start()
        self.choose()
        first = self.expect("Enter review", b"o")
        self.assertIn(b"Server settings", first)
        self.assertIn(b"activeTurns", first)
        self.assertIn(b"Effective 8", first)
        self.expect("Proposed 4", b"4")
        self.expect("y save policy", b"\r")
        self.after_preview("Current password: ", b"y")
        self.expect("Policy saved", b"fixture-password\r")

        def settings():
            return self.request(self.address, "settings", 200, self.admin)[0]

        self.assertEqual(settings()["items"]["activeTurns"]["effective"], 4)
        self.expect("Proposed reset", b"r")
        self.assertIn(b"Projected limit 8", self.expect("y save policy", b"\r"))
        self.after_preview("Current password: ", b"y")
        self.expect("Policy saved", b"fixture-password\r")
        self.assertEqual(settings()["revision"], 3)
        self.assertEqual(settings()["items"]["activeTurns"]["effective"], 8)
        self.expect("Proposed 2", b"2")
        self.expect("y save policy", b"\r")
        self.after_preview("Current password: ", b"y")
        origin = {"Origin": f"http://127.0.0.1:{self.address[1]}"}
        csrf, cookies = self.request(self.address, "auth/csrf", 200, origin)
        pre = {**origin, "Cookie": "yiwo_pre=" + cookies["yiwo_pre"], "X-CSRF-Token": csrf["csrfToken"]}
        _, cookies = self.request(self.address, "auth/login", 200, pre,
                                  dict(username="admin", password="fixture-password", clientKind="web"))
        web = {**origin, "Cookie": "yiwo_session=" + cookies["yiwo_session"]}
        web["X-CSRF-Token"] = self.request(self.address, "auth/csrf", 200, web)[0]["csrfToken"]
        proof = self.request(self.address, "auth/reauth", 200, web,
                             dict(action="settings", password="fixture-password"))[0]
        self.request(self.address, "settings", 200,
                     {**web, "If-Match": '"3"', "Idempotency-Key": "race", "X-Recent-Auth": proof["recentAuth"]},
                     dict(changes=dict(activeTurns=5)), method="PATCH")
        self.expect("Conflict", b"fixture-password\r")
        self.assertEqual(settings()["revision"], 4)
        self.assertEqual(settings()["items"]["activeTurns"]["effective"], 5)
        self.expect("s switch", b"\x1b")
        self.stop()

    def test_settings_host_restart(self):
        self.project("--mock-turns", "2")
        self.start()
        self.choose()
        self.expect("Enter review", b"o")
        self.expect("Proposed 6", b"6")
        self.assertIn(b"Projected limit 2", self.expect("y save policy", b"\r"))
        self.expect("Current password: ", b"y")
        self.address = self.restart("--project-root", self.root / "projects", "--listen",
                                    "127.0.0.1:" + str(self.address[1]), "--mock-turns", "8")
        self.assertIn(b"Effective 8", self.expect("Conflict", b"fixture-password\r"))
        self.stop()
        with closing(sqlite3.connect(self.db)) as db:
            self.assertEqual(db.execute("SELECT count(*) FROM settings_revisions").fetchone(), (0,))

    def test_settings_cancel(self):
        import termios

        self.project()
        self.start()
        self.choose()
        self.expect("Enter review", b"o")
        self.expect("Enter a value in range", b"9\r")
        self.expect("disconnect", b"jjj")
        self.expect("Proposed interrupt", b" ")
        self.expect("y save policy", b"\ry")
        # A queued confirmation and a bracketed paste must leave review open.
        self.expect("y save policy", b"\x1b[200~y\x1b[201~")
        termios.tcsetwinsize(self.slave, (8, 44))
        self.expect("Enlarge terminal")
        self.expect("Enlarge terminal", b"y")
        termios.tcsetwinsize(self.slave, (32, 114))
        self.expect("y save policy")
        self.after_preview("Current password: ", b"y")
        self.assertFalse(termios.tcgetattr(self.slave)[3] & termios.ECHO)
        self.stop(b"\x03")
        with closing(sqlite3.connect(self.db)) as db:
            self.assertEqual(db.execute("SELECT count(*) FROM settings_revisions").fetchone(), (0,))

    def test_settings_viewer(self):
        self.settings_accounts = True
        address, db = self.instance()
        self.register("view", address, db, "member")
        self.start()
        self.choose()
        self.expect("Settings unavailable", b"o")
        with closing(sqlite3.connect(db)) as conn:
            self.assertEqual(conn.execute("SELECT count(*) FROM settings_revisions").fetchone(), (0,))
        self.stop()

    def test_git_recovery(self):
        from http.client import HTTPConnection
        from http.server import BaseHTTPRequestHandler, HTTPServer
        import test_scripts
        import threading

        self.run_mock = True
        self.native_profile_peer()
        (self.root / "login").write_text("chatgpt")
        self.service_settings["PATH"] += os.pathsep + str(Path(shutil.which("git")).parent)
        self.project()
        repo = self.root / "projects/demo"
        git = test_scripts.git_fixture(repo)
        upstream = self.address
        writes = []
        blocked = threading.Event()
        release = threading.Event()
        preflight = []

        class Outage(BaseHTTPRequestHandler):
            def log_message(self, *args):
                pass

            def do_GET(self):
                if writes and mode == "denied" and "/git/actions/" in self.path:
                    self.send_response(403)
                    self.end_headers()
                    return
                if mode == "commit" and self.path.endswith("/git-write-check"):
                    if (preflight and preflight.pop()) or (writes and not release.is_set()):
                        self.send_response(403)
                        self.end_headers()
                        return
                if writes and mode != "commit" and not (mode == "denied" and self.path.endswith("/git-write-check")):
                    self.close_connection = True
                    return
                if mode == "interrupt" and "/git/diff?" in self.path:
                    blocked.set()
                    release.wait(8)
                    self.close_connection = True
                    return
                size = int(self.headers.get("Content-Length", 0))
                headers = {k: v for k, v in self.headers.items() if k.lower() != "host"}
                with closing(HTTPConnection(*upstream, timeout=5)) as client:
                    client.request(self.command, self.path, self.rfile.read(size) if size else None, headers)
                    response = client.getresponse()
                    data = response.read()
                    if self.path.endswith("/git/actions"):
                        writes.append(self.headers["idempotency-key"])
                        if mode == "commit":
                            # Publication succeeded, then readback authorization failed.
                            self.send_response(403)
                            self.end_headers()
                            return
                        if mode in ("drop", "denied"):
                            self.close_connection = True
                            return
                    self.send_response(response.status)
                    self.end_headers()
                    self.wfile.write(data)

            do_PUT = do_POST = do_GET

        with HTTPServer(("127.0.0.1", 0), Outage) as fixture:
            loop = threading.Thread(target=fixture.serve_forever, kwargs=dict(poll_interval=0.02))
            loop.start()
            try:
                for mode in ("drop", "denied", "refresh", "commit", "interrupt"):
                    writes.clear()
                    self.env["YIWO_CLIENT_DIR"] = str(self.root / mode)
                    self.register("proxy", fixture.server_address, self.db)
                    (repo / "file").write_text(mode + "\n")
                    self.start()
                    self.choose()
                    self.expect("Enter project", b"p")
                    if mode == "commit":
                        # A previously staged file and a later edit to the same file.
                        parent = git("rev-parse", "HEAD")
                        self.expect("Enter select", b"\r")
                        self.expect("Enter send", b"c")
                        self.expect("g commit", b"\t/diff\r")
                        self.expect("Locked", b"g")
                        self.expect("Partial")
                        self.expect("Protected", b"j ")
                        self.expect("Full index selected", b"a")
                        self.expect("Enter keep message", b"e")
                        self.expect("Review worktree commit", b"Commit reviewed index\r")
                        self.expect("Local commit · Example / main", b"c")
                        self.expect("y confirm Git")
                        # Reject the grant check immediately before dispatch.
                        preflight.extend([True, False])
                        self.expect("Git write unavailable", b"y")
                        self.assertFalse(writes)
                        self.expect("Locked", b"g")
                        self.expect("Full index selected", b"a")
                        self.expect("y confirm Git", b"c")
                        self.expect("Git result unknown", b"y")
                        notice = self.expect("Esc return")
                        self.assertIn(writes[0].encode(), notice)
                        self.assertNotIn(b"Commit reviewed index", notice)
                        self.assertNotIn(b"Example", notice)
                        self.expect("Git result unknown", b"r")
                        release.set()
                        self.expect("Review worktree commit", b"cysr")
                        self.expect("Local commit " + git("rev-parse", "HEAD"))
                        self.assertEqual(len(writes), 1)
                        self.assertEqual(git("rev-parse", "HEAD^"), parent)
                        self.assertEqual(git("show", "HEAD:file"), "refresh")
                        self.assertEqual(git("diff", "--cached", "--name-only"), "")
                        self.assertEqual((repo / "file").read_text(), "commit\n")
                        self.stop(b"\x03")
                        release.clear()
                        continue
                    self.expect("Git controls", b"g")
                    if mode == "interrupt":
                        (repo / "second").write_bytes(b"second\n")
                        self.expect("Refreshed", b"f")
                        os.write(self.master, b" j s")
                        import select
                        end = time.monotonic() + 6
                        while not blocked.is_set():
                            self.assertLess(time.monotonic(), end)
                            if select.select([self.master], [], [], 0.02)[0]:
                                self.pending += os.read(self.master, 65536)
                                self.assertLess(len(self.pending), 8 * 1024 * 1024)
                                self.assertFalse(b"fixture-password" in self.pending or
                                                 b"\x1b]2;unsafe-title" in self.pending)
                        self.stop(b"\x03")
                        self.assertFalse(writes)
                        self.assertEqual(git("show", ":file"), "refresh")
                        continue
                    self.expect("y confirm Git", b" s" if mode == "drop" else b"j s")
                    screen = self.expect("Esc reconnect", b"y")
                    self.assertEqual(len(writes), 1)
                    self.assertIn(writes[0].encode(), screen)
                    self.assertIn(b"Git completed" if mode == "refresh" else b"Git result unknown", screen)
                    if mode == "denied":
                        self.assertIn(b"may have taken effect", screen)
                    self.assertNotIn(b"confirmDigest", screen)
                    self.assertEqual(git("show", ":file"), mode)
                    self.stop(b"\x03")
            finally:
                release.set()
                fixture.shutdown()
                loop.join(timeout=3)

    def test_session_git_checkout(self):
        import test_scripts

        self.run_mock = True
        self.native_profile_peer()
        (self.root / "login").write_text("chatgpt")
        self.service_settings["PATH"] += os.pathsep + str(Path(shutil.which("git")).parent)
        self.project()
        repo = self.root / "projects/demo"
        git = test_scripts.git_fixture(repo)
        (repo / "file").write_text("same change\n")
        (repo / "binary.dat").write_bytes(b"binary\0")
        self.start()
        self.choose()
        self.expect("Enter project", b"p")
        self.expect("Enter select", b"\r")
        self.expect("Enter send", b"c")
        self.expect("g commit", b"\t/diff\r")
        self.expect("Review worktree commit", b"g")
        self.expect("Cannot verify this file", b"j ")
        self.expect("y confirm Git", b"k s")
        self.expect("[x] Staged", b"y")
        self.assertEqual(git("diff", "--cached", "--name-only"), "file")
        self.expect("g commit", b"\x1b")
        # Another writer stages exactly the same bytes on a different branch.
        git("restore", "--staged", "--", "file")
        git("switch", "managed")
        git("add", "file")
        self.expect("[ ] Locked", b"g")
        self.expect("Protected", b"r ")
        self.assertEqual(git("show", ":file"), "same change")
        self.stop(b"\x03")

    def test_shared_terminal_git(self):
        import test_scripts

        self.env.pop("YIWO_EPHEMERAL", None)
        self.project()
        repo = self.root / "projects/demo"
        git = test_scripts.git_fixture(repo)
        (repo / "file").write_bytes(b"reviewed change\n")
        self.start()
        self.choose()
        self.expect("Enter project", b"p")
        self.expect("Git controls", b"g")

        def expire():
            with closing(sqlite3.connect(self.db)) as db, db:
                db.execute("UPDATE device_tokens SET issued_at=1,access_until=901")

        expire()
        self.expect("y confirm Git", b" s")
        self.expect("Git completed", b"y")
        self.assertEqual(git("diff", "--cached", "--name-only"), "file")
        self.expect("y confirm Git", b" u")
        expire()
        self.expect("Git refused", b"y")
        self.assertEqual(git("diff", "--cached", "--name-only"), "file")
        self.stop(b"\x03")

    def test_git_revocation(self):
        import test_projects
        import test_scripts

        project = self.project()
        repo = self.root / "projects/demo"
        git = test_scripts.git_fixture(repo)
        (repo / "file").write_bytes(b"private fixture\x1b]2;unsafe-title\x07\n")
        self.register("member", self.address, self.db, "member")
        test_projects.ProjectTests.membership(self, project, "member", "gitWrite", 1, "write")
        self.start()
        self.choose(b"j")
        self.expect("Enter project", b"p")
        self.expect("Git controls", b"g")
        self.assertIn(b"+private", self.expect("y confirm Git", b" s"))
        test_projects.ProjectTests.membership(self, project, "member", "view", 2, "revoke")
        self.expect("Git unavailable")
        self.assertNotIn(b"+private", self.expect("Enter choose"))
        self.assertFalse(git("diff", "--cached", "--name-only"))
        self.stop()

    def test_git_keys(self):
        import test_scripts
        import test_session_client

        project = self.project()
        repo = self.root / "projects/demo"
        git = test_scripts.git_fixture(repo)
        head = git("rev-parse", "HEAD")
        self.env.update(TZ="Asia/Singapore")
        self.start()
        self.choose()
        self.expect("Enter project", b"p")
        self.expect("Git controls", b"g")

        def preview(keys):
            seen = b""
            for _ in range(10):
                self.expect("Review Git", keys)
                page = self.expect("Esc cancel")
                seen += page
                if b"y confirm Git" in page:
                    self.assertNotIn(b"confirmDigest", seen)
                    self.assertNotIn(b"previewId", seen)
                    if b"worktreeCreate" not in seen and b"worktreeRemove" not in seen:
                        self.assertIn(b"expiresAt", seen)
                        self.assertIn(b"+08:00", seen)
                    return seen
                if b"n next page" in page:
                    keys = b"n"
                else:
                    keys = b""
            self.fail("preview did not finish")

        def apply(keys):
            preview(keys)
            self.expect("Git completed", b"y")

        apply(b"tmanaged " + head.encode() + b"\r")
        self.expect("managed managed")
        removal = preview(b"r")
        self.assertIn(b"retired-yiwo-", removal)
        self.assertIn(b"partial", removal)
        self.expect("Git completed", b"y")
        apply(b"btopic\r")
        apply(b"wtopic\r")
        self.assertEqual(git("branch", "--show-current"), "topic")
        (repo / "file").write_bytes(b"approved\n")
        self.expect("working M", b"f")
        self.expect("y confirm Git", b" sy")
        self.expect("y confirm Git", b"\x1b[200~y\x1b[201~")
        self.assertFalse(git("diff", "--cached", "--name-only"))
        self.expect("Git completed", b"y")
        apply(b" u")
        self.assertFalse(git("diff", "--cached", "--name-only"))
        apply(b" s")
        preview(b" cstale\r")
        (repo / "other").write_bytes(b"external\n")
        git("add", "other")
        self.expect("Git refused", b"y")
        self.assertEqual(git("rev-parse", "HEAD"), head)
        self.assertEqual(git("diff", "--cached", "--name-only"), "file\nother")
        (repo / "file").write_bytes(b"unapproved\n")
        self.expect("Refreshed", b"f")
        self.expect("Commit requires every staged", b" cpartial\r")
        seen = preview(b"j cfinal\r")
        self.assertIn(b"treeId", seen)
        self.assertIn(b"+approved", seen)
        self.assertIn(b"+external", seen)
        self.assertNotIn(b"unapproved", seen)
        self.expect("Git completed", b"y")
        self.expect(git("rev-parse", "HEAD"))
        self.assertEqual(git("show", "HEAD:file"), "approved")
        self.assertEqual(git("show", "HEAD:other"), "external")
        self.assertEqual(git("rev-list", "--count", "HEAD"), "2")
        self.expect("Enter project", b"\x1b")
        self.stop(b"\x03")

        # A separate scripted client sees the keyboard effects on this repository.
        server = self.request(self.address, "server", 200, self.admin)[0]["serverId"]
        test_session_client.CLI = CLI
        test_session_client.Device.connect_client(self, self.address, server, "admin")
        self.identity = server + "/admin@{}:{}".format(*self.address)
        status = test_scripts.ScriptTests.pipe(self, "review", dict(target=project["workspaceId"],
                                               query=dict(kind="status")), actor=self.admin)
        self.assertEqual(status["head"], git("rev-parse", "HEAD"))
        self.assertEqual(status["branch"], "topic")
        self.assertFalse(status["staged"])
        self.assertEqual(status["changes"][0]["path"], "file")
        draft = dict(projectId=project["id"], workspaceId=project["workspaceId"],
                     plan=dict(action="stage", revision=status["revision"], paths=["file"]))
        preview = test_scripts.ScriptTests.pipe(self, "git-preview", draft, actor=self.admin)
        confirmed = dict(draft, requestId=preview["requestId"], previewId=preview["previewId"], confirmDigest=preview["confirmDigest"])
        result = test_scripts.ScriptTests.pipe(self, "git-confirm", confirmed, actor=self.admin)
        self.assertEqual(result["state"], "completed")
        self.assertEqual(git("show", ":file"), "unapproved")
        self.assertEqual(git("show", "HEAD:file"), "approved")

    def test_history_keys(self):
        import test_projects

        project = self.project("--rpi-fixture", "histories")
        test_projects.ProjectTests.membership(self, project, "member", "view", 1, "grant")
        self.start()
        self.choose()
        self.expect("Enter project", b"p")
        self.expect("f fixtures", b"\r")
        self.assertIn(b"external", self.expect("Enter history", b"h"))
        preview = self.expect("y import", b"\r")
        self.assertIn(project["workspaceId"].encode(), preview)
        self.assertFalse(self.sessions())
        screen = self.expect("Esc home", b"y")
        self.assertIn(b"Imported reply", screen)
        self.assertIn(b"Read only", screen)
        self.assertNotIn(b"Ctrl-S", self.expect("Esc home", b"e"))
        sid = self.sessions()[0]["id"]
        self.expect("Session settings", b"a")
        self.expect("y confirm archive", b"a")
        self.assertIn(b"Archived", self.expect("Esc home", b"y"))
        self.expect("Session settings", b"a")
        self.expect("y confirm reopen", b"o")
        self.expect("Esc home", b"y")
        self.expect("Session settings", b"a")
        self.expect("y confirm resume", b"u")
        self.expect("Esc home", b"y")
        self.assertEqual(self.sessions()[0]["revision"], 4)
        self.expect("Session settings", b"a")
        self.expect("Project member ID", b"g")
        disclosure = self.expect("y confirm share", b"member\r")
        self.assertIn(b"Known attachment IDs allow reads before sending.", disclosure)
        self.assertIn(b"No upload, control or approval.", disclosure)
        self.expect("Esc home", b"y")
        path = "sessions/" + sid + "/members"
        self.assertEqual(self.request(self.address, path, 200, self.admin)[0]["items"][0]["userId"], "member")
        self.expect("Session settings", b"a")
        self.expect("y confirm revoke", b"x")
        self.expect("Esc home", b"y")
        self.assertFalse(self.request(self.address, path, 200, self.admin)[0]["items"])
        self.stop()

    def test_share_input_survives_refresh(self):
        self.project()
        self.start()
        self.choose()
        self.profiles()
        sid = self.create()
        self.expect("Session settings", b"a")
        self.expect("Project member ID  al", b"gal")
        self.expect("Enter review")
        path = f"sessions/{sid}"
        command = dict(version=1, kind="command", sessionId=sid, id="concurrent",
                       type="turn.start", expectedRevision=1,
                       payload={"content": [{"type": "text", "text": "synthetic"}]})
        self.request(self.address, path + "/commands", 202, self.admin, command)
        # Wait for a redraw after the other device submitted its message.
        self.expect("YIWO   /")
        self.expect("Project member ID  ali", b"i")
        self.expect("y confirm share", b"ce\r")
        current = self.request(self.address, path + "/snapshot", 200, self.admin)[0]
        self.assertEqual(current["revision"], 2)
        self.assertIsNotNone(current["activeTurn"])
        self.stop()

    def test_revocation_forgets_hidden_session_before_regrant(self):
        import test_projects

        project = self.project()
        self.register("member", self.address, self.db, "member")
        membership = test_projects.ProjectTests.membership
        membership(self, project, "member", "execute", 1, "allow")
        actor = test_projects.ProjectTests.login(self, self.address, "member")
        for key in ("first", "second"):
            self.request(self.address, "sessions", 201, {**actor, "Idempotency-Key": key},
                         dict(workspaceId=project["workspaceId"], profileId="mock", title=key))
        self.start()
        self.choose(b"j")
        self.expect("Enter reopen", b"l")
        self.expect("Esc home   q disconnect", b"\r")
        self.expect("Ctrl-S send", b"e")
        self.expect("> hidden", b"hidden")
        self.expect("Esc home   q disconnect", b"\x1b")
        self.expect("s switch", b"\x1b")
        self.expect("Enter reopen", b"l")
        self.expect("Enter reopen", b"j")
        self.expect("Esc home   q disconnect", b"\r")
        membership(self, project, "member", None, 2, "remove")
        self.expect("r refresh access")
        membership(self, project, "member", "execute", 3, "again")
        self.expect("Enter project", b"\r")
        self.expect("s switch", b"\x1b")
        self.expect("Enter reopen", b"l")
        self.expect("Esc home   q disconnect", b"\r")
        self.assertNotIn(b"hidden", self.expect("Ctrl-S send", b"e"))
        self.stop(b"\x03")

    def test_shared_view_revoked(self):
        import test_projects

        self.run_mock = True
        project = self.project()
        self.register("member", self.address, self.db, "member")
        test_projects.ProjectTests.membership(self, project, "member", "execute", 1, "allow")
        sid = self.request(self.address, "sessions", 201, {**self.admin, "Idempotency-Key": "new"},
                           dict(workspaceId=project["workspaceId"], profileId="mock"))[0]["id"]
        path = "sessions/" + sid + "/members/member"
        self.request(self.address, path, 200, {**self.admin, "Idempotency-Key": "show", "If-Match": '"1"'},
                     dict(scope="view", approve=False), method="PUT")
        command = dict(version=1, kind="command", sessionId=sid, id="read",
                       type="turn.start", expectedRevision=1,
                       payload={"content": [{"type": "text", "text": "shared message"}]})
        self.request(self.address, f"sessions/{sid}/commands", 202, self.admin, command)
        deadline = time.monotonic() + 8
        while self.request(self.address, f"sessions/{sid}/snapshot", 200, self.admin)[0]["activeTurn"]:
            self.assertLess(time.monotonic(), deadline)
            time.sleep(0.05)
        self.start()
        self.choose(b"j")
        self.assertIn(b"Shared view", self.expect("Enter reopen", b"l"))
        for key in (b"\r", b"e", b"a"):
            screen = self.expect("Esc home   q disconnect", key)
            self.assertIn(b"Read only", screen)
            self.assertNotIn(b"settings", screen)
        self.expect("Reading from ", b"\x1b[5~")
        self.expect("s switch", b"\x1b")
        self.expect("Enter reopen", b"l")
        self.expect("Reading from ", b"\r")
        self.request(self.address, path, 204, {**self.admin, "Idempotency-Key": "hide", "If-Match": '"2"'},
                     method="DELETE")
        restricted = self.expect("r refresh access")
        self.assertIn(b"Access changed", restricted)
        self.assertIn(b"Device online", restricted)
        self.assertNotIn(b"shared message", restricted)
        self.assertNotIn(sid.encode(), restricted)
        self.expect("Enter project", b"r")
        self.expect("s switch", b"\x1b")
        self.assertIn(b"No sessions", self.expect("Enter reopen", b"l"))
        self.stop()

    def test_edit_profile_with_keys(self):
        project = self.project()
        path = "projects/" + project["id"] + "/profiles"
        settings = dict(name="Example", executable="mock", model="deterministic", environment="alternate")
        self.request(self.address, path + "/mock-alt", 200, {**self.admin, "Idempotency-Key": "add"},
                     settings, method="PUT")
        self.start()
        self.choose()
        self.profiles()
        self.expect("m change default", b"j")
        self.assertIn(b"compact", self.expect("y save default", b"m"))
        self.assertIn(b"compact", self.expect("Enter profile", b"y"))
        self.expect("m change default", b"j")
        self.expect("y save default", b"m")
        self.request(self.address, path + "/mock-alt", 200,
                     {**self.admin, "If-Match": '"2"', "Idempotency-Key": "replace"},
                     dict(settings, name="Updated", model="compact"), method="PUT")
        self.assertIn(b"Check sessions and profiles", self.expect("Enter choose", b"y"))
        saved = self.request(self.address, path, 200, self.admin)[0]["items"][-1]
        self.assertEqual((saved["name"], saved["models"], saved["editRevision"]), ("Updated", ["compact"], 3))
        self.stop()

    def test_probe_and_override(self):
        self.run_mock = True
        project = self.project("--rpi-fixture", "missing-login")
        path = "projects/" + project["id"] + "/profiles"
        self.request(self.address, path + "/mock-alt", 200, {**self.admin, "Idempotency-Key": "add"},
                     dict(name="Alt", executable="mock", model="deterministic", environment="standard"),
                     method="PUT")
        self.start()
        self.choose()
        self.profiles()
        self.expect("Offline probe (admin)", b"d")
        self.expect("Sign in on the host")
        self.expect("Enter profile", b"\r")
        sid = self.create()
        self.expect("Only this turn: compact / high", b"mh")
        self.expect("Ctrl-S send", b"e")
        self.expect("Mock deep OK.", b"first\x13")
        self.expect("turn.completed")
        self.expect("Ctrl-S send", b"e")
        self.expect("Mock reply.", b"second\x13")
        self.expect("s switch", b"\x1b")
        self.profiles()
        self.expect("Enter profile", b"j")
        self.expect("Enter profile", b"j")
        self.assertIn(b"mock-alt", self.expect("y create private", b"\r"))
        self.expect("Esc home   q disconnect", b"y")
        self.assertEqual({s["profileId"] for s in self.sessions()}, {"mock", "mock-alt"})
        self.assertEqual(self.request(self.address, "sessions/" + sid + "/parameters", 200,
                                      self.admin, dict(overrides={}))[0]["model"], "deterministic")
        self.stop()

    def test_navigate_and_reopen(self):
        self.project("--rpi-fixture", "missing-model")
        self.start()
        self.choose()
        self.profiles()
        self.expect("Enter profile", b"j")
        self.assertIn(b"configureModelOnHost", self.expect("Enter profile", b"\r"))
        self.assertEqual(self.sessions(), [])
        self.expect("Enter profile", b"k")
        session = self.create()
        self.stop()
        self.assertEqual(self.address, self.restart())
        self.start()
        self.choose()
        self.assertIn(session.encode(), self.expect("Enter reopen", b"l"))
        self.assertIn(session.encode(), self.expect("Esc home   q disconnect", b"\r"))
        self.assertEqual([s["id"] for s in self.sessions()], [session])
        self.stop()

    def test_profile_environment_changed_before_confirmation(self):
        project = self.project()
        path = "projects/" + project["id"] + "/profiles/mock-a"
        settings = dict(name="First", executable="mock", model="deterministic", environment="standard")
        self.request(self.address, path, 200, {**self.admin, "Idempotency-Key": "first"}, settings, method="PUT")
        self.start()
        self.choose()
        self.profiles()
        self.expect("Enter profile", b"j")
        self.assertIn(b"mock-a", self.expect("y create private", b"\r"))
        self.request(self.address, path, 200, {**self.admin, "Idempotency-Key": "edit", "If-Match": '"1"'},
                     dict(settings, environment="alternate"), method="PUT")
        self.assertIn(b"Check sessions", self.expect("Enter choose", b"y"))
        self.assertEqual(self.sessions(), [])
        self.stop()

    def test_revoke_before_confirmation(self):
        import test_projects

        project = self.project()
        self.register("member", self.address, self.db, "member")
        test_projects.ProjectTests.membership(self, project, "member", "execute", 1, "grant")
        self.start()
        self.choose(b"j")
        self.profiles()
        self.expect("y create private", b"\r")
        test_projects.ProjectTests.membership(self, project, "member", None, 2, "revoke")
        self.assertIn(b"Check sessions", self.expect("Enter choose", b"y"))
        test_projects.ProjectTests.membership(self, project, "member", "execute", 3, "restore")
        self.choose(cached=True)
        self.assertIn(b"No sessions", self.expect("Enter reopen", b"l"))
        self.stop()

    def start_controls(self, mode):
        self.run_mock = True
        self.project("--mock-runtime", mode)
        self.start()
        self.choose()
        self.profiles()
        sid = self.create()
        self.expect("Ctrl-S send", b"e")
        self.expect("turn.start accepted", b"begin\x13")
        return sid

    def test_review_workspace(self):
        import fcntl
        import struct
        import termios

        self.project()
        repo = self.root / "projects/demo"
        env = {k: v for k, v in os.environ.items() if not k.startswith("GIT_")}
        env.update(GIT_CONFIG_NOSYSTEM="1", GIT_CONFIG_GLOBAL=os.devnull)

        def git(*args):
            subprocess.run(["git", *args], cwd=repo, env=env, capture_output=True, check=True, timeout=6)

        git("init", "-q", "--initial-branch=main", "--template=")
        path = repo / "large.rs"
        path.write_bytes(b"original\n")
        git("add", ".")
        git("-c", "user.name=Fixture", "-c", "user.email=test@example.invalid", "commit", "-qm", "base")
        path.write_bytes(b"fn marker() {}\n\x1b]2;unsafe-title\x07\n" + b"fn example() {}\n" * 4000)
        self.env.pop("NO_COLOR", None)
        (repo / "sample.bin").write_bytes(bytes(100000))
        self.start()
        self.choose()
        self.expect("Enter project", b"p")
        self.expect("Workspace files", b"v")
        self.expect("large.rs")
        self.expect("fn marker", b"j\r")
        self.expect("Selected 1", b"v")
        self.expect("Selected 2", b"j")
        fcntl.ioctl(self.slave, termios.TIOCSWINSZ, struct.pack("HHHH", 10, 36, 0, 0))
        self.expect("Selected 2", b"\x0c")
        self.expect("byte 16384", b"n")
        self.expect("Workspace files", b"0")
        self.expect("Binary", b"jj\r")
        self.expect("Search", b"/")
        self.expect("large.rs", b"marker\r")
        self.expect("marker() {}", b"\r")
        self.expect("Git changes", b"g")
        self.expect("worktree")
        self.expect("Diff  worktree", b"\r")
        screen = self.expect("+fn marker", b"\x1b[6~")
        self.assertIn(b"\x1b[38;5;10m", screen)
        self.stop(b"\x03")

    def test_review_revocation(self):
        import test_projects

        project = self.project()
        repo = self.root / "projects/demo"
        (repo / "sample").write_bytes(b"authorized fixture")
        self.register("member", self.address, self.db, "member")
        test_projects.ProjectTests.membership(self, project, "member", "view", 1, "read")
        self.start()
        self.choose(b"j")
        self.expect("Enter project", b"p")
        self.expect("Workspace files", b"v")
        (repo / "sample").unlink()
        (self.root / "outside").write_bytes(b"hidden fixture")
        (repo / "sample").symlink_to(self.root / "outside")
        self.assertNotIn(b"hidden fixture", self.expect("Unavailable or changed", b"\r"))
        (repo / "sample").unlink()
        (repo / "sample").write_bytes(b"authorized fixture")
        self.expect("authorized fixture", b"\r")
        test_projects.ProjectTests.membership(self, project, "member", None, 2, "revoke")
        self.expect("File review unavailable")
        self.assertNotIn(b"authorized fixture", self.expect("Enter choose"))
        self.stop()

    def test_review_evidence(self):
        sid = self.start_controls("changes")
        deadline = time.monotonic() + 5
        while not self.request(self.address, f"sessions/{sid}/changes", 200, self.admin)[0]["items"]:
            self.assertLess(time.monotonic(), deadline)
            time.sleep(.05)
        self.expect("Workspace files", b"v")
        self.expect("Change evidence", b"c")
        screen = self.expect("c evidence")
        for marker in [b"toolReported", b"external", b"unknown", b"mixed.txt", b"fixture"]:
            self.assertIn(marker, screen)
        self.expect("Esc home   q disconnect", b"\x1b")
        self.stop()

    def test_review_unknown(self):
        sid = self.start_controls("interactive")
        self.expect("waiting_approval")
        path = f"sessions/{sid}"
        snapshot = self.request(self.address, path + "/snapshot", 200, self.admin)[0]
        entry = self.request(self.address, path + "/commands", 202, self.admin,
                             dict(kind="command", version=1, id="queued", sessionId=sid, type="queue.add",
                                  expectedRevision=snapshot["revision"],
                                  payload=dict(bindingId=snapshot["binding"]["bindingId"],
                                               content=[dict(type="text", text="pending")])))[0]["entryId"]
        self.stop()
        self.assertEqual(self.address, self.restart())
        with closing(sqlite3.connect(self.db)) as db:
            attempt, = db.execute("SELECT attempt_id FROM dispatch_attempts").fetchone()
            revision, = db.execute("SELECT revision FROM sessions").fetchone()
        self.start()
        self.choose()
        self.assertIn(sid.encode(), self.expect("Enter reopen", b"l"))
        self.expect("Esc home   q disconnect", b"\r")
        self.expect("r review unknown", b"w")
        screen = self.expect("Enter close tracking", b"r")
        for marker in [sid, attempt, f"revision {revision}", "turn.start", "dispatch.unknown",
                       "may have run", "No retry"]:
            self.assertIn(marker.encode(), screen)
        self.expect("Workspace files", b"v")
        self.expect("Change evidence", b"c")
        self.expect("Enter close tracking", b"\x1b")
        self.expect("ID mismatch", b"y\r")
        self.expect("ID mismatch", b"0"*32 + b"\r")
        self.expect("ID mismatch", attempt.encode() + b"0\r")
        self.expect("ID mismatch", attempt.encode() + b"A\r")
        self.expect("ID mismatch", b"Z" + attempt.encode() + b"\r")
        with closing(sqlite3.connect(self.db)) as db:
            self.assertEqual(db.execute("SELECT count(*) FROM dispatch_resolutions").fetchone(), (0,))
        self.expect("> " + attempt, attempt.encode())
        self.request(self.address, path + "/commands", 202, self.admin,
                     dict(kind="command", version=1, id="cancel", sessionId=sid, type="queue.cancel",
                          expectedRevision=revision, payload=dict(entryId=entry)))
        self.expect("Request changed. Nothing sent.")
        self.expect("Request changed. Nothing sent.", b"\r")
        self.expect("r review unknown", b"\x1b")
        with closing(sqlite3.connect(self.db)) as db:
            self.assertEqual(db.execute("SELECT count(*) FROM dispatch_resolutions").fetchone(), (0,))
        self.expect("Enter close tracking", b"r")
        self.expect("Tracking closed. Original outcome unknown.", attempt.encode() + b"\r")
        self.expect("Esc home   q disconnect", b"\x1b")
        self.stop()
        with closing(sqlite3.connect(self.db)) as db:
            self.assertEqual(db.execute("SELECT attempt_id, risk_confirmed FROM dispatch_resolutions").fetchall(),
                             [(attempt, 1)])
            self.assertEqual(db.execute("SELECT count(*) FROM dispatch_attempts").fetchone(), (1,))

    def test_switch_pending_sessions(self):
        first = self.start_controls("interactive")
        self.expect("waiting_approval")

        def snapshot(sid):
            return self.request(self.address, f"sessions/{sid}/snapshot", 200, self.admin)[0]

        def save(sid, draft):
            self.expect("Ctrl-S send", b"e")
            self.expect("> " + draft, draft.encode())
            self.expect("Esc home   q disconnect", b"\x1b")
            item = snapshot(sid)["recentItems"][-1]["itemId"]
            self.expect("Reading from " + item, b"\x1b[5~")
            self.expect("s switch", b"\x1b")
            return item

        first_item = save(first, "draft-one")
        self.profiles()
        self.expect("y create private", b"\r")
        self.expect("Esc home   q disconnect", b"y")
        second, = [s["id"] for s in self.sessions() if s["id"] != first]
        self.expect("Ctrl-S send", b"e")
        self.expect("turn.start accepted", b"other\x13")
        self.expect("waiting_approval")
        second_item = save(second, "draft-two")

        def reopen(sid, other, item, draft):
            frame = self.expect("Enter reopen", b"l")
            if frame.index(sid.encode()) > frame.index(other.encode()):
                self.expect("Enter reopen", b"j")
            self.expect("Reading from " + item, b"\r")
            self.expect("> " + draft, b"e")
            self.expect("Esc home   q disconnect", b"\x1b")
            self.expect("Work controls", b"w")

        reopen(first, second, first_item, "draft-one")
        self.expect("y confirm approval.respond", b"a")
        state = snapshot(first)
        self.request(self.address, f"sessions/{first}/commands", 202, self.admin,
                     dict(kind="command", version=1, id="elsewhere", sessionId=first,
                          expectedRevision=state["revision"], type="approval.respond",
                          payload=dict(approvalId=state["approvals"][0]["approvalId"], decision="deny")))
        self.expect("Request changed. Nothing sent.")
        self.expect("Request changed. Nothing sent.", b"y")
        self.expect("Esc back to timeline", b"\x1b")
        self.expect("Esc home   q disconnect", b"\x1b")
        self.expect("s switch", b"\x1b")
        reopen(second, first, second_item, "draft-two")
        self.expect("Deny and interrupt", b"d")
        self.expect("approval.respond verified", b"y")
        with closing(sqlite3.connect(self.db)) as db:
            self.assertEqual(db.execute("SELECT count(*) FROM commands WHERE operation='approval.respond'").fetchone(), (2,))
        self.expect("Esc home   q disconnect", b"\x1b")
        self.stop()

    def restored(self, keys=b"q", status=0):
        import termios

        if not status:
            self.stop(keys)
        else:
            self.expect("\x1b[?1049l", keys)
            self.assertEqual(self.client.wait(timeout=6), status)
            self.assertEqual(self.original, termios.tcgetattr(self.slave))
        self.assertEqual(self.modes, {b"1049": (b"h", b"l"), b"25": (b"l", b"h"), b"2004": (b"h", b"l")})

    def test_m4_keyboard_render_failure(self):
        import shutil

        tracer = shutil.which("strace")
        if not sys.platform.startswith("linux") or not tracer:
            self.skipTest("requires Linux strace fault injection")
        # No login or fixture data. Fail one frame write after alternate-screen
        # entry, leaving the output usable for the actual cleanup sequence.
        trace = self.root / "writes"
        self.start("\x1b[?1049h", args=("connect",), wrapper=[tracer, "-s", "0", "-o", str(trace), "-e", "trace=write",
                                        "-e", "inject=write:error=EIO:when=2"])
        self.restored(b"", status=5)
        writes = [line for line in trace.read_text().splitlines() if line.startswith("write(")]
        self.assertTrue(writes[0].startswith("write(1,"))
        self.assertTrue(writes[1].startswith("write(1,") and "EIO" in writes[1] and "INJECTED" in writes[1])
        self.assertEqual(sum("INJECTED" in line for line in writes), 1)

    def test_m4_keyboard_interrupt(self):
        import signal

        self.administration_fixture()
        self.start()
        self.choose()
        self.expect("d devices", b"u")
        self.client.send_signal(signal.SIGINT)
        self.restored(b"")

    def test_m4_keyboard_journey(self):
        import fcntl
        import struct
        import termios
        import test_scripts
        import test_administration

        self.run_mock = True
        self.account_ids = test_administration.AdministrationTests.account_ids
        project = self.project("--mock-runtime", "interactive")
        repo = self.root / "projects/demo"
        git = test_scripts.git_fixture(repo)
        original = git("rev-parse", "HEAD")
        changed = "journey-marker 中文\n" + "wide line 示例\n" * 240
        (repo / "file").write_bytes(changed.encode())
        self.register("viewer", self.address, self.db, "peer")
        self.env.update(NO_COLOR="1", YIWO_LOCALE="en")

        def read(path):
            return self.request(self.address, path, 200, self.admin)[0]

        def resize(rows, cols):
            fcntl.ioctl(self.slave, termios.TIOCSWINSZ, struct.pack("HHHH", rows, cols, 0, 0))
            self.expect(f"\x1b[{rows};2H\x1b[7m")

        def confirm(result):
            # Model a fresh keystroke after the preview. The client deliberately
            # ignores confirmations queued while it is still drawing the frame.
            time.sleep(.05)
            self.expect(result, b"y")

        def preview(keys):
            seen = b""
            for _ in range(20):
                self.expect("Review Git", keys)
                page = self.expect("Esc cancel")
                seen += page
                if b"y confirm Git" in page:
                    return seen
                keys = b"n" if b"n next page" in page else b""
            self.fail("missing final Git preview page")

        self.start()
        self.choose()
        self.assertFalse(termios.tcgetattr(self.slave)[3] & (termios.ECHO | termios.ICANON))
        self.profiles()
        sid = self.create()
        self.expect("Ctrl-S send", b"e")
        text = "中文e\u0301\n宽字符\x1b]2;unsafe-title\x07最后"
        keys = b"\x1b[200~" + text.encode() + b"\x1b[201~"
        self.assertNotRegex(self.expect("最后", keys), rb"\x1b\[(?:38|48);")
        self.assertEqual(read(f"sessions/{sid}/snapshot")["throughSeq"], 0)
        self.expect("turn.start accepted", b"\x13")
        self.expect("waiting_approval")
        self.expect("s switch", b"\x1b")
        alerts = read("notifications")["items"]
        row = next(i for i, item in enumerate(alerts) if item["kind"] == "approval")
        self.expect("Enter open", b"n")
        for _ in range(row):
            self.expect("Enter open", b"j")
        self.assertIn(sid.encode(), self.expect("Esc home   q disconnect", b"\r"))
        self.expect("Work controls", b"w")
        self.expect("Requested input", b"p")
        self.expect("y confirm input.respond", b"reply\r")
        confirm("input.respond verified")
        self.expect("Allow fixture tool once", b"a")
        confirm("approval.respond verified")
        self.expect("Esc home   q disconnect", b"\x1b")
        self.expect("turn.completed")
        self.expect("s switch", b"\x1b")
        self.expect("Enter project", b"p")
        self.expect("Workspace files", b"v")
        self.expect("Search", b"/")
        self.expect("Search results", b"journey-marker\r")
        self.expect("file  byte 0")
        self.expect(f"Text  byte 0/{len(changed.encode())}", b"\r")
        self.expect("journey-marker 中文")
        resize(10, 36)
        self.expect("Git changes", b"g")
        self.expect("Diff  worktree", b"\r")
        self.expect("+journey-marker", b"\x1b[6~")
        resize(32, 114)
        self.expect("Enter project", b"\x1b")
        self.expect("Git controls", b"g")
        preview(b" s")
        self.expect("Git controls", b"\x1b")
        self.assertFalse(git("diff", "--cached", "--name-only"))
        for action, expected in [(b"s", "file"), (b" u", ""), (b" s", "file")]:
            preview(action)
            confirm("Git completed")
            self.assertEqual(git("diff", "--cached", "--name-only"), expected)
        seen = preview(b" ckeyboard journey\r")
        self.assertTrue(b"treeId" in seen and b"n next page" in seen)
        self.assertTrue(b"+journey-marker" in re.sub(rb"\x1b\[\d+;\d+H", b"", seen))
        self.assertEqual(git("rev-parse", "HEAD"), original)
        confirm("Git completed")
        self.expect(git("rev-parse", "HEAD"))
        self.assertEqual(git("rev-parse", "HEAD^"), original)
        self.assertTrue(git("show", "HEAD:file", raw=True) == changed.encode())
        self.expect("Enter project", b"\x1b")
        self.expect("s switch", b"\x1b")
        self.expect("Enter review", b"o")
        self.expect("Proposed 2", b"2")
        self.expect("y save policy", b"\r")
        confirm("Current password: ")
        self.expect("Policy saved", b"fixture-password\r")
        self.expect("s switch", b"\x1b")
        self.assertIn(b"Effective 2", self.expect("Enter review", b"o"))
        self.assertEqual(read("settings")["revision"], 2)
        self.expect("s switch", b"\x1b")
        self.expect("d devices", b"u")
        self.expect("x revoke", b"d")
        self.expect("s switch", b"\x1b")
        self.expect("Enter project", b"p")
        self.expect("g grant", b"m")
        self.expect("1 view", b"g")
        self.expect(self.account_ids["peer"], b"jj")
        self.expect("y confirm change", b"1")
        confirm("Change saved")
        path = f"projects/{project['id']}/members"
        self.assertEqual(read(path)["items"], [dict(userId=self.account_ids["peer"], scope="view")])
        self.expect("s switch", b"\x1b")
        self.expect("Enter choose", b"s")
        self.choose(b"j")
        self.expect("Enter project", b"p")
        self.expect("Workspace files", b"v")
        self.expect("Enter project", b"\x1b")
        self.expect("s switch", b"\x1b")
        self.expect("Administration unavailable", b"i")
        self.expect("Enter choose")
        self.choose(b"k", cached=True)
        self.expect("Enter project", b"p")
        self.expect("g grant", b"m")
        self.expect("y confirm change", b"x")
        confirm("Change saved")
        self.assertFalse(read(path)["items"])
        self.expect("s switch", b"\x1b")
        self.assertIn(b"decision", self.expect("j/k move", b"i"))
        self.expect("s switch", b"\x1b")
        self.expect("Enter choose", b"s")
        self.choose(b"j", cached=True)
        empty = self.expect("Enter project", b"p")
        self.assertIn(b"No projects", empty)
        self.assertNotIn(project["id"].encode(), empty)
        self.expect("s switch", b"\x1b")
        self.restored()
        with closing(sqlite3.connect(self.db)) as db:
            self.assertEqual(db.execute("SELECT count(*) FROM commands WHERE operation='approval.respond'").fetchone(), (1,))

    def test_m3_keyboard_journey(self):
        import fcntl
        import struct
        import termios

        timeline = "Esc home   q disconnect"

        def widen():
            fcntl.ioctl(self.slave, termios.TIOCSWINSZ, struct.pack("HHHH", 64, 260, 0, 0))
            self.expect("\x1b[64;2H\x1b[7m")

        def snapshot(sid):
            return self.request(self.address, f"sessions/{sid}/snapshot", 200, self.admin)[0]

        def send(message):
            self.expect("Ctrl-S send", b"e")
            self.expect("turn.start accepted", message + b"\x13")
            self.expect("waiting_approval")

        first = self.handoff_target("--mock-runtime", "interactive")
        widen()
        local = self.root / "sample.txt"
        local.write_bytes(b"fixture-only")
        self.expect("Files and native commands", b"f")
        self.expect("Local path", b"l")
        self.expect("Local file", str(local).encode() + b"\r")
        review = self.expect("y upload and verify", b"v")
        self.assertTrue(first.encode() in review and local.name.encode() in review, "Wrong attachment preview")
        self.expect("Files verified", b"y")
        self.expect(timeline, b"\x1b")
        send(b"begin")
        self.expect("Work controls", b"w")
        self.expect("Requested input", b"p")
        self.expect("y confirm input.respond", b"reply\r")
        self.expect("input.respond verified", b"y")
        self.expect("Allow fixture tool once", b"a")
        self.expect("approval.respond verified", b"y")
        self.expect(timeline, b"\x1b")
        self.expect("turn.completed")
        self.expect("84 tokens", b"u")
        self.expect("Esc back")
        self.expect(timeline, b"\x1b")
        old = snapshot(first)

        def usage():
            path = f"sessions/{first}/events?epoch={old['epoch']}&afterSeq=0&limit=100"
            page = self.request(self.address, path, 200, {**self.admin, "Yiwo-Display-Kinds": "metric"})[0]
            completed, = [e["payload"]["usage"] for e in page["items"] if e["type"] == "turn.completed"]
            return completed

        prior = usage()
        self.assertTrue(prior["bindingId"] == old["binding"]["bindingId"])
        self.assertTrue(any(i["key"] == "usage.output" and i["scope"] == "turn" and i["value"] == 84
                            for i in prior["items"]))
        self.expect("Mode  Summary", b"b")
        self.expect("Target profile", b"p")
        self.expect("Target  mock-alt", b"mock-alt\r")
        transfer = self.expect("y confirm switch", b"v")
        self.assertTrue(b"Mock / mock-alt@" in transfer and b"Exact transfer" in transfer)
        self.assertFalse(any(v in transfer for v in (local.name.encode(), local.read_bytes(), b"Private turn note")))
        self.expect("Transfer received", b"y")
        self.expect(timeline)

        def prepare(sid, draft):
            send(b"next")
            self.expect("Work controls", b"w")
            for n in range(2):
                self.expect("Queue text", b"n")
                self.expect("y confirm queue.add", f"queued-{n}\r".encode())
                self.expect("queue.add verified", b"y")
            self.expect("> 2   ")
            if sid != first:
                self.expect("> 1   ", b"k")
            self.expect("Replacement text", b"e")
            review = self.expect("y confirm queue.update", b"changed\r")
            selected = snapshot(sid)["queue"][1 if sid == first else 0]
            self.assertTrue(selected["entryId"].encode() in review, "Wrong replacement target")
            self.expect("queue.update verified", b"y")
            self.expect(timeline, b"\x1b")
            self.expect("Ctrl-S send", b"e")
            self.expect("> " + draft, draft.encode())
            self.expect(timeline, b"\x1b")
            state = snapshot(sid)
            self.assertEqual(len(state["queue"]), 2)
            self.assertTrue(state["activeTurn"]["state"] == "waiting_approval")
            self.expect("Reading from " + state["recentItems"][-1]["itemId"], b"\x1b[5~")
            self.expect("s switch", b"\x1b")
            return state

        a = prepare(first, "draft-a")
        self.assertTrue(a["binding"]["profileId"] == "mock-alt" and a["binding"] != old["binding"])
        self.assertTrue(a["handoff"] is None)
        self.profiles()
        self.expect("y create private", b"\r")
        self.expect(timeline, b"y")
        second, = [s["id"] for s in self.sessions() if s["id"] != first]
        b = prepare(second, "draft-b")

        def reopen(sid, other, state, draft=None):
            menu = self.expect("Enter reopen", b"l")
            if menu.index(sid.encode()) > menu.index(other.encode()):
                self.expect("Enter reopen", b"j")
            screen = self.expect(timeline, b"\r")
            self.assertTrue(sid.encode() in screen and state["activeTurn"]["turnId"].encode() in screen)
            if draft:
                self.assertTrue(("Reading from " + state["recentItems"][-1]["itemId"]).encode() in screen)
                edit = self.expect("Ctrl-S send", b"e")
                self.assertTrue(("> " + draft).encode() in edit and edit.count(b"draft-") == 1)
                self.expect(timeline, b"\x1b")
            elif sid == first:
                self.assertTrue(b"mock-alt" in screen and b"output turn 84 tokens" in screen
                                and prior["bindingId"].encode() in screen, "Lost handoff or usage")
            self.expect("Work controls", b"w")
            work = self.expect("Esc back to timeline")
            for item in (state["approvals"][0]["approvalId"], state["inputs"][0]["inputId"]):
                self.assertTrue(item.encode() in work, "Wrong pending request")
            focus = 2 if draft and sid == first else 1
            for index, row in enumerate(state["queue"], 1):
                mark = ">" if index == focus else " "
                self.assertTrue(f"{mark} {index}   {row['entryId']}   queued".encode() in work, "Wrong queue focus")
            self.expect(timeline, b"\x1b")
            self.expect("s switch", b"\x1b")

        reopen(first, second, a, "draft-a")
        reopen(second, first, b, "draft-b")
        self.stop()

        def unchanged():
            self.assertTrue(snapshot(first) == a and snapshot(second) == b, "Pending sessions changed")
            self.assertTrue(usage() == prior, "Historical usage changed")
            with closing(sqlite3.connect(self.db)) as db:
                for table, count in (("attachments", 1), ("handoff_outcomes", 1), ("dispatch_attempts", 3)):
                    self.assertEqual(db.execute(f"SELECT count(*) FROM {table}").fetchone(), (count,))
                self.assertEqual(dict(db.execute("SELECT operation,count(*) FROM commands GROUP BY operation")),
                                 {"turn.start": 3, "handoff.confirm": 1, "queue.add": 4, "queue.update": 2,
                                  "approval.respond": 1, "input.respond": 1})

        unchanged()
        self.start()
        self.choose()
        widen()
        reopen(first, second, a)
        reopen(second, first, b)
        self.stop()
        unchanged()

    def test_shared_approval_resize_and_revocation(self):
        import fcntl
        import struct
        import termios
        import test_projects

        self.run_mock = True
        project = self.project("--mock-runtime", "interactive")
        self.register("member", self.address, self.db, "member")
        test_projects.ProjectTests.membership(self, project, "member", "execute", 1, "allow")
        sid = self.request(self.address, "sessions", 201, {**self.admin, "Idempotency-Key": "new"},
                           dict(workspaceId=project["workspaceId"], profileId="mock"))[0]["id"]
        path = "sessions/" + sid
        def grant(revision, approve):
            self.request(self.address, path + "/members/member", 200,
                         {**self.admin, "Idempotency-Key": f"grant-{revision}", "If-Match": f'"{revision}"'},
                         dict(scope="control", approve=approve), method="PUT")

        grant(1, True)
        self.request(self.address, path + "/commands", 202, self.admin,
                     dict(kind="command", version=1, id="begin", sessionId=sid, expectedRevision=1,
                          type="turn.start", payload=dict(content=[dict(type="text", text="begin")])))
        self.start()
        self.choose(b"j")
        self.expect("Enter reopen", b"l")
        self.expect("waiting_approval", b"\r")
        self.expect("Work controls", b"w")
        self.expect("y confirm approval.respond", b"a")
        fcntl.ioctl(self.slave, termios.TIOCSWINSZ, struct.pack("HHHH", 10, 34, 0, 0))
        self.expect("Enlarge terminal")
        self.expect("Enlarge terminal", b"y")
        fcntl.ioctl(self.slave, termios.TIOCSWINSZ, struct.pack("HHHH", 32, 114, 0, 0))
        self.expect("y confirm approval.respond")
        grant(2, False)
        self.expect("Request changed. Nothing sent.")
        self.expect("Esc back to timeline", b"\x1b")
        self.expect("Action unavailable", b"d")
        self.expect("Requested input", b"p")
        self.expect("y confirm input.respond", b"reply\r")
        self.expect("input.respond verified", b"y")
        self.expect("Esc home   q disconnect", b"\x1b")
        with closing(sqlite3.connect(self.db)) as db:
            self.assertEqual(db.execute("SELECT count(*) FROM commands WHERE operation='approval.respond'").fetchone(), (0,))
        self.stop()


    def test_decision_source_hidden_on_downgrade(self):
        import test_projects

        self.run_mock = True
        project = self.project("--mock-runtime", "interactive")
        self.register("member", self.address, self.db, "member")
        test_projects.ProjectTests.membership(self, project, "member", "execute", 1, "allow")
        sid = self.request(self.address, "sessions", 201, {**self.admin, "Idempotency-Key": "new"},
                           dict(workspaceId=project["workspaceId"], profileId="mock"))[0]["id"]
        path = f"sessions/{sid}"
        self.request(self.address, path + "/members/member", 200,
                     {**self.admin, "If-Match": '"1"', "Idempotency-Key": "grant"},
                     dict(scope="control", approve=True), method="PUT")
        self.request(self.address, path + "/commands", 202, self.admin,
                     dict(kind="command", version=1, id="begin", sessionId=sid, expectedRevision=1,
                          type="turn.start", payload=dict(content=[dict(type="text", text="begin")])))
        self.start()
        self.choose(b"j")
        self.expect("Enter reopen", b"l")
        self.expect("waiting_approval", b"\r")
        self.expect("Work controls", b"w")
        self.expect("y confirm approval.respond", b"d")
        self.expect("approval.respond verified", b"y")
        self.expect("turn.interrupted", b"\x1b")
        self.expect("Esc home   q disconnect")
        before = self.expect("Reconnected", b"r")
        self.assertIn(b"approval.resolved", before)
        self.assertNotIn(b"mock@1", before)
        self.expect("Esc home   q disconnect")
        self.request(self.address, path + "/members/member", 200,
                     {**self.admin, "If-Match": '"2"', "Idempotency-Key": "downgrade"},
                     dict(scope="control", approve=False), method="PUT")
        after = self.expect("Esc home   q disconnect")
        self.assertIn(b"turn.interrupted", after)
        self.assertNotIn(b"approval.resolved", after)
        self.stop()


    def test_receipt_survives_refresh_failure(self):
        for conflict in (False, True):
            with self.subTest(conflict=conflict):
                self.refresh_failure(conflict)

        self.refresh_failure(True, send=True)

    def refresh_failure(self, conflict, send=False):
        from http.server import BaseHTTPRequestHandler, HTTPServer
        import json
        import threading

        server, sid = "a" * 32, "b" * 32
        posts, reads = [], []
        restored = threading.Event()
        snap = dict(serverId=server, sessionId=sid, epoch="e_1", throughSeq=0, revision=1,
                    state="active", activeTurn=None, handoff=None, openItems=[], recentItems=[],
                    approvals=[], inputs=[], queue=[], dispatches=[],
                    binding=dict(bindingId="c" * 32, profileId="mock", profileRevision=1))

        class Fixture(BaseHTTPRequestHandler):
            def log_message(self, *args):
                pass

            def reply(self, status, obj=None):
                body = json.dumps(obj).encode() if obj else b""
                self.send_response(status)
                self.send_header("Content-Length", str(len(body)))
                self.end_headers()
                self.wfile.write(body)

            def do_POST(self):
                body = json.loads(self.rfile.read(int(self.headers["Content-Length"])))
                if self.path.endswith("/auth/login"):
                    expiry = "2030-01-01T00:00:00Z"
                    return self.reply(200, dict(state="authenticated", clientKind="cli", deviceId="device",
                                                accessToken="token", refreshToken="refresh", accessExpiresAt=expiry,
                                                refreshExpiresAt=expiry))
                if send and self.path.endswith("/commands") and body["type"] == "turn.start":
                    posts.append(dict(requestId=body["id"]))
                    return self.reply(409)
                if self.path.endswith("/commands") and body["type"] == "queue.add":
                    posts.append(dict(version=1, kind="ack", status="accepted", requestId=body["id"],
                                      revision=2, entryId="d" * 32))
                    return self.reply(409) if conflict else self.reply(202, posts[-1])
                self.reply(400)

            def do_GET(self):
                if self.path.endswith("/auth/target"):
                    return self.reply(204)
                if self.path.endswith("/server"):
                    return self.reply(200, dict(serverId=server, epoch="e_1"))
                if self.path.endswith("/sessions?limit=100"):
                    return self.reply(200, dict(items=[dict(id=sid, workspaceId="e"*32, title="Review",
                                                            revision=1, lastSeq=0, state="active",
                                                            profileId="mock", profileRevision=1, model="model-a")]))
                if restored.is_set() and self.path.endswith("/snapshot"):
                    return self.reply(200, snap)
                if self.path.endswith("/snapshot"):
                    return self.reply(503) if reads or (conflict and posts) else self.reply(200, snap)
                if posts and self.path.endswith("/commands/" + posts[-1]["requestId"]):
                    reads.append(1)
                    return self.reply(200, dict(ack=posts[-1], operation="queue.add", state="queued"))
                self.reply(400)

        with HTTPServer(("127.0.0.1", 0), Fixture) as fixture:
            loop = threading.Thread(target=fixture.serve_forever, kwargs=dict(poll_interval=0.02))
            loop.start()
            try:
                self.env["YIWO_CLIENT_DIR"] = str(self.root / f"loss-{conflict}-{send}")
                subprocess.run([CLI, "connection", "add", "test", "http://%s:%s" % fixture.server_address,
                                server, "admin"], env=self.env, check=True, capture_output=True, timeout=5)
                self.start()
                self.choose()
                self.expect("Enter reopen", b"l")
                self.expect("w work controls", b"\r")
                if send:
                    self.expect("Ctrl-S send", b"e")
                    self.expect("> local-only", b"local-only")
                    notice = self.expect("Enter choose", b"\x13")
                else:
                    self.expect("Work controls", b"w")
                    self.expect("Queue text", b"n")
                    self.expect("y confirm queue.add", b"pending\r")
                    notice = self.expect("Enter choose", b"y")
                if send:
                    restored.set()
                    self.choose(cached=True)
                    self.expect("Enter reopen", b"l")
                    self.expect("w work controls", b"\r")
                    self.expect("> local-only", b"e")
                    self.expect("w work controls", b"\x1b")
                    self.expect("s switch", b"\x1b")
                    snap["binding"]["bindingId"] = "f" * 32
                    self.expect("Enter reopen", b"l")
                    self.expect("w work controls", b"\r")
                    self.assertNotIn(b"local-only", self.expect("Ctrl-S send", b"e"))
                    self.expect("w work controls", b"\x1b")
                self.stop()
                self.assertEqual((len(posts), len(reads)), (1, 0 if conflict else 1))
                self.assertIn(posts[0]["requestId"].encode(), notice)
                if not send:
                    self.assertIn(b"Conflict" if conflict else b"queue.add verified   queued", notice)
            finally:
                fixture.shutdown()
                loop.join(timeout=3)

    def test_input_rejects_special_files(self):
        self.project()
        link = self.root / "qlink"
        link.symlink_to(self.db)
        fifo = self.root / "qpipe"
        os.mkfifo(fifo)
        self.start()
        self.choose()
        self.profiles()
        self.create()
        self.expect("Files and native commands", b"f")
        self.expect("Local path", b"l")
        self.expect("Invalid path or paste", b"\x1b[200~path\nfile\x1b[201~")
        self.expect("Esc discard selection", b"\x1b")
        for path in (link, fifo):
            self.expect("Local path", b"l")
            self.expect("Esc discard selection", str(path).encode() + b"\r")
            self.expect("Invalid file", b"v")
        self.expect("Esc home", b"\x1b")
        self.stop()

    def test_input_files_and_native_status(self):
        import fcntl
        import struct
        import termios

        self.project()
        remote = self.root / "projects" / "demo" / "same.txt"
        remote.write_bytes(b"project")
        local = self.root / "same.txt"
        # Keep the two versions the same size. The destination's help text
        # legitimately says "private" even on a fresh account.
        marker = b"src-7Qz"
        local.write_bytes(b"\0" + marker)
        self.register("second", *self.instance())
        self.start()
        self.choose()
        self.profiles()
        sid = self.create()
        self.expect("Ctrl-S send", b"e")
        self.expect("kept-draft", b"kept-draft")
        self.expect("Esc home", b"\x1b")
        self.expect("Only this turn: compact", b"m")
        self.expect("Files and native commands", b"f")
        self.expect("Local path", b"l")
        self.expect("Local file", str(local).encode() + b"\r")
        self.expect("Unsupported selection", b"v")
        self.expect("Esc home", b"\x1b")
        self.expect("kept-draft", b"e")
        self.expect("Esc home", b"\x1b")
        self.expect("Session defaults", b"0")
        self.expect("Files and native commands", b"f")
        self.expect("Local path", b"l")
        self.expect("Local file", str(local).encode() + b"\r")
        self.expect("Project path", b"p")
        self.expect("Project file", b"same.txt\r")
        review = self.expect("y upload and verify", b"v")
        for part in (b"Local file", b"Project file", b"deterministic", sid.encode()):
            self.assertIn(part, review)
        fcntl.ioctl(self.slave, termios.TIOCSWINSZ, struct.pack("HHHH", 10, 34, 0, 0))
        self.expect("Enlarge terminal")
        self.expect("Enlarge terminal", b"y")
        fcntl.ioctl(self.slave, termios.TIOCSWINSZ, struct.pack("HHHH", 32, 114, 0, 0))
        self.expect("y upload and verify")
        local.write_bytes(b"modified")
        self.expect("Review changed", b"y")
        self.expect("y upload and verify", b"v")
        remote.write_bytes(b"changed")
        self.expect("Review changed", b"y")
        with closing(sqlite3.connect(self.db)) as db:
            self.assertEqual(db.execute("SELECT count(*) FROM attachments").fetchone(), (0,))
        self.expect("y upload and verify", b"v")
        self.expect("Files verified", b"y")
        local.write_bytes(b"edited")
        self.expect("y upload and verify", b"v")
        self.expect("Files verified", b"y")
        self.expect("command /status", b"c")
        self.expect("/status deterministic / low", b"s")
        self.expect("Esc home", b"\x1b")
        self.expect("s switch", b"\x1b")
        self.expect("Enter choose", b"s")
        second = self.choose(b"j")
        for part in (b"kept-draft", b"same.txt", sid.encode(), marker, b"modified", b"edited"):
            self.assertNotIn(part, second)
        self.stop()
        with closing(sqlite3.connect(self.db)) as db:
            self.assertEqual(db.execute("SELECT name,size FROM attachments ORDER BY size").fetchall(),
                             [("same.txt", 6), ("same.txt", 8)])
            self.assertEqual(db.execute("SELECT count(*) FROM commands").fetchone(), (0,))

    def test_queue_keys(self):
        sid = self.start_controls("interactive")
        self.expect("waiting_approval")
        self.expect("Work controls", b"w")
        self.expect("Guidance unavailable", b"s")
        self.expect("Queue text", b"n")
        self.expect("y confirm queue.add", b"queued\r")
        self.expect("queue.add verified", b"y")
        self.expect("Replacement text", b"e")
        self.expect("y confirm queue.update", b"changed\r")
        self.expect("queue.update verified", b"y")
        self.expect("y confirm queue.cancel", b"x")
        self.expect("queue.cancel verified", b"y")
        self.expect("Requested input", b"p")
        self.expect("y confirm input.respond", b"reply\r")
        self.expect("input.respond verified", b"y")
        self.expect("Allow fixture tool once", b"a")
        self.expect("approval.respond verified", b"y")
        self.expect("Esc home   q disconnect", b"\x1b")
        self.expect("turn.completed")
        snap = self.request(self.address, "sessions/" + sid + "/snapshot", 200, self.admin)[0]
        self.assertEqual(snap["queue"] + snap["approvals"] + snap["inputs"], [])
        with closing(sqlite3.connect(self.db)) as db:
            self.assertEqual(db.execute("SELECT count(*) FROM dispatch_attempts").fetchone(), (1,))
            self.assertEqual(db.execute("SELECT count(*) FROM interaction_requests WHERE state='completed'").fetchone(), (2,))
            self.assertEqual(db.execute("SELECT count(*) FROM commands").fetchone(), (6,))
        self.stop()

    def test_keyboard_steer(self):
        self.live_key(b"s", "turn.steer")

    def test_keyboard_follow_up(self):
        self.live_key(b"f", "turn.follow_up")

    def live_key(self, key, operation):
        self.start_controls("follow-up")
        self.expect("running")
        self.expect("Work controls", b"w")
        self.expect("Live text", key)
        self.expect("y confirm " + operation, b"live\r")
        self.expect(operation + " verified", b"y")
        self.expect("Esc home   q disconnect", b"\x1b")
        self.expect("turn.completed")
        with closing(sqlite3.connect(self.db)) as db:
            self.assertEqual(db.execute("SELECT count(*) FROM queue_entries").fetchone(), (0,))
            self.assertEqual(db.execute("SELECT operation,o.state FROM commands JOIN outbox o USING(command_id) "
                                        "WHERE operation=?", (operation,)).fetchall(), [(operation, "completed")])
            self.assertEqual(db.execute("SELECT count(*) FROM dispatch_attempts").fetchone(), (2,))
        self.stop()

    def handoff_target(self, *args):
        self.run_mock = True
        project = self.project(*args)
        self.start()
        self.choose()
        self.profiles()
        sid = self.create()
        self.request(self.address, f"projects/{project['id']}/profiles/mock-alt", 200,
                     {**self.admin, "Idempotency-Key": "target"},
                     dict(name="Other", executable="mock", environment="alternate", model="compact"),
                     method="PUT")
        return sid

    def test_display_private_controls(self):
        import fcntl
        import struct
        import termios
        import test_session_client as attach

        sid = self.start_controls("interactive")
        self.expect("waiting_approval")
        self.expect("Run details", b"u")
        self.expect("Private turn note")
        self.expect("60000 tokens")
        self.expect("8000 tokens")
        self.expect("h hide/show")
        attach.CLI = CLI
        server = self.request(self.address, "server", 200, self.admin)[0]["serverId"]
        attach.Device.connect_client(self, self.address, server, "admin")
        for machine in (True, False):
            view = attach.Device.call(self, "attach", sid, machine=machine)["display"]
            self.assertEqual(view["contextCoverage"], "partial")
            found = {i["key"]: i for i in view["items"]}
            self.assertEqual(found["ext.mock.note"]["text"], "Mock workspace\nPrivate turn note")
            self.assertEqual(found["context.used"]["value"], 60000)
            self.assertEqual(found["context.part.tools"]["value"], 8000)
        self.expect("> ext.mock.note", b"j")
        self.expect("h hide/show")
        self.expect("> ext.mock.note  hidden", b"h")
        self.assertNotIn(b"Private turn note", self.expect("h hide/show"))
        self.expect("Private turn note", b"h")
        self.expect("h hide/show")
        self.expect("> ext.mock.note", b"K")
        self.expect("ext.mock.phase")
        fcntl.ioctl(self.slave, termios.TIOCSWINSZ, struct.pack("HHHH", 10, 36, 0, 0))
        self.assertIn(b"Private turn note", self.expect("\x1b[10;2H\x1b[7m"))
        self.expect("h hide/show")
        fcntl.ioctl(self.slave, termios.TIOCSWINSZ, struct.pack("HHHH", 32, 114, 0, 0))
        self.expect("\x1b[32;2H\x1b[7m")
        self.expect("PgUp/PgDn scroll")
        self.expect("Esc home", b"\x1b")
        self.expect("Reconnected", b"r")
        self.expect("Private turn note", b"u")
        self.stop()

    def test_display_handoff_clear(self):
        self.handoff_target()
        self.expect("Ctrl-S send", b"e")
        self.expect("turn.completed", b"first\x13")
        self.expect("84 tokens")
        self.expect("0 USD", b"u")
        self.expect("Esc home", b"\x1b")
        self.expect("Mode  Summary", b"b")
        self.expect("Target profile", b"p")
        self.expect("Target  mock-alt", b"mock-alt\r")
        self.expect("y confirm switch", b"v")
        self.expect("Transfer received", b"y")
        self.expect("Reconnected", b"r")
        self.expect("Run details", b"u")
        self.expect("Unknown")
        self.assertNotIn(b"84 tokens", self.expect("Esc back"))
        self.stop()

    def test_handoff_queued_confirmation(self):
        self.handoff_target()
        self.expect("Mode  Summary", b"b")
        self.expect("Target profile", b"p")
        self.expect("Target  mock-alt", b"mock-alt\r")
        self.expect("y confirm switch", b"vy")
        self.expect("y confirm switch")
        with closing(sqlite3.connect(self.db)) as db:
            self.assertEqual(db.execute("SELECT count(*) FROM handoff_attempts").fetchone(), (0,))
        self.expect("Transfer received", b"y")
        self.stop()

    def test_handoff_unknown_narrow(self):
        import fcntl
        import struct
        import termios

        self.handoff_target("--mock-handoff", "lose-reply")
        self.expect("Mode  Summary", b"b")
        self.expect("v preview")
        fcntl.ioctl(self.slave, termios.TIOCSWINSZ, struct.pack("HHHH", 32, 71, 0, 0))
        self.expect("v preview")
        self.expect("Target profile", b"p")
        self.expect("Target  mock-alt", b"mock-alt\r")
        self.expect("y confirm switch", b"v")
        self.expect("Do not resend", b"y")
        footer = self.expect("f files")
        with closing(sqlite3.connect(self.db)) as db:
            key, = db.execute("SELECT request_id FROM commands WHERE operation='handoff.confirm'").fetchone()
            self.assertEqual(len(key), 32)
            self.assertTrue(key.encode() in footer)
        self.stop()

    def test_handoff_keyboard(self):
        import fcntl
        import re
        import struct
        import termios

        sid = self.handoff_target()
        self.expect("Ctrl-S send", b"e")
        self.expect("turn.completed", b"first\x13")
        self.expect("Ctrl-S send", b"e")
        self.expect("kept-draft", b"kept-draft")
        self.expect("Esc home", b"\x1b")
        receipts = []
        for mode, keys in [("Summary", b"tReviewed\r"), ("Empty", b"e"), ("Full", b"f ")]:
            self.expect("Mode  Summary", b"b")
            self.expect("Target profile", b"p")
            target = b"mock" if mode == "Empty" else b"mock-alt"
            self.expect("v preview", target + b"\r" + keys)
            screen = self.expect("y confirm switch", b"v")
            if not receipts:
                fcntl.ioctl(self.slave, termios.TIOCSWINSZ, struct.pack("HHHH", 8, 32, 0, 0))
                self.expect("Enlarge terminal")
                self.expect("Enlarge terminal", b"y")
                fcntl.ioctl(self.slave, termios.TIOCSWINSZ, struct.pack("HHHH", 32, 114, 0, 0))
                self.expect("y confirm switch")
                fcntl.ioctl(self.slave, termios.TIOCSWINSZ, struct.pack("HHHH", 14, 114, 0, 0))
                self.expect("PgDn next")
                self.expect("PgDn next", b"y")
                self.expect("y confirm switch", b"\x1b[6~y")
                self.expect("y confirm switch")
                self.expect("y confirm switch", b"\x1b[200~y\x1b[201~")
                fcntl.ioctl(self.slave, termios.TIOCSWINSZ, struct.pack("HHHH", 32, 114, 0, 0))
                self.expect("y confirm switch")
                self.expect("Preview cancelled", b"\x1b")
                with closing(sqlite3.connect(self.db)) as db:
                    self.assertEqual(db.execute("SELECT count(*) FROM handoff_attempts").fetchone(), (0,))
                screen = self.expect("y confirm switch", b"v")
            self.assertIn(b"Mock / " + target + b"@", screen)
            self.assertIn(b"Extra usage", screen)
            self.assertIn(b"working directory", screen)
            self.assertNotIn(b"kept-draft", screen)
            self.assertNotIn(b"previewId", screen)
            visible = re.sub(rb"\x1b\[[0-9;?]*[a-zA-Z]", b"", screen)
            transfer, _ = json.JSONDecoder().raw_decode(visible.split(b"Exact transfer  ")[-1].decode())
            self.assertEqual(transfer["mode"], mode)
            if mode == "Summary":
                self.assertEqual(transfer["summary"], "Reviewed")
            if mode == "Full":
                self.assertEqual([m["text"] for m in transfer["messages"]], ["first"])
            wire = json.dumps(transfer, sort_keys=True, ensure_ascii=False, separators=(",", ":")).encode()
            receipts.append((hashlib.sha256(wire).digest(), len(wire)))
            self.expect("Transfer received", b"y")
            self.expect("Esc home")
            with closing(sqlite3.connect(self.db)) as db:
                self.assertCountEqual(db.execute("SELECT received_hash, received_bytes FROM handoff_outcomes").fetchall(),
                                      receipts)
            self.assertEqual(self.sessions()[0]["id"], sid)
        self.expect("kept-draft", b"e")
        self.expect("Esc home", b"\x1b")
        self.expect("s switch", b"\x1b")
        self.stop()

    def test_editor_survives_service_outage(self):
        self.env.pop("YIWO_EPHEMERAL")
        self.project()
        self.start()
        self.choose()
        self.profiles()
        self.create()
        self.expect("Ctrl-S send", b"e")
        self.expect("before", b"before")
        self.server_process.terminate()
        self.assertEqual(self.server_process.wait(timeout=5), 0)
        self.expect("Offline")
        self.expect("before-away", b"-away")
        self.expect("before-away!", b"\x13\r\t\x10!")
        self.assertEqual(self.restart(), self.address)
        self.expect("Ctrl-S send", b"\x12\x13")
        self.expect("before-away!Z", b"Z")
        self.server_process.terminate()
        self.assertEqual(self.server_process.wait(timeout=5), 0)
        self.expect("Offline")
        with closing(sqlite3.connect(self.db)) as db, db:
            db.execute("UPDATE device_tokens SET issued_at=1,access_until=901 "
                       "WHERE consumed_at IS NULL")
        self.assertEqual(self.restart(), self.address)
        self.expect("Ctrl-S send")
        self.expect("before-away!Z2", b"2")
        self.server_process.terminate()
        self.assertEqual(self.server_process.wait(timeout=5), 0)
        self.expect("Offline")
        with closing(sqlite3.connect(self.db)) as db, db:
            db.execute("UPDATE device_families SET revoked_at=unixepoch() WHERE revoked_at IS NULL")
        self.assertEqual(self.restart(), self.address)
        self.expect("Enter choose", b"\x12")
        self.assertNotIn(b"before-away", self.choose())
        with closing(sqlite3.connect(self.db)) as db:
            self.assertEqual(db.execute("SELECT count(*) FROM commands").fetchone(), (0,))
            self.assertEqual(db.execute("SELECT count(*) FROM dispatch_attempts").fetchone(), (0,))
        self.stop()

    def test_editor_survives_early_access_expiry(self):
        self.env.pop("YIWO_EPHEMERAL")
        self.project()
        self.start()
        self.choose()
        self.profiles()
        self.create()
        self.expect("Ctrl-S send", b"e")
        self.expect("unsent", b"unsent")
        with closing(sqlite3.connect(self.db)) as db:
            for count, suffix in enumerate((b"-one", b"-two"), 1):
                # Age access at the service before the client's local deadline.
                with db:
                    db.execute("UPDATE device_tokens SET issued_at=1,access_until=901 "
                               "WHERE consumed_at IS NULL")
                deadline = time.monotonic() + 6
                while time.monotonic() < deadline:
                    refreshed, = db.execute("SELECT count(*) FROM device_audit "
                                            "WHERE action='device.refresh' AND outcome='success'").fetchone()
                    if refreshed >= count:
                        break
                    time.sleep(.05)
                self.assertEqual(refreshed, count)
                self.expect("unsent-one" if count == 1 else "unsent-one-two", suffix)
            self.assertEqual(db.execute("SELECT count(*) FROM dispatch_attempts").fetchone(), (0,))
            with db:
                db.execute("UPDATE device_families SET revoked_at=unixepoch() WHERE revoked_at IS NULL")
        self.expect("Enter choose")
        self.expect("y confirm", b"\r")
        self.expect("Password: ", b"y")
        self.expect("s switch", b"fixture-password\r")
        self.stop()

    def test_expiry_during_editor_read(self):
        from http.client import HTTPConnection
        from http.server import BaseHTTPRequestHandler, HTTPServer
        import threading

        self.env.pop("YIWO_EPHEMERAL")
        self.project()
        upstream, database = self.address, self.db
        pending = threading.Event()
        responses = []

        class ExpireAccess(BaseHTTPRequestHandler):
            def log_message(self, *args):
                pass

            def do_GET(self):
                size = int(self.headers.get("Content-Length", 0))
                headers = {k: v for k, v in self.headers.items() if k.lower() != "host"}
                snapshot = self.path.endswith("/snapshot")
                if snapshot and pending.is_set():
                    # The preceding target check succeeded. Age only access
                    # before forwarding this read to the actual service.
                    with closing(sqlite3.connect(database)) as db, db:
                        db.execute("UPDATE device_tokens SET issued_at=1,access_until=901 "
                                   "WHERE consumed_at IS NULL AND login_id IN "
                                   "(SELECT login_id FROM device_families WHERE client='cli')")
                    pending.clear()
                with closing(HTTPConnection(*upstream, timeout=5)) as client:
                    client.request(self.command, self.path, self.rfile.read(size) if size else None, headers)
                    response = client.getresponse()
                    data = response.read()
                    if snapshot:
                        responses.append(response.status)
                    self.send_response(response.status)
                    self.end_headers()
                    self.wfile.write(data)

            do_POST = do_GET

        with HTTPServer(("127.0.0.1", 0), ExpireAccess) as fixture:
            loop = threading.Thread(target=fixture.serve_forever, kwargs=dict(poll_interval=0.02))
            loop.start()
            try:
                self.env["YIWO_CLIENT_DIR"] = str(self.root / "managed")
                self.register("test", fixture.server_address, self.db)
                self.start()
                self.choose()
                self.profiles()
                self.create()
                self.expect("Ctrl-S send", b"e")
                self.expect("two", b"two")
                pending.set()
                deadline = time.monotonic() + 6
                while time.monotonic() < deadline and 401 not in responses:
                    time.sleep(.05)
                self.assertIn(401, responses)
                self.expect("two-", b"-")
                self.assertEqual(responses[responses.index(401):][:2], [401, 200])
                with closing(sqlite3.connect(self.db)) as db:
                    self.assertEqual(db.execute("SELECT count(*) FROM dispatch_attempts").fetchone(), (0,))
                self.stop(b"\x03")
            finally:
                fixture.shutdown()
                loop.join(timeout=3)

    def test_editor_rejects_replaced_device(self):
        import signal

        self.env.pop("YIWO_EPHEMERAL")
        self.project()
        self.start()
        self.choose()
        self.profiles()
        self.create()
        self.expect("Ctrl-S send", b"e")
        self.expect("retired", b"retired")
        other = TerminalTests()
        self.addCleanup(other.doCleanups)
        other.env = self.env
        os.kill(self.client.pid, signal.SIGSTOP)
        try:
            subprocess.run([CLI, "logout"], env=self.env, capture_output=True, check=True, timeout=10)
            other.start("y confirm")
            other.expect("Password: ", b"y")
            other.expect("s switch", b"fixture-password\r")
            other.expect("replacement", b"dreplacement\r")
        finally:
            os.kill(self.client.pid, signal.SIGCONT)
        self.expect("Enter choose")
        self.stop()
        other.expect("Enter choose", b"s")
        home = other.choose(cached=True)
        self.assertIn(b"replacement", home)
        self.assertNotIn(b"retired", home)
        other.stop()

    def test_terminal_hangup_without_signal(self):
        import fcntl
        import pty
        import struct
        import termios

        self.register("test", *self.instance())
        master, slave = pty.openpty()
        try:
            fcntl.ioctl(slave, termios.TIOCSWINSZ, struct.pack("HHHH", 32, 114, 0, 0))
            # No controlling terminal. The client must notice a closed PTY
            # even if it receives no hangup signal while waiting for input.
            with subprocess.Popen([CLI], env=self.env, stdin=slave, stdout=slave, stderr=slave,
                                  start_new_session=True) as child:
                try:
                    self.client, self.master = child, master
                    self.pending, self.modes = b"", {}
                    self.expect("Enter choose")
                    self.expect("y confirm", b"\r")
                    time.sleep(.15)
                    self.assertIsNone(child.poll())
                    os.close(master)
                    master = None
                    # Restoration can fail after the device disappears.
                    self.assertIn(child.wait(timeout=3), (0, 5))
                finally:
                    if child.poll() is None:
                        child.kill()
        finally:
            if master is not None:
                os.close(master)
            os.close(slave)

    def test_live_and_reconnect(self):
        import re

        self.run_mock = True
        self.project()
        self.start()
        self.choose()
        self.profiles()
        sid = self.create()
        path = f"sessions/{sid}/snapshot"

        def snapshot():
            return self.request(self.address, path, 200, self.admin)[0]

        self.expect("Ctrl-S send", b"e")
        injection = b"\x1b]2;unsafe-title\x07"
        content = "第一行\n第二行".encode() + injection
        self.expect("第二行", b"\x1b[200~" + content + b"\x1b[201~")
        self.assertEqual(snapshot()["throughSeq"], 0)
        self.expect("turn.completed", b"\x13")
        self.expect("Esc home   q disconnect")
        first = snapshot()
        self.assertEqual(first["recentItems"][0]["text"].encode(), content)
        self.assertEqual(first["recentItems"][1]["text"], "Mock reply.")
        self.expect("Ctrl-S send", b"e")
        self.expect("second", b"second\x13")
        # The first turn is still in the bounded history. Wait for a new child.
        for _ in range(50):
            frame = self.expect("Esc home   q disconnect")
            if frame.count(b"agent.spawned") == 2:
                break
        else:
            self.fail("second child did not appear")
        self.expect("turn.interrupted", b"i")
        self.expect("Esc home   q disconnect")
        before = snapshot()
        self.assertIsNone(before["activeTurn"])
        recovered = self.expect("Esc home   q disconnect", b"r")
        actor = first["recentItems"][0]["attribution"]["actor"]["actorId"]
        for value in (sid.encode(), actor.encode() + b"/cli", b"mock@1", b"tool.delta ok", b"turn.interrupted",
                      "第一行".encode(), "第二行".encode()):
            self.assertIn(value, recovered)
        self.assertEqual(recovered.count(b"agent.spawned"), 2)
        self.assertEqual(len(before["recentItems"]), 4)
        for item in before["recentItems"]:
            self.assertEqual(recovered.count(item["itemId"].encode()), 1)
        self.assertEqual(recovered.count(b"Mock reply."), 2)
        numbers = [int(x) for x in re.findall(rb"#(\d+) ", recovered)]
        self.assertTrue(numbers)
        self.assertEqual(sorted(set(numbers)), numbers)
        self.assertEqual(numbers[-1], before["throughSeq"])
        self.assertEqual(snapshot(), before)
        self.expect("Ctrl-S send", b"e")
        self.expect("unsent", b"unsent")
        self.expect("Esc home   q disconnect", b"\x1b")
        self.expect("s switch", b"\x1b")
        self.expect("Enter reopen", b"l")
        self.expect("Esc home   q disconnect", b"\r")
        self.assertIn(b"unsent", self.expect("Ctrl-S send", b"e"))
        with closing(sqlite3.connect(self.db)) as conn, conn:
            conn.execute("UPDATE device_families SET revoked_at=strftime('%s','now')")
        denial = self.expect("Enter choose")
        self.assertFalse(b"unsent" in denial or sid.encode() in denial)
        self.stop()

    def test_multiline_tail_after_reconnect(self):
        self.run_mock = True
        self.project()
        self.start()
        self.choose()
        self.profiles()
        sid = self.create()
        self.expect("Ctrl-S send", b"e")
        text = "\n".join(f"行-{n:03d}" for n in range(1, 71))
        self.expect("行-070", b"\x1b[200~" + text.encode() + b"\x1b[201~")
        self.expect("turn.completed", b"\x13")
        self.expect("Esc home   q disconnect")
        snapshot = self.request(self.address, f"sessions/{sid}/snapshot", 200, self.admin)[0]
        user, reply = snapshot["recentItems"]
        self.assertEqual(user["text"], text)
        screen = self.expect("Esc home   q disconnect", b"r")
        labels = (user["attribution"]["actor"]["actorId"], "mock@1", user["itemId"],
                  "行-069", "行-070", reply["itemId"], "Mock reply.")
        offsets = [screen.find(label.encode()) for label in labels]
        self.assertTrue(all(i >= 0 for i in offsets), offsets)
        self.assertEqual(offsets, sorted(offsets))
        self.assertNotIn("行-001".encode(), screen)
        self.stop()

    def test_guided_registration(self):
        address, db = self.instance()
        self.env["YIWO_DATA_DIR"] = str(db.parent)
        self.start("Name [local]")
        self.expect("Account [admin]", b"\r")
        self.expect("Save and select", b"\r")
        self.expect("y confirm", b"\r")
        self.expect("Password: ", b"y")
        self.expect("s switch", b"fixture-password\r")
        self.stop()
        endpoint = "%s:%s" % address
        listing = subprocess.check_output([CLI, "list"], env=self.env, timeout=5)
        self.assertIn(f"* local  http://{endpoint}  admin".encode(), listing)
        for args in ((), ("connect", "local"), ("connect", endpoint)):
            self.start("y confirm", args=args)
            self.expect("Enter choose", b"\x1b")
            self.stop()

    def test_shortcut_management(self):
        address, db = self.instance()
        self.env["YIWO_DATA_DIR"] = str(db.parent)

        def listing():
            return subprocess.check_output([CLI, "list"], env=self.env, timeout=5)

        def confirm(prompt, *words):
            self.start(prompt, args=words)
            os.write(self.master, b"y\r")
            self.assertEqual(self.client.wait(timeout=6), 0)

        endpoint = "%s:%s" % address
        confirm("Save and select", "add", endpoint, "-n", "one", "-u", "admin")
        before = listing()
        self.assertIn(b"* one ", before)
        self.start("Service identity mismatch", args=("add", endpoint, "--server-id", "wrong"))
        self.assertNotEqual(self.client.wait(timeout=6), 0)
        self.assertNotIn(b"Password:", self.pending)
        self.assertEqual(listing(), before)
        confirm("Save connection?", "add", endpoint, "-n", "two", "-u", "member", "--no-default")
        self.assertIn(b"* one ", listing())
        confirm("Use as default?", "use", "two")
        self.assertIn(b"* two ", listing())
        confirm("Remove local record?", "remove", "one")
        self.assertNotIn(b" one ", listing())
        self.assertIn(b"* two ", listing())

    def test_shortcut_cancellation(self):
        address, db = self.instance()
        self.start("Save and select", args=("add", "%s:%s" % address, "--name", "dev",
                                            "--user", "admin", "--data-dir", str(db.parent)))
        os.write(self.master, b"n\r")
        self.assertNotEqual(self.client.wait(timeout=6), 0)
        result = subprocess.check_output([CLI, "list", "--json"], env=self.env, timeout=5)
        self.assertEqual(json.loads(result)["connections"], [])

    def test_add_existing_host_project(self):
        parent = self.root / "host"
        (parent / "notes").mkdir(parents=True)
        self.service_settings = {"PATH": str(self.root / "missing")}
        self.register("dev", *self.instance("--project-root", parent))
        self.start()
        self.assertIn(b"Add existing project", self.choose())
        self.assertIn(b"notes/", self.expect("Enter browse", b"a"))
        self.expect("a register", b"\r")
        self.expect("Project name", b"e")
        self.expect("a register", b"Research\r")
        self.expect("Relative directory", b"/")
        self.expect("Choose another directory", b"../outside\r")
        self.expect("Enter browse", b"\r")
        self.assertIn(b"Research", self.expect("a register", b"\r"))
        self.assertIn(b"Codex not found", self.expect("r recheck", b"a"))
        self.stop()

    def test_project_picker_distinguishes_long_duplicate_names(self):
        import test_projects

        self.project()
        matches = []
        for folder in ["one", "two", "three", "four"]:
            name = "Atlas" * 24 if folder in ("one", "two") else "Atlas"
            (self.root / "projects" / folder).mkdir()
            matches.append(test_projects.ProjectTests.register(self, folder, folder, name=name))
        self.start()
        self.choose()
        self.expect("Enter project", b"/")
        screen = self.expect("Enter project", b"a")
        for item in matches:
            self.assertIn(item["id"][:8].encode(), screen)
        self.stop(b"\x03")

    def test_find_shared_project_and_lose_access(self):
        import test_projects

        self.service_settings = {"PATH": str(self.root / "missing")}
        project = self.project()
        grant = test_projects.ProjectTests.membership
        self.env.pop("YIWO_EPHEMERAL", None)
        self.start()
        self.choose()
        self.expect("Enter choose", b"s")
        self.expect("Enter continue", b"u")
        self.expect("Enter save and sign in", b"member\r")
        self.expect("Password: ", b"\r")
        self.expect("s switch", b"fixture-password\r")
        self.stop()
        self.start("s switch")
        self.expect("Enter choose", b"s")
        self.choose(b"j", cached=True)
        self.expect("Find shared projects", b"/")
        self.expect("No matches", b"vqm")
        self.expect("Esc home", b"\x1b")
        self.expect("example_", b"/example")
        self.expect("No matches")
        grant(self, project, "member", "view", 1, "read")
        self.expect("Read-only workspace", b"\r")
        grant(self, project, "member", "execute", 2, "execute")
        self.expect("Codex not found", b"r")
        grant(self, project, "member", "view", 3, "downgrade")
        self.expect("Read-only workspace", b"r")
        self.expect("r refresh access")
        grant(self, project, "member", None, 4, "remove")
        self.expect("Check project access")
        self.assertNotIn(b"Example", self.expect("No matches", b"/"))
        self.stop(b"\x03")

    def test_coding_offline_revoked_picker(self):
        self.coding_session_replay(False, outage="revoked")

    def test_coding_offline_restricted_picker(self):
        self.coding_session_replay(False, outage="restricted")

    def test_coding_offline_refresh(self):
        self.coding_session_replay(False, outage="refresh")

    def test_coding_offline_history(self):
        self.coding_session_replay(False, outage="history")

    def test_coding_offline_menu(self):
        self.coding_session_replay(False, outage="menu")

    def test_coding_offline_receipt(self):
        self.coding_session_replay(False, outage="receipt")

    def test_coding_session_replay(self):
        self.coding_session_replay(False)

    def test_coding_oversized_page(self):
        self.coding_session_replay(False, oversized=True)

    def test_coding_burst_denial(self):
        self.coding_session_replay(True)

    def test_default_worktree_occupancy_replay(self):
        self.coding_session_replay(False, occupancy=True)

    def test_worktree_status_limit_replay(self):
        self.coding_session_replay(False, limited=True)

    def test_rpi_session_replay(self):
        self.coding_session_replay(False, rpi=True)

    def test_late_interrupt_completed(self):
        self.coding_session_replay(False, rpi=True, late="completed")

    def test_late_interrupt_failed(self):
        self.coding_session_replay(False, rpi=True, late="failed")

    def test_codex_refused_draft(self):
        self.coding_session_replay(False, refusal=True)

    def test_rpi_refused_draft(self):
        self.coding_session_replay(False, rpi=True, refusal=True)

    def test_execution_loss_at_final_file_check(self):
        self.coding_session_replay(False, composer=True, reset=True)

    def exercise_selected_context(self, acl, version, uploaded, removed, posted, reset):
        path = self.root / "example.txt"
        path.write_text("DEVICE")
        unwanted = self.root / "other.txt"
        unwanted.write_text("REMOVED")

        def step(marker, keys):
            time.sleep(.08)
            self.pending = b""
            self.expect(marker, keys)

        def attach(file):
            step('Device path', b'\t/attach device\r')
            step('Enter upload and send', b'\x1b[200~' + str(file).encode() + b'\x1b[201~\r')

        step("> Compare", b'Compare ')
        step('@ Project files', b'@exa')
        step("REMOTE", b' ')
        step("Readers: admin, reader-1", b'\r')
        attach(unwanted)
        step('x remove', b'\t/manage\r')
        step('REMOVED', b'\x1b[B')
        step('Readers: admin, reader-1', b'x')
        attach(path)
        step("This turn only", b"\t/reasoning\r")
        step("Reasoning low", b'\x1b[B\r')
        self.assertFalse(uploaded)
        if reset is not None:
            reset.set()
            step("r refresh access", b"\r")
            self.assertFalse(uploaded)
            self.assertEqual(len(posted), 1)  # Only session creation.
            step("Enter project", b"r")
            step("s switch", b"\x1b")
            step("Enter reopen", b"l")
            self.assertNotIn(b"Compare", self.expect("Enter send", b"\r"))
            self.stop(b"\x03")
            return
        version[0] = "c"
        step("Target or file changed", b'\r')
        self.assertFalse(uploaded)
        version[0] = "a"
        acl[0] = 2
        step("Readers changed", b'\r')
        self.assertFalse(uploaded)
        step("Storage unknown", b'\r')
        self.assertEqual(len(uploaded), 1)
        step("x remove", b'\t/manage\r')
        step("r check upload", b'\x1b[B')
        step("Storage verified", b'r')
        step("Enter send", b'\x1b')
        step("Not sent. Check the original service, login and model. Recheck /status.", b'\r')
        self.assertEqual(len(uploaded), 1)
        step("x remove", b'\t/manage\r')
        step("d delete", b'\x1b[B')
        step("Enter delete", b'd')
        step("Deleted stored attachment", b'\r')
        self.assertEqual(len(removed), 1)
        attach(path)
        step("Enter send", b'\r')
        self.assertEqual(len(uploaded), 2)
        self.assertEqual(len(posted), 3)
        for upload in uploaded:
            self.assertEqual(upload["data"], "REVWSUNF")
            self.assertEqual(upload["aclRevision"], 2)
        self.assertEqual(posted[-1]["payload"], dict(content=[
            dict(type="text", text="Compare "),
            dict(type="file_reference", path="example.txt", version="a"*64),
            dict(type="file", attachmentId="0"*32)
        ], overrides=dict(reasoning="low")))
        step("> Preserved", b"Preserved")
        step("accepted /compact", b"\t/compact\r")
        self.assertEqual(posted[-1]["payload"], dict(content=[dict(type="native_command", name="compact")]))
        step("Receipt unknown", b"\r")
        step("Receipt unknown", b"\r")
        step("Receipt still unknown", b"\x12")
        self.assertEqual(len(posted), 5)
        self.assertEqual(posted[-1]["payload"], dict(content=[dict(type="text", text="Preserved")]))
        self.stop(b"\x03")

    def test_coding_line_review(self):
        self.coding_session_replay(False, composer=True, quote=True)

    def test_coding_selected_context(self):
        self.coding_session_replay(False, composer=True)

    def test_coding_running_controls(self):
        self.coding_session_replay(False, controls=True)

    def exercise_running_controls(self, snap, posted, turn, prompt, fresh_enter):
        self.expect("Approval pending", b"Start\r")
        self.expect("> queued", b"queued")
        self.expect("Platform sends after this turn", b"\t")
        self.expect("Enter queue", b"\r\r")
        self.expect("Tab delivery")
        self.assertEqual(len(posted), 2)
        fresh_enter("Platform queue accepted")
        self.assertEqual(posted[-1]["payload"], dict(bindingId=snap["binding"]["bindingId"],
                                                    content=[dict(type="text", text="queued")]))
        self.expect("> draft", b"draft")
        self.expect("Selected message", b"\tq")
        self.expect("> queued", b"e")
        self.expect("> queued!", b"!")
        fresh_enter("Queue updated")
        self.assertEqual(posted[-1]["payload"], dict(entryId="3"*32, content=[dict(type="text", text="queued!")]))
        self.expect("Selected message", b"\tq")
        self.expect("queued!")
        time.sleep(0.05)
        self.expect("Queue entry cancelled", b"x")
        self.assertEqual(posted[-1]["payload"], dict(entryId="3"*32))
        self.expect("> draft")
        self.expect("Notifications", b"\tb")
        self.expect("Approval needed")
        self.expect("Enter open")
        self.expect("> Later", b"\r")
        snap.update(activeTurn=dict(turnId=turn, state="waiting_input", platformQueue=True), approvals=[],
                    inputs=[dict(inputId=prompt, turnId=turn, prompt="Which file?", questionCount=1)],
                    revision=snap["revision"] + 1)
        self.expect("Turn or request changed")
        self.expect("Tab → p", b"\x1b")
        self.expect("Which file?", b"\tp")
        self.expect("> first.rs", b"first.rs")
        self.expect("> draft", b"\x1b")
        self.expect("> first.rs", b"\tp")
        fresh_enter("Reply accepted")
        self.assertEqual(posted[-1]["payload"], dict(inputId=prompt, value="first.rs"))
        self.expect("> draft")
        self.expect("Platform sends after this turn", b"\t")
        fresh_enter("Enter queue")
        snap.update(activeTurn=None, revision=snap["revision"] + 1)
        self.expect("Delivery changed")
        fresh_enter("Delivery changed")
        self.expect("> draft")
        snap.update(activeTurn=dict(turnId="7"*32, state="running", platformQueue=True), revision=snap["revision"] + 1)
        self.expect("Running")
        self.expect("Platform sends after this turn", b"\t")
        snap.update(activeTurn=None,revision=snap["revision"] + 1)
        self.expect("Turn or actions changed")
        fresh_enter("Turn or actions changed")
        self.expect("> draft", b"\x1b")
        self.assertEqual([p["type"] for p in posted[1:]], [
            "turn.start", "queue.add", "queue.update", "queue.cancel", "input.respond"])
        self.assertEqual([p["expectedRevision"] for p in posted[1:]], [1, 2, 3, 4, 6])
        self.stop(b"\x03")

    def coding_session_replay(self, deny, rpi=False, refusal=False, oversized=False, composer=False, controls=False,
                              late=None, occupancy=False, limited=False, quote=False, reset=False, outage=None):
        # Controlled HTTP projections exercise the full-screen client only.
        from http.server import BaseHTTPRequestHandler, HTTPServer
        from urllib.parse import parse_qs, urlsplit
        import fcntl
        import struct
        import termios
        import threading

        def fresh_enter(marker):
            # As in the Git test, a PTY can echo a marker before drawing
            # finishes. The UI deliberately ignores queued confirmations.
            time.sleep(0.05)
            return self.expect(marker, b"\r")

        server, sid, project, ws, turn, prompt = (c * 32 for c in "abcdef")
        posted, events, receipts, selections, ranges = [], [], [], [], []
        workspace = dict(id=ws, default=True, execute=True, gitWrite=True, writableOverlap=False)
        if occupancy:
            workspace["busy"] = True
        disconnected = threading.Event()
        final_refusal = threading.Event()
        branch_reads = []
        restricted = outage in ("revoked", "restricted")
        release = threading.Event()
        model, effort = ("second", "low") if deny else ("first", "high")
        agent = "rpi" if rpi else "codex"
        probes = []
        uploaded, saved, removed = [], {}, []
        acl, version = [1], ["a"]
        if rpi:
            model, effort = "local-lab/answer.v1", "off"
        binding = dict(bindingId="1" * 32, profileId=agent, profileRevision=1,
                       provider=agent, host="host", root="demo", model=model, effort=effort)
        snap = dict(serverId=server, sessionId=sid, epoch="e_1", throughSeq=0, revision=1,
                    state="active", activeTurn=None, handoff=None, openItems=[], recentItems=[],
                    approvals=[], inputs=[], queue=[], dispatches=[], binding=binding)
        session = dict(id=sid, workspaceId=ws, title="Example", profileId=agent, profileRevision=1,
                       model=model, revision=1, lastSeq=0, state="active")

        def event(kind, **payload):
            snap["throughSeq"] += 1
            events.append(dict(version=1, kind="event", sessionId=sid, turnId=turn, seq=len(events)+1,
                               itemId="answer" if kind.startswith("message.") else "tool",
                               type=kind, timestamp="2026-01-01T00:00:00Z", payload=payload))

        class Fixture(BaseHTTPRequestHandler):
            def log_message(self, *args):
                pass

            def reply(self, status, obj=None):
                body = json.dumps(obj).encode() if obj else b""
                self.send_response(status)
                self.send_header("Content-Length", str(len(body)))
                self.end_headers()
                self.wfile.write(body)

            def do_DELETE(self):
                removed.append(self.path)
                self.reply(204)

            def do_POST(self):
                body = json.loads(self.rfile.read(int(self.headers["Content-Length"])))
                if self.path.endswith("/auth/login"):
                    expiry = "2030-01-01T00:00:00Z"
                    return self.reply(200, dict(state="authenticated", clientKind="cli", deviceId="device",
                                                accessToken="token", refreshToken="refresh", accessExpiresAt=expiry,
                                                refreshExpiresAt=expiry))
                if composer and self.path.endswith("/inputs/context"):
                    # Lose and regain execution during reference verification.
                    # Only the final pre-upload snapshot reflects this change.
                    if reset and release.is_set():
                        snap["draftReset"] = 3
                    item = dict(path="example.txt", name="example.txt", mediaType="text/plain", size=6,
                                sha256=hashlib.sha256(b"REMOTE").hexdigest(), version=version[0] * 64)
                    return self.reply(200, dict(sessionId=sid, items=[item]))
                if composer and self.path.endswith("/attachments/lookup"):
                    return self.reply(200, saved[body["key"]])
                if composer and self.path.endswith("/attachments"):
                    uploaded.append(body)
                    key = self.headers.get("idempotency-key")
                    obj = {k: v for k, v in body.items() if k not in ("aclRevision", "data")}
                    saved[key] = dict(**obj, sessionId=sid, attachmentId="0"*32, state="ready")
                    if len(uploaded) == 1:
                        return  # Stored, but the upload response was lost.
                    return self.reply(201, saved[key])
                posted.append(body)
                if self.path.endswith("/sessions"):
                    session["title"] = body["title"]
                    return self.reply(201, session)
                if not self.path.endswith("/commands"):
                    return self.reply(400)
                if composer and (quote or len(posted) == 2):
                    return self.reply(422)
                if composer and len(posted) == 5:
                    return  # Never repeat a command after a lost response.
                snap["revision"] += 1
                ack = dict(version=1, kind="ack", status="accepted", requestId=body["id"],
                           revision=snap["revision"], turnId=turn)
                if composer:
                    return self.reply(202, ack)
                if controls and body["type"].startswith("queue."):
                    ack.pop("turnId")
                    ack["entryId"] = "3"*32
                    if body["type"] == "queue.cancel":
                        snap["queue"] = []
                    else:
                        snap["queue"] = [dict(entryId=ack["entryId"], bindingId=binding["bindingId"],
                            state="queued", revision=snap["revision"], text=body["payload"]["content"][0]["text"])]
                        if body["type"] == "queue.add":
                            receipts.append(dict(ack=ack, operation="queue.add", state="queued"))
                            return  # Read back a lost acknowledgement without posting twice.
                    return self.reply(202, ack)
                if controls and body["type"] == "input.respond":
                    snap.update(inputs=[], activeTurn=dict(turnId=turn, state="running", platformQueue=True))
                    return self.reply(202, ack)
                if body["type"] == "turn.start":
                    if refusal:
                        snap["activeTurn"] = dict(turnId=turn, state="accepted")
                        event("turn.accepted")
                        return self.reply(202, ack)
                    if not events:
                        event("turn.started")
                        event("message.started", role="assistant")
                        if rpi:
                            snap["recentItems"] = [dict(turnId=turn, itemId="answer", kind="message",
                                                        role="assistant", text="Answer from host")]
                            event("message.delta", text="Answer from host")
                            event("message.completed")
                            event("turn.completed")
                            return self.reply(202, ack)
                        snap["activeTurn"] = dict(turnId=turn, state="waiting_approval", platformQueue=controls,
                            attribution=dict(actor=dict(actorId="owner", clientKind="cli")))
                        if controls:
                            event("approval.requested", approvalId=prompt, revision=snap["revision"])
                        snap["approvals"] = [dict(approvalId=prompt, turnId=turn, canRespond=True,
                            options=["allow", "deny"], detail="Run tests\npython test.py\nMay write cache")]
                        snap["openItems"] = [dict(turnId=turn, itemId="answer", kind="message",
                                                  role="assistant", text="Checking tests")]
                        receipts.append(dict(ack=ack, operation="turn.start", state="accepted"))
                        return  # Drop the acknowledgement after recording the request.
                    snap["activeTurn"] = dict(turnId=turn, state="running")
                    event("turn.started")
                elif body["type"] == "approval.respond":
                    snap.update(activeTurn=None, approvals=[], recentItems=snap["openItems"], openItems=[])
                    snap["recentItems"][0]["text"] = "Checking tests\n\nFixed test"
                    if oversized:
                        # Individual frames are valid. The aggregate exceeds one HTTP read.
                        event("tool.started", name="Build")
                        for _ in range(20):
                            event("tool.delta", text="log " * 55000)
                        # The result arrives beyond six reduced pages. There
                        # is no later cursor movement to trigger another poll.
                        for _ in range(76):
                            event("tool.delta", text="tail")
                        event("tool.completed", exitCode=0)
                    event("tool.delta", text="@@ -1 +1 @@\n-return false\n+return true")
                    if not deny and not oversized:
                        # Streaming a single answer must not evict a previous diff.
                        for _ in range(550):
                            event("message.delta", text="x")
                        event("message.completed")
                    event("turn.completed")
                elif body["type"] == "turn.interrupt":
                    snap["activeTurn"] = None
                    if late:
                        event("turn." + late)
                        receipts.append(dict(ack=ack, operation="turn.interrupt", state=late))
                        return  # Lose both acceptance and the initial lookup.
                    event("turn.interrupted")
                self.reply(202, ack)

            def do_PUT(self):
                selections.append(json.loads(self.rfile.read(int(self.headers["Content-Length"]))))
                if deny and len(selections) == 1:
                    return self.reply(422)
                self.do_GET()

            def do_GET(self):
                if disconnected.is_set() and (outage != "history" or "/events?" in self.path):
                    return
                if restricted and self.path.endswith("/git/status"):
                    branch_reads.append(self.path)
                    return  # Drop the optional response for the remaining workspace.
                if quote and self.path.endswith("/git-write-check"):
                    return self.reply(200, dict(writableOverlap=False))
                if quote and self.path.endswith("/git/status"):
                    return self.reply(200, dict(revision=1, branch="main", head="a"*40,
                                                staged=[], changes=[]))
                if quote and self.path.endswith("/changes?view=turns"):
                    patch = ("diff --git a/example.txt b/example.txt\nindex aaaaaaa..ddddddd 100644\n"
                             "--- a/example.txt\n+++ b/example.txt\n@@ -1 +1 @@\n-previous\n+REMOTE")
                    item = dict(turnId=turn, bindingId="c"*32, source="toolReported", seq=3,
                                files=[dict(path="example.txt", patch=patch)])
                    return self.reply(200, dict(items=[item], partial=False))
                if composer and self.path.endswith("/capabilities"):
                    available = dict(state="available")
                    ready = dict(reported=available, integration=available, effective=available)
                    features = {"turn.start": ready, "session.compact.start": ready}
                    return self.reply(200, dict(binding, sessionId=sid, revision=snap["revision"],
                        state="idle", generation="a"*64, literal=True, status="ready", version="1",
                        capabilityCatalog=dict(mode="native", features=features)))
                if composer and self.path.endswith("/inputs/review?path=example.txt"):
                    item = dict(path="example.txt", name="example.txt", mediaType="text/plain", size=6,
                                sha256=hashlib.sha256(b"REMOTE").hexdigest(), version=version[0] * 64,
                                text="REMOTE", gitBlob="d"*40)
                    return self.reply(200, dict(sessionId=sid, items=[item]))
                if self.path.endswith("/auth/target"):
                    return self.reply(204)
                if self.path.endswith("/server"):
                    return self.reply(200, dict(serverId=server, epoch="e_1"))
                if self.path.endswith("/notifications"):
                    items = []
                    if controls and snap["approvals"]:
                        items.append(dict(kind="approval", id="9"*32, sessionId=sid, revision=2,
                                          recordedAt=1704067200, seq=3, read=False))
                    return self.reply(200, dict(items=items, nextCursor=None))
                if "/projects?limit=" in self.path:
                    if restricted and release.is_set():
                        return self.reply(200, dict(items=[dict(id="9"*32, workspaceId="8"*32, name="Other",
                                                               revision=1, aclRevision=1)]))
                    return self.reply(200, dict(items=[dict(id=project, workspaceId=ws, name="Example",
                                                           revision=1, aclRevision=1)]))
                if self.path.endswith("/workspaces"):
                    if limited:
                        tree = dict(workspace, id="7"*32, default=False, branch="linked",
                                    expectedOid="a"*40, busy=False)
                        return self.reply(200, dict(items=[workspace, tree]))
                    return self.reply(200, dict(items=[workspace]))
                if limited and self.path.endswith("/git/status"):
                    if not release.is_set():
                        return self.reply(429)
                    branch = "main" if ws in self.path else "linked"
                    return self.reply(200, dict(revision=1, branch=branch, head="a"*40,
                                                staged=[], changes=[]))
                if limited and self.path.endswith("/git-write-check"):
                    return self.reply(200, dict(writableOverlap=False))
                if limited and self.path.endswith("/worktrees"):
                    release.clear()  # Contention resumes before the review reads Git status.
                    return self.reply(200, dict(items=[]))
                if limited and self.path.endswith("/git/branches"):
                    return self.reply(429)
                if rpi and self.path.endswith("/projects/" + project + "/native?provider=rpi"):
                    probes.append("rpi")
                    models = [] if len(probes) == 1 else [
                        dict(id=model, inputs=["text"], efforts=[effort], defaultEffort=effort)]
                    return self.reply(200, dict(workspaceId=ws, host="host", root="demo", git=True,
                        canManage=False, status="ready" if models else "missingModel",
                        workspaceTools=not refusal,
                        models=models, profiles=[]))
                if rpi and self.path.endswith("/native"):
                    probes.append("codex")
                    return self.reply(200, dict(workspaceId=ws, host="host", root="demo", git=True,
                        canManage=False, status="missing", models=[], profiles=[]))
                if self.path.endswith("/native"):
                    return self.reply(200, dict(workspaceId=ws, host="host", root="demo", git=True,
                        canManage=True, status="ready", models=[
                            dict(id="first", inputs=["text"], efforts=["low", "high"] if composer else ["high"],
                                 defaultEffort="high"),
                            dict(id="second", inputs=["text"], efforts=["low"], defaultEffort="low")
                        ], profiles=[]))
                if composer and self.path.endswith("/members"):
                    item = dict(userId="reader-" + str(acl[0]), scope="view", approve=False)
                    return self.reply(200, dict(aclRevision=acl[0], items=[item]))
                if composer and "/tree?" in self.path:
                    return self.reply(200, dict(items=[dict(name="example.txt", kind="file")]))
                if composer and "/search?" in self.path:
                    return self.reply(200, dict(items=[]))
                if composer and "/file?" in self.path:
                    return self.reply(200, dict(kind="text", text="REMOTE", size=6, offset=0, nextOffset=None))
                if self.path.endswith("/sessions/" + sid):
                    return self.reply(200, session)
                if self.path.endswith("/sessions?limit=100"):
                    if restricted and release.is_set():
                        items = [dict(session, id="7"*32, workspaceId="8"*32, title="Other")]
                        if outage == "restricted":
                            items.append(dict(session, shared=True))
                        return self.reply(200, dict(items=items))
                    return self.reply(200, dict(items=[] if occupancy else [session]))
                if self.path.endswith("/snapshot"):
                    if refusal and snap["activeTurn"] and (
                        len(posted) == 2 or (len(posted) == 3 and release.is_set()) or final_refusal.is_set()
                    ):
                        snap.update(activeTurn=None, revision=snap["revision"] + 1)
                        # The last failure has no proof. Older events must not restore it.
                        event("turn.failed", **({"notDispatched": True} if len(posted) < 4 else {}))
                        events[-1]["requestId"] = posted[-1]["id"]
                    return self.reply(200, snap)
                if "/events?" in self.path:
                    params = parse_qs(urlsplit(self.path).query)
                    after, limit = int(params["afterSeq"][0]), int(params["limit"][0])
                    ranges.append((after, limit))
                    page = events[after:after+limit]
                    return self.reply(200, dict(serverId=server, sessionId=sid, epoch="e_1",
                        throughSeq=after+len(page), highSeq=len(events), items=page))
                if receipts and self.path.endswith("/commands/" + receipts[0]["ack"]["requestId"]):
                    if outage == "receipt" and not release.is_set():
                        disconnected.set()
                        return
                    if late and not release.is_set():
                        return self.reply(503)
                    return self.reply(200, receipts.pop())
                self.reply(400)

        with HTTPServer(("127.0.0.1", 0), Fixture) as fixture:
            loop = threading.Thread(target=fixture.serve_forever, kwargs=dict(poll_interval=0.02))
            loop.start()
            try:
                subprocess.run([CLI, "connection", "add", "test", "http://%s:%s" % fixture.server_address,
                                server, "admin"], env=self.env, check=True, capture_output=True, timeout=5)
                self.start()
                self.choose()
                fcntl.ioctl(self.slave, termios.TIOCSWINSZ, struct.pack("HHHH", 24, 80, 0, 0))
                self.expect("\x1b[24;2H")
                self.expect("Enter project", b"p")
                if quote:
                    self.expect("s switch", b"\x1b")
                    self.expect("Enter reopen", b"l")
                    self.expect("Enter send", b"\r")
                    self.expect("> Explain", b"Explain")
                    self.expect("n next file", b"\t/diff\r")
                    self.expect("Review worktree commit", b"g")
                    self.expect("Commit message", b"e")
                    self.expect("Keep this", b"Keep this")
                    self.expect("No push", b"\r")
                    self.expect("Keep this")
                    self.expect("n next file", b"\x1b")
                    self.expect("Esc 7/7", b"\r")
                    self.expect("Esc 1/7", b"kkkkkk")
                    self.expect("> Explain", b"\x1b")
                    self.expect("Esc 1/7", b"\t/diff\r")
                    self.expect("> Explain", b"\x1b")
                    self.expect("example.txt", b"\t/files\r")
                    self.expect("Version aaaaaaaa", b"\r")
                    self.expect("r quote")
                    version[0] = "c"
                    self.expect("Version changed", b"r")
                    self.assertFalse(posted)
                    self.expect("r quote", b"f")
                    self.expect("example.txt:1", b"r")
                    self.expect("> Explain")
                    self.expect("r replace", b"\t/files\r")
                    self.expect("example.txt:1", b"r")
                    self.expect("> Explain")
                    fresh_enter("Not sent. Check the original service, login and model. Recheck /status.")
                    self.assertEqual(len(posted), 1)
                    self.assertEqual(posted[-1]["payload"]["content"][1],
                                     dict(type="line_reference", path="example.txt",
                                          version="c"*64, startLine=1, endLine=1))
                    self.stop(b"\x03")
                    return
                if limited:
                    self.expect("Enter select", b"\r")
                    self.expect("Git unavailable", b"t")
                    self.expect("Enter select", b"\x1b")
                    self.expect("Enter project", b"\x1b")
                    self.expect("s switch", b"\x1b")
                    self.expect("Enter reopen", b"l")
                    self.expect("Enter send", b"\r")
                    self.expect("> kept", b"kept")
                    self.expect("Git unavailable", b"\tt")
                    self.expect("r remove", b"j")
                    self.expect("Changed or unavailable", b"r")
                    release.set()
                    self.expect("Clean", b"f")
                    self.expect("r remove")
                    self.expect("Git refused", b"r")
                    self.expect("Git busy", b"n")
                    release.clear()
                    self.expect("Enter open", b"k")
                    self.expect("> kept", b"\r")
                    self.assertFalse(posted or selections)
                    self.stop(b"\x03")
                    return
                if occupancy:
                    # The other writer's private session is absent from the list.
                    warning = b"Shared directory"
                    self.assertIn(warning, self.expect("Enter select", b"\r"))
                    workspace["busy"] = False
                    self.assertNotIn(warning, self.expect("Enter select"))
                    workspace["busy"] = True
                    self.assertIn(warning, self.expect("Enter select", b"r"))
                    self.assertIn(warning, self.expect("f refresh", b"t"))
                    workspace["busy"] = False
                    self.assertNotIn(warning, self.expect("f refresh", b"f"))
                    workspace["busy"] = True
                    self.assertIn(warning, self.expect("f refresh", b"f"))
                    self.assertIn(warning, self.expect("Enter select", b"\r"))
                    self.assertFalse(posted or selections)
                    self.stop(b"\x03")
                    return
                if rpi:
                    self.expect("p RPi")
                    self.assertIn(b"Configure a model", self.expect("r recheck", b"p"))
                    self.assertEqual(probes, ["rpi"])
                    ready = self.expect("Esc back", b"r")
                    self.assertIn(model.encode(), ready)
                    self.assertIn(b"Enter create private session", ready)
                    self.assertIn(b"Codex not found", self.expect("r recheck", b"p"))
                    setup = self.expect("Enter create private session", b"p")
                    self.assertIn(model.encode(), setup)
                    self.assertIn(b"Chat only" if refusal else b"Review host tools", setup)
                    self.assertIn(b"off", setup)
                    self.assertFalse(posted or selections)
                    room = fresh_enter("Enter send")
                    self.assertFalse(selections)
                    self.assertIn(b"RPi / " + model.encode(), room)
                    self.assertEqual(posted, [dict(workspaceId=ws, title=session["title"], profileId=agent,
                                                   profileRevision=1, model=model, effort=effort)])
                    if not refusal and not late:
                        self.assertIn(b"Example", room)
                        self.assertIn(b"#" + sid[:6].encode(), room)
                        self.expect("> helo", b"helo")
                        self.expect("Switch session  [All 1]", b"\x1b[D\x10")
                        # Keys already queued at the time of a switch are not new send intents.
                        self.expect("Enter send", b"\r\r\x13")
                        self.expect("Switch session  [All 1]", b"\x10")
                        self.assertEqual(len(posted), 1)
                        self.expect("[Running 0]", b"\t")
                        self.expect("[Requests 0]", b"\t")
                        self.expect("Enter send", b"\x1b")
                        self.expect("Type or paste", b"\t/help\r")
                        # Open from help. Git is unavailable here. Keep the authorized editor.
                        self.expect("Cannot open", b"/diff\r")
                        self.expect("Insert newline", b"\t/newline")
                        self.expect("Enter send", b"\r\r")
                        self.expect("> hell▏o", b"\x7fl")
                        self.assertEqual(len(posted), 1)
                    else:
                        self.expect("> hello", b"hello")
                    if refusal:
                        self.expect("Failed", b"\r")
                        self.expect("RPi did not receive")
                        self.expect("Check the host model and session history")
                        self.expect("> hello")
                        self.expect("> hello again", b" again")
                        self.expect("Accepted", b"\r")
                        self.expect("> newer", b"newer")
                        release.set()
                        self.expect("Failed")
                        self.expect("Swap drafts")
                        self.expect("> newer")
                        self.expect("s switch", b"\x1b")
                        self.expect("Enter reopen", b"l")
                        self.expect("> newer", b"\r")
                        self.expect("> hello again", b"\td")
                        self.assertEqual(len(posted), 3)
                        self.expect("Enter send")
                        # The old Failed frame may redraw while changing drafts.
                        # Wait for the last request before releasing its own failure.
                        self.expect("Accepted", b"\r")
                        final_refusal.set()
                        self.expect("Failed")
                        failed = self.expect("Enter send")
                        self.assertNotIn(b"RPi did not receive", failed)
                        self.assertNotIn(b"> hello", failed)
                        self.expect("> newer", b"\td")
                        self.assertEqual([p["payload"]["content"][0]["text"] for p in posted[1:]],
                                         ["hello", "hello again", "hello again"])
                        self.stop(b"\x03")
                        return
                    fresh_enter("Completed")
                    done = self.expect("Enter send")
                    self.assertIn(b"Answer from host", done)
                    self.assertNotIn(b"Codex", done)
                    # At 80 columns the last shortcut depends on the host capabilities.
                    footer = self.expect("PgUp")
                    # A different client starts and finishes while we keep typing.
                    snap.update(activeTurn=dict(turnId=turn, state="running"), revision=snap["revision"] + 1)
                    self.assertNotIn(b"Ctrl+O", footer + self.expect("Running"))
                    self.expect("Draft kept", b"\r")
                    snap.update(activeTurn=None, revision=snap["revision"] + 1)
                    self.expect("Completed")
                    self.assertNotIn(b"Wait for this turn", self.expect("Enter send"))
                    self.assertEqual(posted[1]["payload"], dict(content=[dict(type="text", text="hello")]))
                    self.expect("s switch", b"\x1b")
                    self.expect("Enter reopen", b"l")
                    self.expect("Answer from host", b"\r")
                    self.expect("> next", b"next")
                    self.after_preview("Running", b"\r")
                    self.expect("Review interruption", b"\t")
                    preview = self.expect("> Cancel", b"s")
                    self.assertIn(b"RPi", preview)
                    self.assertNotIn(b"Codex", preview)
                    self.expect("> Interrupt this turn", b"j")
                    if late:
                        fresh_enter("Ctrl+R to check")
                        release.set()
                        outcome = self.expect("Original request found", b"\x12")
                        self.assertIn(late.title().encode(), outcome)
                        self.expect("> continue", b"continue")
                        self.expect("Running", b"\r")
                        self.assertFalse(receipts)
                        self.assertEqual([p["type"] for p in posted[1:]],
                                         ["turn.start", "turn.start", "turn.interrupt", "turn.start"])
                        self.assertEqual(posted[4]["payload"]["content"][0]["text"], "continue")
                        self.stop(b"\x03")
                        return
                    fresh_enter("Interrupted")
                    self.assertEqual([p["type"] for p in posted[1:]],
                                     ["turn.start", "turn.start", "turn.interrupt"])
                    self.assertEqual(posted[3]["payload"], dict(turnId=turn))
                    self.stop(b"\x03")
                    return
                setup = self.expect("Enter select", b"\r")
                self.expect("r recheck  Esc")
                self.assertFalse(posted)
                if deny:
                    self.assertIn(b"c create private session", setup)
                    self.assertIn(b"second", self.expect("Enter select", b"\x1b[C"))
                    time.sleep(0.05)
                    self.expect("Check the profile name", b"c")
                    self.assertFalse(posted)
                    time.sleep(0.05)
                    self.expect("Enter send", b"c")
                else:
                    fresh_enter("Enter create private session")
                    self.assertFalse(posted)
                    fresh_enter("Enter send")
                choice = dict(action="select", slot=0, revision=0, name="Codex",
                              model=model, effort=effort, workspaceId=ws)
                self.assertEqual(selections, [choice, choice] if deny else [choice])
                self.assertRegex(session["title"], r"^Example · \d{4}-\d\d-\d\d \d\d:\d\d:\d\d UTC$")
                self.assertEqual(posted, [dict(workspaceId=ws, title=session["title"], profileId="codex",
                                               profileRevision=1, model=model, effort=effort)])
                if refusal:
                    self.expect("> hello", b"hello")
                    self.expect("Failed", b"\r")
                    self.expect("Check host launch settings")
                    self.expect("> hello")
                    self.assertEqual(len(posted), 2)
                    self.stop(b"\x03")
                    return
                if outage:
                    self.expect("> hello", b"hello")
                    if restricted:
                        release.set()
                        self.expect("Session access changed", b"\x10")
                        self.assertFalse(branch_reads)
                        release.clear()
                        self.expect("Enter reopen", b"l")
                        view = self.expect("Enter send", b"\r")
                        self.assertNotIn(b"> hello", view)
                        self.assertEqual(len(posted), 1)
                        self.stop(b"\x03")
                        return
                    if outage == "menu":
                        self.expect("Insert newline", b"\t/newline")
                    elif outage == "history":
                        disconnected.set()
                        event("turn.started")
                        snap["revision"] += 1
                    elif outage == "receipt":
                        fresh_enter("Receipt unknown")
                    disconnected.set()
                    self.expect("Offline", b"\x12" if outage == "refresh" else b"")
                    self.expect("Receipt unknown" if outage == "receipt" else "Draft only")
                    self.expect("> hello!", b"\x12\t\x10\x13\r!")
                    release.set()
                    disconnected.clear()
                    self.expect("Original request found" if outage == "receipt" else "Enter send",
                                b"\x12\x13")
                    self.expect("> hello!Z", b"Z")
                    self.assertFalse(receipts)
                    self.assertEqual([p["type"] for p in posted[1:]],
                                     ["turn.start"] if outage == "receipt" else [])
                    self.stop(b"\x03")
                    return
                if controls:
                    return self.exercise_running_controls(snap, posted, turn, prompt, fresh_enter)
                if composer:
                    return self.exercise_selected_context(acl, version, uploaded, removed, posted,
                                                          release if reset else None)
                self.expect("> iqv", b"iqv")
                self.expect("> fix", b"\x1b[200~\nfix\x1b[201~")
                self.assertEqual(len(posted), 1)
                self.expect("Approval pending", b"\r")
                self.assertFalse(receipts)
                self.assertEqual(posted[1]["payload"]["content"][0]["text"], "iqv\nfix")
                self.assertIn(b"Checking tests", self.expect("> next", b"next"))
                self.expect("Draft kept", b"\r")
                self.expect("Switch session  [All 1]", b"\x10")
                self.expect("[Requests 1]", b"\t\t")
                self.expect("Approval pending", b"\x1b")
                self.expect("Review approval", b"\t")
                preview = self.expect("> Later", b"a")
                for value in [b"You (session owner)", b"Terminal", b"owner", b"host / demo",
                              b"python test.py", b"May write cache"]:
                    self.assertIn(value, preview)
                fresh_enter("> next")
                self.assertEqual(len(posted), 2)
                self.expect("> Later", b"\ta")
                if deny:
                    # Two navigation keys arriving together must reach Deny.
                    os.write(self.master, b"jj")
                    time.sleep(0.13)
                    denial = self.expect("Completed", b"\r")
                    self.assertIn(b"> Deny", denial)
                    self.assertEqual(posted[2]["payload"], dict(approvalId=prompt, decision="deny"))
                    self.assertEqual(len(posted), 3)
                    self.stop(b"\x03")
                    return
                # A queued Enter cannot accept a newly highlighted choice.
                self.expect("> Allow once", b"j\r")
                self.expect("> Allow once")
                self.expect("Enter decide")
                self.assertEqual(len(posted), 2)
                fresh_enter("Completed")
                self.assertEqual(posted[2]["payload"], dict(approvalId=prompt, decision="allow"))
                done = self.expect("Enter send")
                self.assertIn(b"+return true", done)
                self.assertIn(b"Checking tests", done)
                self.assertIn(b"Fixed test", done)
                self.assertIn(b"> next", done)
                self.expect("s switch", b"\x1b")
                listing = self.expect("Enter reopen", b"l")
                self.assertIn(session["title"].encode(), listing)
                self.assertIn(sid[:8].encode(), listing)
                restored = self.expect("> next", b"\r")
                if oversized:
                    self.assertIn(b"Output truncated", restored)
                    self.assertIn((2, 100), ranges)
                    self.assertIn((2, 12), ranges)
                    self.assertIn((74, 28), ranges)
                    self.assertIn((52, 50), ranges)
                    # Never skip a gap while a draft is open. Reopen from
                    # authorized state without repeating the accepted command.
                    event("turn.completed")
                    events[-1]["seq"] += 1
                    self.expect("Reconnect and check history before retrying")
                    events[-1]["seq"] -= 1
                    self.choose(cached=True)
                    self.expect("Enter reopen", b"l")
                    recovered = self.expect("> next", b"\r")
                    self.assertIn(b"+return true", recovered)
                    self.assertEqual(len(posted), 3)
                    self.stop(b"\x03")
                    return
                self.expect("Recent tools and diff", b"\x0f")
                self.expect("+return true")
                self.expect("Esc home", b"\x1b")
                previous, cursor = len(ranges), len(events)
                self.expect("Running", b"\r")
                self.assertEqual(posted[3]["payload"]["content"][0]["text"], "next")
                self.expect("> Cancel", b"\ts")
                self.expect("Draft only", b"\x1b")
                self.assertEqual(len(posted), 4)
                self.expect("> Cancel", b"\ts")
                self.expect("> Interrupt this turn", b"j")
                fresh_enter("Interrupted")
                self.assertNotIn(b"Stop requested", self.expect("Enter send"))
                self.expect("Recent tools and diff", b"\x0f")
                self.expect("+return true")
                self.assertEqual(ranges[previous:], [(cursor, 1), (cursor+1, 1)])
                self.assertEqual(posted[4]["payload"], dict(turnId=turn))
                self.assertEqual(len(posted), 5)
                self.stop(b"\x03")
            finally:
                fixture.shutdown()
                loop.join(timeout=3)

    def native_profile_peer(self):
        # A controlled stdio peer proves TUI wiring only. It has no account or credentials.
        binary = self.root / "codex"
        binary.write_text(f"#!{sys.executable}\n" + """
import json, sys
from pathlib import Path
if sys.argv[1:] == ["--version"]:
    print("codex-cli 0.179.0")
    raise SystemExit
assert sys.argv[1:3] == ["app-server", "--stdio"]
def model(name):
    return dict(id=name,model=name,isDefault=name=="first",hidden=False,inputModalities=["text","image"],
                defaultReasoningEffort="high",
                supportedReasoningEfforts=[dict(reasoningEffort=e) for e in ["low","high"]])
def answer(method, result=None):
    frame=json.loads(input())
    assert frame["method"] == method
    if result is not None:
        print(json.dumps(dict(id=frame["id"],result=result)),flush=True)
answer("initialize",dict(userAgent="yiwocode/0.179.0"))
answer("initialized")
login = Path(__file__).with_name("login")
account = dict(type=login.read_text()) if login.exists() else None
answer("account/read",dict(account=account,requiresOpenaiAuth=True))
answer("config/read",dict(config={}))
frame=json.loads(input())
if frame["method"] == "model/list":
    assert sys.argv[1:] == ["app-server", "--stdio"]
    result=dict(data=[model("first"),model("second")])
else:
    assert frame["method"] == "thread/start"
    params=frame["params"]
    cwd=params["cwd"]
    assert Path(cwd).is_dir() and "input" not in params
    sandbox=dict(type="workspaceWrite", writableRoots=[], networkAccess=False,
                 excludeSlashTmp=True, excludeTmpdirEnvVar=True)
    thread=dict(id=Path(cwd).name, cwd=cwd, status=dict(type="idle"), ephemeral=False,
                modelProvider="openai", turns=[])
    result=dict(thread=thread, cwd=cwd, model=params["model"], modelProvider="openai",
                approvalPolicy=params["approvalPolicy"], approvalsReviewer="user", sandbox=sandbox)
    with Path(__file__).with_name("roots").open("a") as out:
        print(cwd,file=out)
print(json.dumps(dict(id=frame["id"],result=result)),flush=True)
if frame["method"] == "thread/start":
    answer("thread/name/set",{})
""")
        binary.chmod(0o700)
        self.service_settings["PATH"] = str(self.root)

    def test_managed_worktree_conversation(self):
        import fcntl
        import struct
        import termios
        import test_scripts

        def confirm_git(keys):
            for _ in range(6):
                self.expect("Review Git", keys)
                page = self.expect("Esc cancel")
                if b"y confirm Git" in page:
                    return
                self.assertIn(b"n next page", page)
                keys = b"n"
            self.fail("Git preview did not finish")

        self.run_mock = True  # Use the ordinary runtime with a synthetic stdio receiver.
        self.native_profile_peer()
        (self.root / "login").write_text("chatgpt")
        self.service_settings["PATH"] += os.pathsep + str(Path(shutil.which("git")).parent)
        project = self.project()
        repo = self.root / "projects/demo"
        git = test_scripts.git_fixture(repo)
        git("branch", "-d", "managed")
        self.start()
        self.choose()
        fcntl.ioctl(self.slave, termios.TIOCSWINSZ, struct.pack("HHHH", 24, 80, 0, 0))
        self.expect("\x1b[24;2H")
        self.expect("Enter project", b"p")
        self.expect("Enter select", b"\r")
        self.expect("Project root", b"t")
        self.expect("Enter select", b"\x1b")
        self.expect("Enter send", b"c")
        self.expect("> original", b"original")
        self.expect("Shared directory", b"\t/worktree\r")
        self.expect("> original", b"\x1b")
        self.expect("n new tree", b"\tt")
        self.expect("New branch from project HEAD", b"n")
        self.expect("Enter review branch", b"\r")
        confirm_git(b"fix/cache\r")
        self.expect("Branch created", b"y")
        confirm_git(b"\r")
        self.expect("Worktree created", b"y")
        tree, = repo.parent.glob("yiwo-*")
        self.assertEqual(git("-C", str(tree), "branch", "--show-current"), "fix/cache")
        self.assertEqual(git("branch", "--show-current"), "main")
        self.expect("New branch name", b"b")
        self.expect("Branch already exists", b"main\r")
        self.assertEqual(git("-C", str(tree), "branch", "--show-current"), "fix/cache")
        confirm_git(b"\x7f" * 4 + b"fix/worktree\r")
        self.expect("Enter review", b"\x1b")
        self.assertEqual(git("-C", str(tree), "branch", "--show-current"), "fix/cache")
        confirm_git(b"\r")
        marker = tree / "after-preview"
        marker.write_text("preserve")
        self.expect("f inspect worktree", b"y")
        self.assertEqual(marker.read_text(), "preserve")
        self.assertEqual(git("-C", str(tree), "branch", "--show-current"), "fix/cache")
        self.expect("Modified", b"f")
        self.expect("Changed or unavailable", b"b")
        marker.unlink()
        self.expect("New branch name", b"b")
        confirm_git(b"fix/worktree\r")
        self.expect("Branch renamed", b"y")
        self.assertEqual(git("-C", str(tree), "branch", "--show-current"), "fix/worktree")
        self.assertFalse(git("branch", "--list", "fix/cache"))
        (tree / "file").write_bytes(b"isolated marker\n")
        self.expect("Modified", b"f")
        self.expect("Changed or unavailable", b"b")
        self.expect("Changed or unavailable", b"r")
        self.assertEqual((tree / "file").read_bytes(), b"isolated marker\n")
        self.expect("Enter select", b"\r")
        self.expect("Enter send", b"c")
        self.assertEqual((self.root / "roots").read_text().splitlines(), [str(repo.resolve()), str(tree.resolve())])
        self.assertEqual({s["workspaceId"] for s in self.sessions()},
                         {project["workspaceId"], tree.name.removeprefix("yiwo-")})
        self.expect("> next", b"next")
        self.expect("worktree", b"\t/diff\r")
        self.expect("+isolated marker", b"\r")
        self.expect("> next", b"\x1b")
        self.expect("r remove", b"\tt")
        self.expect("In use. Keep", b"r")
        self.expect("Project root", b"k")
        self.expect("> original", b"\r")
        self.expect("n new tree", b"\tt")
        self.expect("r remove", b"j")
        self.expect("> next", b"\r")
        self.assertEqual((repo / "file").read_bytes(), b"base\n")
        git("branch", "cleanup")
        self.expect("n new tree", b"\tt")
        self.expect("New branch from project HEAD", b"n")
        confirm_git(b"j\r")
        self.expect("Worktree created", b"y")
        clean, = set(repo.parent.glob("yiwo-*")) - {tree}
        confirm_git(b"r")
        self.expect("Worktree removed", b"y")
        self.assertFalse(clean.exists())
        self.assertTrue(tree.exists())
        # Another authorized device retires the selected worktree between
        # rendering and opening. The stale row cannot open the project root.
        self.expect("New branch from project HEAD", b"n")
        confirm_git(b"j\r")
        self.expect("Worktree created", b"y")
        stale, = set(repo.parent.glob("yiwo-*")) - {tree}
        self.request(self.address, "projects/" + project["id"] + "/worktrees", 200,
                     {**self.admin, "Idempotency-Key": "other-device"},
                     dict(action="remove", branch="cleanup", expectedOid=git("rev-parse", "HEAD"),
                          workspaceId=stale.name.removeprefix("yiwo-"), confirm=True))
        self.expect("Worktree changed or unavailable", b"\r")
        self.expect("> next")
        self.assertEqual(len(self.sessions()), 2)
        self.stop(b"\x03")
        self.start()
        self.choose()
        self.expect("Switch session", b"\x10")
        self.expect("[All 1]  / fix/worktree", b"fix/worktree")
        self.expect(tree.name, b"\r")
        self.expect("Enter send")
        self.expect("Workspace files", b"\t/files\r")
        self.expect("isolated marker", b"\r")
        self.stop(b"\x03")

    def test_native_profile_replay(self):
        self.native_profile_peer()
        project = self.project()
        self.start()
        self.choose()
        self.expect("Enter project", b"p")
        self.assertIn(b"Configure Codex access on the host", self.expect("r recheck", b"\r"))
        login = self.root / "login"
        login.write_text("unrecognized")
        for key in (b"r", b"c", b"\r"):
            blocked = self.expect("r recheck", key)
            self.assertIn(b"Unsupported login", blocked)
            self.assertIn(b"Configure Codex access on the host", blocked)
            self.assertNotIn(b"create private session", blocked)
        self.assertFalse(self.sessions())
        login.write_text("chatgpt")
        profile = self.expect("Enter select", b"r")
        self.assertIn(b"first", profile)
        self.assertIn(b"text, image", profile)
        self.expect("Profile name", b"1")
        self.expect("s save profile", b"Personal\r")
        self.assertIn(b"second", self.expect("s save profile", b"\x1b[C"))
        self.assertIn(b"low", self.expect("s save profile", b"]"))
        self.after_preview("Saved.", b"s")
        self.expect("Profile name", b"2")
        self.expect("s save profile", b"Team\r")
        self.expect("s save profile", b"\x1b[D")
        self.after_preview("Saved.", b"s")
        self.expect("Enter select")
        selected = self.expect("Enter create private session", b"\r")
        self.assertIn(b"Selected", selected)
        self.assertIn(b"Nothing sent", selected)
        native = "projects/" + project["id"] + "/native"
        settings = self.request(self.address, native, 200, self.admin)[0]
        personal, team = settings["profiles"]
        self.assertEqual((personal["model"], personal["effort"]), ("second", "low"))
        self.assertEqual((team["name"], team["model"]), ("Team", "first"))
        self.request(self.address, native, 200, {**self.admin, "Idempotency-Key": "revise"},
                     dict(team, action="save", workspaceId=project["workspaceId"], name="Updated"),
                     method="PUT")
        self.expect("Profile or login changed", b"\r")
        self.expect("Updated", b"r")
        self.expect("j/k choose again")
        self.expect("j/k choose again", b"r")
        self.assertNotIn(b"Selected", self.expect("j/k choose again", b"\r"))
        self.assertIn(b"Updated", self.expect("Enter select", b"k"))
        self.after_preview("Selected", b"\r")
        self.assertFalse(self.sessions())
        self.stop()

    def test_empty_service(self):
        self.register("empty", *self.instance())
        self.start()
        self.choose()
        self.assertIn(b"Ask an administrator", self.expect("Enter project", b"p"))
        self.expect("Enter project", b"\r")
        self.expect("s switch", b"\x1b")
        self.assertIn(b"No sessions", self.expect("Enter reopen", b"l"))
        self.stop()

    def test_switch_and_replace(self):
        address, db = self.instance()
        first = self.server_process
        self.register("alpha", address, db)
        self.register("member", address, db, "member")
        self.register("beta", *self.instance())
        self.start()
        self.assertIn(b"alpha", self.choose())
        for key, text in ((b"d", b"alpha-draft"), (b"A", b"alpha-file")):
            self.assertIn(text, self.expect("s switch", key + text + b"\r"))
        self.expect("Enter choose", b"s")
        member = self.choose(b"j")
        self.assertIn(b"/member@", member)
        self.assertNotIn(b"alpha-", member)
        self.expect("Enter choose", b"s")
        self.assertNotIn(b"alpha-", self.choose(b"j"))
        self.expect("s switch", b"dbeta-draft\r")
        self.expect("Enter choose", b"s")
        home = self.choose(b"kk", cached=True)
        for value in (b"alpha-draft", b"alpha-file"):
            self.assertIn(value, home)
        self.assertNotIn(b"beta-draft", home)
        self.expect("Enter choose", b"s")
        self.assertIn(b"beta-draft", self.choose(b"jj", cached=True))
        with closing(sqlite3.connect(db)) as conn, conn:
            changed = conn.execute("UPDATE device_families SET revoked_at=strftime('%s','now') "
                                   "WHERE user_id='first' AND revoked_at IS NULL")
            self.assertEqual(changed.rowcount, 1)
        self.expect("Enter choose", b"s")
        fresh = self.choose(b"kk")
        self.assertNotIn(b"alpha-", fresh)
        self.expect("Enter choose", b"s")
        self.assertIn(b"beta-draft", self.choose(b"jj", cached=True))
        test_server.ServerTests().stop(first)
        self.instance("--listen", "%s:%s" % address)
        self.expect("Enter choose", b"s")
        refused = self.expect("Cannot connect", b"kk\r") + self.expect("Enter choose")
        self.assertFalse(b"Password" in refused or b"alpha-" in refused)
        self.stop()

    def wizard_stop(self):
        if not (self.root / "data/server.ready").exists():
            return
        subprocess.run([CLI, "server", "stop", "--data-dir", self.root / "data"],
                       env=self.env, capture_output=True, timeout=5, check=True)
        for _ in range(60):
            if not (self.root / "data/server.ready").exists():
                return
            time.sleep(.1)
        self.fail("wizard server did not stop")

    def wizard_start(self, secure=False):
        self.env.pop("YIWO_EPHEMERAL", None)
        self.env.update(YIWO_DATA_DIR=str(self.root / "data"))
        self.addCleanup(self.wizard_stop)
        self.start("Connect to a service")
        self.expect("Project directory", b"\r")
        self.expect("Project directory", b"does-not-exist\r")
        self.expect("Access", b"\r")
        if secure:
            self.expect("Private IPv4", b"2\r")
            self.expect("Start and open", b"127.0.0.1\r")
        else:
            self.expect("Start and open", b"\r")
        self.expect("New admin password: ", b"y\r")
        self.assertIn(b"15", self.expect("New admin password: ", b"too-short\r"))
        overflow = ("😀" * 129 + "\r").encode()
        self.assertNotIn(overflow[:8], self.expect("New admin password: ", overflow))
        self.expect("Confirm password: ", b"fixture-password\r")
        result = self.expect("s switch", b"fixture-password\r")
        self.assertNotIn(b"Password: ", result)
        self.assertIn(b"https://127.0.0.1:" if secure else b"http://127.0.0.1:", result)
        self.expect("register", b"p")
        self.expect("s switch", b"\x1b")
        self.stop()
        return result

    def test_first_wizard_cancel_and_protection(self):
        self.env.pop("YIWO_EPHEMERAL", None)
        self.env.update(YIWO_DATA_DIR=str(self.root / "data"))
        self.start("Connect to a service")
        self.expect("Project directory", b"1\r")
        self.expect("Project directory", os.fsencode(self.root / "client") + b"\r")
        self.expect("Access", b"\r")
        self.expect("Private IPv4", b"2\r")
        self.expect("Private IPv4", b"0.0.0.0\r")
        self.expect("Start and open", b"127.0.0.1\r")
        os.write(self.master, b"n\r")
        self.assertEqual(self.client.wait(timeout=5), 0)
        self.assertFalse(any(self.root.glob("data*")))
        self.assertFalse((self.root / "client/connections.json").exists())

    def test_first_wizard(self):
        import socket
        with socket.socket() as busy:
            busy.bind(("127.0.0.1", 0))
            self.env.update(YIWO_LISTEN="127.0.0.1:%d" % busy.getsockname()[1])
            self.wizard_start()
        record = self.root / "client/connections.json"
        saved = record.read_bytes()
        self.assertTrue((self.root / "data-projects").is_dir())
        self.start("s switch", args=("setup",))
        self.stop()
        self.wizard_stop()
        self.start("Start and open", args=("setup",))
        self.expect("s switch", b"y\r")
        self.stop()
        self.assertEqual(saved, record.read_bytes())
        self.start("s switch")
        self.stop()

    def test_first_wizard_tls(self):
        result = self.wizard_start(True)
        self.assertIn(b"ca.pem", result)
        keys = self.root / "data-keys"
        self.assertEqual((keys / "server.key").stat().st_mode & 0o777, 0o600)
        self.assertFalse((keys / "ca.key").exists())
        self.assertNotIn(b"PRIVATE KEY", (keys / "connect.json").read_bytes())
        self.env.update(YIWO_CLIENT_DIR=str(self.root / "other"),
                        YIWO_DATA_DIR=str(self.root / "different"))
        self.start("Connect to a service")
        self.expect("URL or trusted", b"2\r")
        self.expect("Account [admin]", os.fsencode(keys / "connect.json") + b"\r")
        self.expect("Save and select", b"\r")
        self.expect("Password: ", b"y\r")
        self.expect("s switch", b"fixture-password\r")
        self.stop()

        before = (self.root / "other/connections.json").read_bytes()
        self.start("Account [admin]", args=("connect", keys / "connect.json"))
        self.expect("s switch", b"\r")
        self.stop()
        self.assertEqual(before, (self.root / "other/connections.json").read_bytes())
        self.start("Account [admin]", args=("connect", keys / "connect.json"))
        self.expect("Save connection?", b"second\r")
        self.expect("Password: ", b"y\r")
        self.client.terminate()
        self.client.wait(timeout=5)
        listing = subprocess.check_output([CLI, "list"], env=self.env, timeout=5)
        self.assertIn(b"* remote ", listing)
        self.assertIn(b" remote-2 ", listing)

    def test_add_trusted_service_from_workbench(self):
        self.wizard_start(True)
        record = self.root / "data-keys/connect.json"
        self.env.update(YIWO_CLIENT_DIR=str(self.root / "other"))
        self.register("dev", *self.instance())
        self.start()
        for cancel in [True, False]:
            self.expect("Local file", b"n")
            self.expect("Account", b"\x1b[200~" + os.fsencode(record) + b"\x1b[201~\r")
            preview = self.expect("Enter save and sign in", b"admin\r")
            self.assertIn(b"/admin@https://", preview)
            if cancel:
                self.expect("Enter choose", b"\x1b")
                directory = json.loads((self.root / "other/connections.json").read_text())
                self.assertEqual(len(directory["connections"]), 1)
        self.after_preview("Password: ", b"\r")
        self.assertIn(b"service-1", self.expect("s switch", b"fixture-password\r"))
        self.stop()

    def test_first_wizard_protect_existing(self):
        self.wizard_start()
        self.start("Existing background setup", args=("setup", "--service"))
        self.assertNotEqual(self.client.wait(timeout=5), 0)
        self.env.update(YIWO_CLIENT_DIR=str(self.root / "empty"))
        self.start("Save and select", args=("setup",))
        os.write(self.master, b"n\r")
        self.client.wait(timeout=5)
        self.assertFalse((self.root / "empty/connections.json").exists())
        self.assertTrue((self.root / "data/server.ready").is_file())
        self.wizard_stop()
        db = self.root / "data/yiwocode.sqlite3"
        profile = self.root / "data/wizard.json"
        key = self.root / "data-keys/factor.key"
        before = [hashlib.sha256(p.read_bytes()).digest() for p in (profile, key, db)]
        db.rename(self.root / "backup")
        self.start("original", args=("setup",))
        self.assertNotEqual(self.client.wait(timeout=5), 0)
        self.assertFalse(db.exists())
        (self.root / "backup").rename(db)
        profile.rename(self.root / "saved")
        (self.root / "data-keys").rename(self.root / "old-keys")
        self.start("original", args=("setup",))
        self.assertNotEqual(self.client.wait(timeout=5), 0)
        self.assertFalse((self.root / "data-keys").exists())
        self.assertFalse(profile.exists())
        (self.root / "saved").rename(profile)
        (self.root / "old-keys").rename(self.root / "data-keys")
        self.assertEqual(before, [hashlib.sha256(p.read_bytes()).digest() for p in (profile, key, db)])

    def test_first_wizard_launch_failure(self):
        self.env.pop("YIWO_EPHEMERAL", None)
        self.env.update(YIWO_DATA_DIR=str(self.root / "data"))
        self.addCleanup(self.wizard_stop)
        self.register("local", *self.instance())
        self.start("Project directory", args=("setup",))
        self.expect("Access", b"\r")
        self.expect("Start and open", b"\r")
        self.expect("New admin password: ", b"y\r")
        self.expect("Confirm password: ", b"fixture-password\r")
        os.write(self.master, b"fixture-password\r")
        self.assertNotEqual(self.client.wait(timeout=8), 0)
        status = subprocess.check_output([CLI, "server", "status"], env=self.env, timeout=5)
        self.assertEqual(json.loads(status), {"state": "stopped"})
        self.assertIsNone(self.server_process.poll())

    def test_local_setup_reuses_instance_and_connection(self):
        address, db = self.instance()
        self.env["YIWO_DATA_DIR"] = str(db.parent)
        self.start("HTTP %s:%s OK" % address, args=("setup",))
        self.expect("Save and select")
        self.expect("Connection saved", b"y\r")
        self.assertEqual(self.client.wait(timeout=5), 0)
        record = self.root / "client" / "connections.json"
        saved = record.read_bytes()
        self.start("yiwo connect local", args=("setup",))
        self.assertEqual(self.client.wait(timeout=5), 0)
        self.assertEqual(saved, record.read_bytes())
        self.start("HTTP %s:%s OK" % address,
                   args=("server", "status", "--data-dir", str(db.parent)))
        self.assertEqual(self.client.wait(timeout=5), 0)

    def test_local_shortcut_before_first_save(self):
        _, db = self.instance()
        self.env["YIWO_DATA_DIR"] = str(db.parent)
        self.start("Save and select", args=("connect", "local"))
        self.expect("Connection saved", b"y\r")
        self.expect("y confirm")
        self.expect("Enter choose", b"\x1b")
        self.stop()

    def test_local_alias_with_config_only(self):
        address, db = self.instance()
        cfg = self.root / "instance.toml"
        self.env.pop("YIWO_DATA_DIR", None)
        self.env.update(HOME=str(db.parent.parent), YIWO_CONFIG=str(cfg))
        cfg.write_text('[server]\ndata_dir = "~/'+db.parent.name+'"\n')
        self.register("home", address, db)
        record = self.root / "client" / "connections.json"
        saved = record.read_bytes()
        self.start("y confirm", args=("connect", "local"))
        self.expect("Enter choose", b"\x1b")
        self.stop()
        self.assertEqual(saved, record.read_bytes())

    def test_local_alias_address_changed(self):
        (host, port), db = self.instance()
        self.env["YIWO_DATA_DIR"] = str(db.parent)
        self.register("home", (host, 1 if port != 1 else 2), db)
        self.start("Service identity mismatch", args=("connect", "local"))
        self.assertEqual(self.client.wait(timeout=5), 3)

    def test_local_setup_intervening_selection(self):
        work, database = self.instance()
        server = self.register("work", work, database)
        _, db = self.instance()
        self.env["YIWO_DATA_DIR"] = str(db.parent)
        self.start("Save and select", args=("setup",))
        identity = f"{server}/admin@{work[0]}:{work[1]}"
        subprocess.run([CLI, "connection", "use", "work", "--confirm", identity],
                       env=self.env, capture_output=True, check=True, timeout=5)
        self.expect("Connection not saved", b"y\r")
        self.assertEqual(self.client.wait(timeout=5), 4)
        listing = subprocess.check_output([CLI, "list"], env=self.env, timeout=4)
        self.assertIn(b"* work ", listing)
        self.assertNotIn(b" local ", listing)

    def test_local_setup_keeps_other_default(self):
        work, database = self.instance()
        server = self.register("work", work, database)
        identity = f"{server}/admin@{work[0]}:{work[1]}"
        subprocess.run([CLI, "connection", "use", "work", "--confirm", identity],
                       env=self.env, capture_output=True, check=True, timeout=5)
        _, db = self.instance()
        self.env["YIWO_DATA_DIR"] = str(db.parent)
        self.start("Save connection?", args=("setup",))
        self.expect("Connection saved", b"y\r")
        self.assertEqual(self.client.wait(timeout=5), 0)
        self.assertIn(b"* work ", subprocess.check_output([CLI, "list"], env=self.env, timeout=4))

    def test_no_redirect_and_cancel(self):
        self.register("home", *self.instance())
        result = subprocess.run([CLI], env=self.env, capture_output=True, input=b"", timeout=4)
        self.assertEqual(result.returncode, 2)
        self.assertFalse(result.stdout)
        self.start()
        self.expect("y confirm", b"\r")
        self.expect("Password: ", b"y")
        self.client.terminate()
        self.stop(b"")


if __name__ == "__main__":
    test_server.SERVER = Path(sys.argv.pop(1)).resolve()
    CLI = test_server.SERVER.with_name("yiwo" + test_server.SERVER.suffix)
    unittest.main()
