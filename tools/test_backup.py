"""Online backup using a disposable service and coordinated WAL writers."""

from contextlib import closing
import hashlib
import json
import os
from pathlib import Path
import shutil
import sqlite3
import subprocess
import sys
import time
import unittest

import test_server
import test_subscriptions


class BackupTests(unittest.TestCase):
    base = test_subscriptions.SubscriptionTests
    instance = base.instance
    login = base.login
    membership = base.membership
    register = base.register
    request = base.request

    def setUp(self):
        self.base.setUp(self)
        self.request(self.address, self.path, 202, self.member, self.command)
        self.folder = self.db.parent / "backups"
        self.args = [test_server.SERVER.with_name("yiwo" + test_server.SERVER.suffix),
                     "server", "backup", "--data-dir", self.db.parent]
        self.temp = self.db.parent / "temporary"
        self.temp.write_bytes(b"private-temp-marker")
        self.db_writer = sqlite3.connect(self.db)
        self.addCleanup(self.db_writer.close)
        self.db_writer.execute("PRAGMA foreign_keys=ON")
        self.append(2)

    def append(self, seq, size=1024):
        db = self.db_writer
        data = bytes([seq % 256]) * size
        with db:
            db.execute("INSERT INTO events SELECT session_id,?,command_id,turn_id,'item',"
                       "recorded_at,'message.delta',revision,? FROM events WHERE seq=1",
                       (seq, json.dumps(dict(text="fixture"))))
            db.execute("UPDATE sessions SET last_seq=?", (seq,))
            db.execute("INSERT INTO attachments SELECT ?,session_id,server_id,user_id,device_id,?,"
                       "recorded_at,'sample.bin','application/octet-stream',?,?,? FROM commands",
                       (f"{seq:032x}", seq.to_bytes(32), size, hashlib.sha256(data).digest(), data))

    def start_backup(self):
        return subprocess.Popen(self.args, stdout=subprocess.PIPE, stderr=subprocess.PIPE,
                                stdin=subprocess.DEVNULL)

    def finish_backup(self, proc):
        out, err = proc.communicate(timeout=30)
        self.assertEqual(proc.returncode, 0, err)
        self.assertFalse(err)
        self.assertFalse(b"fixture" in out or b"private" in out)
        receipt = json.loads(out)
        self.assertRegex(receipt["id"], r"^[0-9a-f]{32}$")
        target = self.folder / (receipt["id"] + ".sqlite3")
        self.assertEqual(hashlib.sha256(target.read_bytes()).hexdigest(), receipt["sha256"])
        return target, receipt

    def denied(self):
        result = subprocess.run(self.args, capture_output=True, timeout=30)
        self.assertNotEqual(result.returncode, 0)
        self.assertFalse(result.stdout or b"sample.bin" in result.stderr or b"fixture" in result.stderr)
        self.assertIn("error", json.loads(result.stderr))

    @unittest.skipUnless(os.name == "posix", "requires POSIX permissions")
    def test_backup_directory(self):
        self.folder.mkdir(mode=0o700)
        self.folder.chmod(0o755)
        self.denied()
        self.assertFalse(list(self.folder.iterdir()))
        self.folder.rmdir()
        self.folder.symlink_to(self.parent, target_is_directory=True)
        self.denied()
        self.assertEqual(list(self.parent.iterdir()), [self.parent / "timeline"])

    @unittest.skipUnless(os.name == "posix", "requires process suspension")
    def test_backup_shutdown(self):
        import signal
        import threading

        for seq in range(3, 131):
            self.append(seq, 262144)
        self.db_writer.close()
        self.assertGreater(Path(str(self.db) + "-wal").stat().st_size, 0)
        with self.start_backup() as proc:
            end = time.monotonic() + 10
            while not any(p.stat().st_size > 0 for p in self.folder.glob("*.partial")):
                self.assertLess(time.monotonic(), end)
                self.assertIsNone(proc.poll())
                time.sleep(0.001)
            proc.send_signal(signal.SIGSTOP)
            resume = threading.Timer(0.4, proc.send_signal, args=(signal.SIGCONT,))
            resume.start()
            try:
                address = self.restart("--project-root", self.parent)
            finally:
                resume.join()
            _, receipt = self.finish_backup(proc)
        self.assertEqual(receipt["events"], 130)
        self.assertEqual(receipt["objects"], 129)
        self.request(address, "sessions", 200, self.login(address, "member"))

    def test_backup_gap(self):
        with self.db_writer as db:
            db.execute("UPDATE sessions SET last_seq=3")
        self.denied()
        self.assertFalse(list(self.folder.iterdir()))

    def test_backup_online(self):
        for seq in range(3, 35):
            self.append(seq, 262144)
        with self.start_backup() as proc:
            end = time.monotonic() + 30
            seq = 34
            while proc.poll() is None and seq < 500 and time.monotonic() < end:
                seq += 1
                self.append(seq)
                time.sleep(0.002)
            backup, receipt = self.finish_backup(proc)
        self.assertEqual(list(self.folder.iterdir()), [backup])
        if os.name == "posix":
            self.assertEqual(backup.stat().st_mode & 0o777, 0o600)
            self.assertEqual(self.folder.stat().st_mode & 0o777, 0o700)
        self.assertGreater(seq, 34)
        # Reconcile an independent copy, with no access to source sidecars.
        copy = self.parent.parent / "isolated.sqlite3"
        shutil.copyfile(backup, copy)
        raw = copy.read_bytes()
        for marker in [self.temp.read_bytes(), b"fixture-password", self.member["Authorization"].split()[1].encode(),
                       self.db_writer.execute("SELECT password_hash FROM users LIMIT 1").fetchone()[0].encode(),
                       self.db_writer.execute("SELECT access_digest FROM device_tokens LIMIT 1").fetchone()[0]]:
            self.assertFalse(marker in raw)
        with closing(sqlite3.connect(copy)) as db:
            self.assertEqual(db.execute("PRAGMA integrity_check").fetchall(), [("ok",)])
            self.assertFalse(db.execute("PRAGMA foreign_key_check").fetchall())
            high, = db.execute("SELECT last_seq FROM sessions").fetchone()
            self.assertTrue(34 <= high < seq)
            self.assertEqual(db.execute("SELECT id,product,events,objects FROM backup_manifest").fetchone(),
                             (receipt["id"], receipt["version"], high, high - 1))
            self.assertEqual(db.execute("SELECT server_id,schema_version FROM server_meta").fetchone(),
                             (receipt["serverId"], receipt["schema"]))
            self.assertEqual(receipt["events"], high)
            self.assertEqual(receipt["objects"], high - 1)
            self.assertEqual([r[0] for r in db.execute("SELECT seq FROM events ORDER BY seq")],
                             list(range(1, high + 1)))
            for i, (key, size, digest, body) in enumerate(db.execute(
                    "SELECT attachment_id,size,sha256,content FROM attachments ORDER BY attachment_id"), 2):
                self.assertEqual(key, f"{i:032x}")
                self.assertEqual(len(body), size)
                self.assertEqual(hashlib.sha256(body).digest(), digest)
            self.assertEqual(db.execute("SELECT count(*) FROM attachments").fetchone(), (high - 1,))
            for table in ("device_tokens", "recent_auth", "mfa_recovery", "mfa_challenges", "git_previews"):
                self.assertEqual(db.execute(f"SELECT count(*) FROM {table}").fetchone(), (0,))
            self.assertEqual(db.execute("SELECT count(*) FROM native_leases WHERE holder IS NOT NULL").fetchone(), (0,))
            self.assertNotEqual(db.execute("PRAGMA application_id").fetchone(), (0x5949574F,))
        self.request(self.address, "sessions", 200, self.member)
        self.assertTrue(self.temp.exists())
        self.assertEqual(self.db_writer.execute("SELECT last_seq FROM sessions").fetchone(), (seq,))

    def test_backup_interruption_and_invalid_digest(self):
        with self.start_backup() as proc:
            good, receipt = self.finish_backup(proc)
        for seq in range(3, 67):
            self.append(seq, 262144)
        with self.start_backup() as proc:
            end = time.monotonic() + 10
            while not any(p.stat().st_size > 0 for p in self.folder.glob("*.partial")):
                self.assertLess(time.monotonic(), end)
                self.assertIsNone(proc.poll())
                time.sleep(0.001)
            proc.kill()
            proc.communicate(timeout=5)
            self.assertNotEqual(proc.returncode, 0)
        self.assertEqual(list(self.folder.glob("*.sqlite3")), [good])
        with self.db_writer as db:
            db.execute("INSERT INTO attachments SELECT lower(hex(randomblob(16))),session_id,server_id,"
                       "user_id,device_id,randomblob(32),recorded_at,name,media_type,size,zeroblob(32),"
                       "content FROM attachments LIMIT 1")
        self.denied()
        self.assertEqual(list(self.folder.glob("*.sqlite3")), [good])
        self.assertEqual(hashlib.sha256(good.read_bytes()).hexdigest(), receipt["sha256"])


if __name__ == "__main__":
    test_server.SERVER = Path(sys.argv.pop(1)).resolve()
    unittest.main()
