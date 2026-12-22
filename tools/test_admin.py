"""Local host maintenance on isolated terminals and disposable databases."""

from contextlib import closing
import json
import os
from pathlib import Path
import signal
import sqlite3
import subprocess
import sys
import tempfile
import time
import unittest

if os.name == "posix":
    import pty
    import select
    import termios


class AdminTests(unittest.TestCase):
    def setUp(self):
        tmp = tempfile.TemporaryDirectory(dir=os.environ["TMP"])
        self.addCleanup(tmp.cleanup)
        self.data = Path(tmp.name) / "private data"
        self.db = self.data / "yiwocode.sqlite3"
        self.env = {k: v for k, v in os.environ.items() if not k.upper().startswith("YIWO_")}
        self.env["YIWO_DATA_DIR"] = str(self.data)

    def test_setup_requires_terminal_before_creating_data(self):
        result = subprocess.run([ADMIN, "setup"], input=b"y\n", capture_output=True,
                                env=self.env, timeout=5)
        self.assertEqual(result.returncode, 2)
        self.assertFalse(self.data.exists())

    def test_no_remote_or_redirected_setup(self):
        for args in (["--server", "https://secret.invalid"], ["--password", "secret"], []):
            result = subprocess.run([ADMIN, "admin", "init", *args], input=b"secret\n",
                                    capture_output=True, env=self.env, timeout=5)
            self.assertNotEqual(result.returncode, 0)
            self.assertFalse(bool(result.stdout))
            self.assertFalse(b"secret" in result.stderr)
            expected = "unknown option" if args else "terminal"
            self.assertTrue(expected in json.loads(result.stderr)["error"])
            self.assertFalse(self.db.exists())

    def terminal(self, *args, command="init"):
        import terminal_fixture

        master, slave = pty.openpty()
        self.addCleanup(os.close, master)
        self.addCleanup(os.close, slave)
        proc = terminal_fixture.spawn([ADMIN, "admin", command, *args], env=self.env,
                                stdin=slave, stdout=subprocess.PIPE, stderr=subprocess.PIPE)
        self.addCleanup(terminal_fixture.release, proc)
        proc.check_terminal = terminal_fixture.reject_marker(b"secret")
        terminal_fixture.drain(proc, master, proc.check_terminal)

        def cleanup():
            if proc.poll() is None:
                proc.kill()
            proc.communicate(timeout=5)

        self.addCleanup(cleanup)
        return proc, master, slave

    def answer(self, terminal, prompt, secret):
        proc, master, slave = terminal
        deadline = time.monotonic() + 8
        output = b""
        while prompt not in output:
            if proc.poll() is not None:
                self.fail("Process exited before prompting")
            if time.monotonic() >= deadline:
                self.fail("Missing prompt or echo still enabled")
            if select.select([master], [], [], 0.01)[0]:
                block = os.read(master, 4096)
                proc.check_terminal(block)
                output += block
        self.assertFalse(b"secret" in output)
        self.assertFalse(termios.tcgetattr(slave)[3] & termios.ECHO)
        if secret is not None:
            os.write(master, secret + b"\n")

    def finish(self, terminal, success, event="admin_initialized"):
        proc, master, slave = terminal
        out, err = proc.communicate(timeout=15)
        self.assertEqual(proc.returncode, 0 if success else 1)
        self.assertTrue(termios.tcgetattr(slave)[3] & termios.ECHO)
        while select.select([master], [], [], 0)[0]:
            proc.check_terminal(os.read(master, 4096))
        self.assertFalse(b"secret" in out + err)
        if success:
            self.assertFalse(bool(err))
            self.assertTrue(json.loads(out) == {"event": event})
        else:
            self.assertFalse(bool(out))
            return json.loads(err)["error"]

    @unittest.skipUnless(os.name == "posix", "Requires a controlling Unix terminal")
    def test_reject_flags_on_terminal(self):
        for args in (["--password", "secret"], ["--server", "https://secret.invalid"]):
            self.assertTrue("unknown option" in self.finish(self.terminal(*args), False))
        self.assertFalse(self.db.exists())

    @unittest.skipUnless(os.name == "posix", "Requires a controlling Unix terminal")
    def test_reject_control_without_changing_password(self):
        terminal = self.terminal()
        self.answer(terminal, b"New admin password:", b"private\tsecret-fixture")
        self.answer(terminal, b"Confirm password:", b"privatesecret-fixture")
        self.assertTrue("admin:" in self.finish(terminal, False))
        with closing(sqlite3.connect(self.db)) as db:
            self.assertEqual(db.execute("SELECT count(*) FROM users").fetchone(), (0,))

    @unittest.skipUnless(os.name == "posix", "Requires a controlling Unix terminal")
    def test_interruption_restores_terminal(self):
        for sig in (signal.SIGINT, signal.SIGTERM, signal.SIGHUP):
            terminal = self.terminal()
            self.answer(terminal, b"New admin password:", b"private-secret-fixture")
            self.answer(terminal, b"Confirm password:", None)
            terminal[0].send_signal(sig)
            self.assertTrue("admin:" in self.finish(terminal, False))
            with closing(sqlite3.connect(self.db)) as db:
                self.assertEqual(db.execute("SELECT count(*) FROM users").fetchone(), (0,))

    @unittest.skipUnless(os.name == "posix", "Requires a controlling Unix terminal")
    def test_owner_race_repeat_and_audit(self):
        first = self.terminal()
        marker = b"private-secret-fixture"
        self.answer(first, b"New admin password:", marker)
        # The prompt is a barrier. The first owner still holds the lock.
        self.assertTrue("locked" in self.finish(self.terminal(), False))
        self.answer(first, b"Confirm password:", marker)
        self.finish(first, True)

        def account():
            with closing(sqlite3.connect(self.db)) as db:
                [(user, name, role, verifier, version)] = db.execute("SELECT * FROM users")
                self.assertEqual((name, role, version), ("admin", "Admin", 1))
                self.assertEqual(db.execute(
                    "SELECT temporary_until, consumed_at, disabled, enroll_required "
                    "FROM password_policy WHERE user_id=?", (user,)
                ).fetchall(), [(None, None, 0, 0)])
                self.assertTrue(verifier.startswith("$argon2id$v=19$m=19456,t=2,p=1$"))
                self.assertEqual(db.execute("SELECT created_user_id FROM bootstrap_audit "
                                            "WHERE result='created'").fetchall(), [(user,)])
                return verifier

        initial = account()
        self.assertTrue("already initialized" in self.finish(self.terminal(), False))
        self.assertTrue(account() == initial)
        with closing(sqlite3.connect(self.db)) as db:
            self.assertEqual(db.execute("SELECT result FROM bootstrap_audit ORDER BY rowid").fetchall(),
                             [("created",), ("denied",)])
            self.assertEqual(db.execute("PRAGMA foreign_key_check").fetchall(), [])
        for file in self.data.iterdir():
            self.assertFalse(marker in file.read_bytes())

    @unittest.skipUnless(os.name == "posix", "Requires a controlling Unix terminal")
    def test_invalid_password_and_permissions(self):
        for first, second in [(b"", b""), (b"short", b"short"),
                              (b"long-secret-fixture", b"secret-mismatch")]:
            terminal = self.terminal()
            self.answer(terminal, b"New admin password:", first)
            self.answer(terminal, b"Confirm password:", second)
            self.assertTrue("admin:" in self.finish(terminal, False))
            with closing(sqlite3.connect(self.db)) as db:
                self.assertEqual(db.execute("SELECT count(*) FROM users").fetchone(), (0,))
        terminal = self.terminal()
        marker = b"private-secret-fixture"
        self.answer(terminal, b"New admin password:", marker)
        self.data.chmod(0o755)
        self.answer(terminal, b"Confirm password:", marker)
        self.assertTrue("ownership" in self.finish(terminal, False))
        with closing(sqlite3.connect(self.db)) as db:
            self.assertEqual(db.execute("SELECT count(*) FROM users").fetchone(), (0,))
        self.assertTrue("private" in self.finish(self.terminal(), False))

    def test_no_remote_or_redirected_recovery(self):
        for args in (["--server", "https://secret.invalid"], ["--password", "secret"], []):
            result = subprocess.run([ADMIN, "admin", "recover", *args], input=b"secret\n",
                                    capture_output=True, env=self.env, timeout=5)
            self.assertNotEqual(result.returncode, 0)
            self.assertFalse(result.stdout or b"secret" in result.stderr)
            self.assertIn("unknown option" if args else "terminal", json.loads(result.stderr)["error"])
            self.assertFalse(self.db.exists())

    def set_password(self, command, password, success=True):
        terminal = self.terminal(command=command)
        self.answer(terminal, b"New admin password:", password)
        self.answer(terminal, b"Confirm password:", password)
        event = "admin_recovered" if command == "recover" else "admin_initialized"
        return self.finish(terminal, success, event)

    @unittest.skipUnless(os.name == "posix", "Requires a controlling Unix terminal")
    def test_recovery_is_local_and_cannot_restore_revoked_authority(self):
        self.assertTrue(self.finish(self.terminal(command="recover"), False))
        self.assertFalse(self.db.exists())
        original = b"secret-original-fixture"
        new = b"secret-replaced-fixture"
        self.set_password("init", original)
        with closing(sqlite3.connect(self.db)) as db:
            before = db.execute("SELECT user_id,password_hash FROM users").fetchone()
        self.assertIn("denied", self.set_password("recover", original, False))
        terminal = self.terminal(command="recover")
        self.answer(terminal, b"New admin password:", new)
        self.assertIn("locked", self.finish(self.terminal(command="recover"), False))
        self.data.chmod(0o755)
        self.answer(terminal, b"Confirm password:", new)
        self.assertIn("ownership", self.finish(terminal, False))
        self.assertIn("private", self.finish(self.terminal(command="recover"), False))
        self.data.chmod(0o700)
        with closing(sqlite3.connect(self.db)) as db:
            self.assertTrue(before == db.execute("SELECT user_id,password_hash FROM users").fetchone())
            db.execute("UPDATE password_policy SET disabled=1")
            db.commit()
        self.assertIn("denied", self.finish(self.terminal(command="recover"), False))
        with closing(sqlite3.connect(self.db)) as db:
            self.assertEqual(db.execute("SELECT disabled FROM password_policy").fetchone(), (1,))
            db.execute("UPDATE password_policy SET disabled=0")
            db.execute("UPDATE users SET role='Member'")
            db.commit()
        self.assertIn("denied", self.finish(self.terminal(command="recover"), False))
        with closing(sqlite3.connect(self.db)) as db:
            self.assertEqual(db.execute("SELECT role FROM users").fetchone(), ("Member",))
            db.execute("UPDATE users SET role='Admin'")
            db.commit()
        self.set_password("recover", new)
        with closing(sqlite3.connect(self.db)) as db:
            user, verifier, version = db.execute(
                "SELECT user_id,password_hash,credential_version FROM users").fetchone()
            self.assertTrue(user == before[0] and verifier != before[1] and version == 2)
            self.assertEqual(db.execute("SELECT outcome FROM recovery_audit ORDER BY rowid").fetchall(),
                             [("denied",), ("denied",), ("denied",), ("success",)])
            self.assertEqual(db.execute("SELECT user_id FROM recovery_audit WHERE outcome='success'").fetchone(), (user,))
            self.assertEqual(db.execute("PRAGMA foreign_key_check").fetchall(), [])
        for file in self.data.iterdir():
            self.assertFalse(original in file.read_bytes() or new in file.read_bytes())


if __name__ == "__main__":
    ADMIN = Path(sys.argv.pop(1)).resolve()
    unittest.main()
