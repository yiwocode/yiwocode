"""Drive the full-screen client on disposable loopback identities."""

from contextlib import closing
import os
from pathlib import Path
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
        self.env = dict(os.environ, YIWO_CLIENT_DIR=str(self.root / "client"))

    def register(self, name, address, db, account="admin"):
        with closing(sqlite3.connect(db)) as conn:
            server = conn.execute("SELECT server_id FROM server_meta").fetchone()[0]
        subprocess.run([CLI, "connection", "add", name, "http://%s:%s" % address, server, account],
                       env=self.env, timeout=5, capture_output=True, check=True)
        return server

    def start(self):
        import fcntl
        import pty
        import struct
        import termios

        def control():
            os.setsid()
            fcntl.ioctl(0, termios.TIOCSCTTY, 0)

        self.master, self.slave = pty.openpty()
        for fd in (self.master, self.slave):
            self.addCleanup(os.close, fd)
        fcntl.ioctl(self.slave, termios.TIOCSWINSZ, struct.pack("HHHH", 32, 114, 0, 0))
        self.original = termios.tcgetattr(self.slave)
        self.client = subprocess.Popen([CLI], env=self.env, preexec_fn=control,
                                       stdin=self.slave, stdout=self.slave, stderr=self.slave)

        def cleanup():
            if self.client.poll() is None:
                self.client.kill()
            self.client.wait(timeout=5)

        self.addCleanup(cleanup)
        self.pending = b""
        self.expect("Enter choose")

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
                self.assertFalse(b"fixture-password" in self.pending)
        before, _, self.pending = self.pending.partition(marker)
        return before

    def choose(self, movement=b"", cached=False):
        self.expect("y confirm", movement + b"\r")
        keys = b"y"
        if not cached:
            self.expect("Password: ", keys)
            keys = b"fixture-password\r"
        return self.expect("s switch", keys)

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
        self.expect("Enter workspace", b"\r")
        self.assertIn(b"deterministic", self.expect("Enter profile", b"\r"))

    def create(self):
        self.expect("y create private", b"\r")
        screen = self.expect("Esc home   q disconnect", b"y")
        session, = self.sessions()
        self.assertIn(session["id"].encode(), screen)
        self.assertIn(b"mock", screen)
        return session["id"]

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
        for key, text in ((b"d", b"alpha-draft"), (b"a", b"alpha-file")):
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
        self.expect("y confirm", b"kk\r")
        refused = self.expect("Enter choose", b"y")
        self.assertIn(b"Cannot connect", refused)
        self.assertFalse(b"Password" in refused or b"alpha-" in refused)
        self.stop()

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
    test_server.SERVER = Path(sys.argv.pop(1))
    CLI = test_server.SERVER.with_name("yiwo" + test_server.SERVER.suffix)
    unittest.main()
