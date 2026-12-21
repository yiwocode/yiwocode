"""Closed-root restore using private disposable databases and independent receipts."""

from contextlib import closing
import hashlib
import json
import os
from pathlib import Path
import shutil
import sqlite3
import subprocess
import sys
import unittest

import test_backup
import test_cli_auth
import test_server


class Restore:
    def restore(self, source, receipt, mode="recover", key=None, denied=False):
        dest = self.db.parent.parent / "targets"
        dest.mkdir(mode=0o700, exist_ok=True)
        previous = set(dest.iterdir())
        cmd = [CLI, "server", "restore", "--backup", source, "--sha256", receipt["sha256"],
               "--into", dest, "--mode", mode]
        if key:
            cmd += ["--mfa-key-file", key]
        proc = subprocess.run(cmd, capture_output=True, timeout=20)
        self.assertFalse(b"fixture" in proc.stderr + proc.stdout or str(dest).encode() in proc.stderr + proc.stdout)
        if denied:
            self.assertNotEqual(proc.returncode, 0)
            self.assertFalse(proc.stdout)
            self.assertIn("error", json.loads(proc.stderr))
            self.assertEqual(set(dest.iterdir()), previous)
            return
        self.assertEqual(proc.returncode, 0, proc.stderr)
        self.assertFalse(proc.stderr)
        saved = json.loads(proc.stdout)
        self.assertRegex(saved["epoch"], r"^[0-9a-f]{32}$")
        self.assertEqual(saved["mode"], mode)
        self.assertEqual(saved["state"], "isolated")
        root = dest / ("restore-" + saved["epoch"])
        self.assertEqual(set(dest.iterdir()) - previous, {root})
        if os.name == "posix":
            self.assertEqual(root.stat().st_mode & 0o777, 0o700)
        db = root / "yiwocode.sqlite3"
        with closing(sqlite3.connect(db)) as check:
            self.assertEqual(check.execute("SELECT server_id FROM server_meta").fetchone(),
                             (saved["serverId"],))
            self.assertEqual(check.execute("SELECT epoch,mode,source_id FROM restore_state").fetchone(),
                             (saved["epoch"], mode, receipt["serverId"]))
            self.assertFalse(check.execute("SELECT 1 FROM password_policy WHERE disabled=0").fetchone())
            self.assertFalse(check.execute("SELECT 1 FROM device_tokens").fetchone())
            self.assertFalse(check.execute("PRAGMA foreign_key_check").fetchall())
            self.assertEqual(check.execute("SELECT count(*) FROM attachments").fetchone(), (receipt["objects"],))
        # An ordinary service cannot open a listener or accept even a previously
        # issued ticket. The isolated data must remain unchanged on disk.
        before = hashlib.sha256(db.read_bytes()).digest()
        failed = subprocess.run([test_server.SERVER, "--data-dir", root, "--listen", "127.0.0.1:0"],
                                env={k:v for k,v in os.environ.items() if not k.startswith("YIWO_")},
                                capture_output=True, timeout=8)
        self.assertNotEqual(failed.returncode, 0)
        self.assertFalse(failed.stdout)
        self.assertIn("invalid identity", json.loads(failed.stderr)["error"])
        self.assertEqual(hashlib.sha256(db.read_bytes()).digest(), before)
        return saved, db


class RestoreTests(Restore, unittest.TestCase):
    base = test_backup.BackupTests.base
    instance = base.instance
    login = base.login
    membership = base.membership
    register = base.register
    request = base.request
    ticket = base.ticket
    append = test_backup.BackupTests.append

    def setUp(self):
        test_backup.BackupTests.setUp(self)
        self.ticket_value = self.ticket(self.member)
        with test_backup.BackupTests.start_backup(self) as proc:
            self.source, self.receipt = test_backup.BackupTests.finish_backup(self, proc)

    def test_restore_identities(self):
        epochs = set()
        for mode in ("recover", "recover", "clone"):
            saved, db = self.restore(self.source, self.receipt, mode)
            self.assertNotIn(saved["epoch"], epochs)
            epochs.add(saved["epoch"])
            self.assertEqual(saved["serverId"] == self.receipt["serverId"], mode == "recover")
            contents = db.read_bytes()
            self.assertFalse(self.ticket_value.encode() in contents)
            self.assertFalse(hashlib.sha256(self.ticket_value.encode()).digest() in contents)
        self.assertEqual(hashlib.sha256(self.source.read_bytes()).hexdigest(), self.receipt["sha256"])
        self.request(self.address, "sessions", 200, self.member)

    def test_restore_receipt(self):
        digest = self.receipt["sha256"]
        wrong = ("0" if digest[0] != "0" else "1") + digest[1:]
        self.restore(self.source, dict(self.receipt, sha256=wrong), denied=True)
        self.restore(self.source, self.receipt)
        self.assertEqual(hashlib.sha256(self.source.read_bytes()).hexdigest(), digest)

    @unittest.skipUnless(os.name == "posix", "requires POSIX modes")
    def test_restore_read_only(self):
        self.source.chmod(0o400)
        self.restore(self.source, self.receipt)
        self.assertEqual(self.source.stat().st_mode & 0o777, 0o400)
        self.assertEqual(hashlib.sha256(self.source.read_bytes()).hexdigest(), self.receipt["sha256"])

    def test_restore_damage(self):
        bad = self.parent.parent / self.source.name
        shutil.copyfile(self.source, bad)
        bad.chmod(0o600)
        with closing(sqlite3.connect(bad)) as db, db:
            db.execute("INSERT INTO attachments SELECT lower(hex(randomblob(16))),session_id,server_id,"
                       "user_id,device_id,randomblob(32),recorded_at,name,media_type,size,zeroblob(32),"
                       "content FROM attachments LIMIT 1")
            db.execute("UPDATE backup_manifest SET objects=objects+1")
        self.restore(bad, self.receipt, denied=True)
        self.restore(bad, dict(self.receipt, sha256=hashlib.sha256(bad.read_bytes()).hexdigest()), denied=True)
        shutil.copyfile(self.source, bad)
        with closing(sqlite3.connect(bad)) as db, db:
            db.execute("UPDATE sessions SET last_seq=3")
            db.execute("UPDATE backup_manifest SET events=3")
        self.restore(bad, dict(self.receipt, sha256=hashlib.sha256(bad.read_bytes()).hexdigest()), denied=True)
        shutil.copyfile(self.source, bad)
        with closing(sqlite3.connect(bad)) as db:
            db.execute("ALTER TABLE backup_manifest ADD COLUMN extra TEXT")
        self.restore(bad, dict(self.receipt, sha256=hashlib.sha256(bad.read_bytes()).hexdigest()), denied=True)
        partial = bad.with_suffix(".partial")
        shutil.copyfile(self.source, partial)
        partial.chmod(0o600)
        self.restore(partial, self.receipt, denied=True)
        self.restore(self.source, self.receipt)


class KeyTests(Restore, unittest.TestCase):
    instance = test_cli_auth.LoginTests.instance
    request = test_cli_auth.LoginTests.request
    setUp = test_cli_auth.LoginTests.setUp

    @unittest.skipUnless(os.name == "posix", "requires a Unix controlling terminal")
    def test_restore_key(self):
        test_cli_auth.LoginTests.terminal_login(self, False)
        cmd = [CLI, "server", "backup", "--data-dir", self.db.parent]
        receipt = json.loads(subprocess.check_output(cmd, timeout=10))
        path = self.db.parent / "backups" / (receipt["id"] + ".sqlite3")
        other = self.root / "other"
        other.write_bytes(os.urandom(32))
        other.chmod(0o600)
        self.restore(path, receipt, denied=True)
        self.restore(path, receipt, key=other, denied=True)
        self.restore(path, receipt, key=self.root / "key")


if __name__ == "__main__":
    test_server.SERVER = Path(sys.argv.pop(1)).resolve()
    CLI = test_cli_auth.CLI = test_server.SERVER.with_name("yiwo" + test_server.SERVER.suffix)
    unittest.main()
