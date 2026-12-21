"""Offline retention on disposable, paused loopback servers."""
from contextlib import closing
import hashlib
import json
import os
from pathlib import Path
import sqlite3
import subprocess
import sys
import time
import unittest

import test_server
import test_subscriptions


class RetentionTests(unittest.TestCase):
    run_mock = True
    base = test_subscriptions.SubscriptionTests
    instance = base.instance
    login = base.login
    membership = base.membership
    register = base.register
    request = base.request

    def setUp(self):
        self.base.setUp(self)
        self.cli = test_server.SERVER.with_name("yiwo" + test_server.SERVER.suffix)
        self.args = [self.cli, "server", "retention", "--data-dir", self.db.parent, "--days", "30"]
        self.attachments = f"sessions/{self.session}/attachments"
        self.events = f"sessions/{self.session}/events?epoch=initial&afterSeq=0"

    def batch(self, confirm=None, denied=False):
        args = self.args + ([] if confirm is None else ["--confirm", confirm])
        proc = subprocess.run(args, capture_output=True, timeout=15)
        self.assertNotIn(b"private", proc.stdout + proc.stderr)
        if denied:
            self.assertNotEqual(proc.returncode, 0)
            self.assertFalse(proc.stdout)
            self.assertIn("error", json.loads(proc.stderr))
            return
        self.assertEqual(proc.returncode, 0, proc.stderr)
        result = json.loads(proc.stdout)
        self.assertEqual(result["confirmed"], confirm is not None)
        if confirm:
            self.assertEqual(result["sha256"], confirm)
        return result

    def stop(self):
        test_server.ServerTests.stop(self, self.server_process)

    def reopen(self):
        self.env = {k:v for k,v in os.environ.items() if not k.startswith("YIWO_")}
        self.env.update(YIWO_DATA_DIR=str(self.db.parent), YIWO_LISTEN="127.0.0.1:0",
                        YIWO_MOCK_RUNTIME="paused")
        self.server_process, self.address = test_server.ServerTests.start(self, "--project-root", self.parent)

    def archive(self):
        saved = json.loads(subprocess.check_output(
            [self.cli, "server", "backup", "--data-dir", self.db.parent], timeout=15))
        return self.db.parent / "backups" / (saved["id"] + ".sqlite3"), saved["sha256"]

    def records(self, count=36):
        # Generate real messages with the public dispatcher and its exact
        # persisted JSON. Age only the timestamps on our stopped fixture.
        body = "private-message-历史-" * 200
        for key in ("send", "mismatch"):
            state = self.request(self.address, f"sessions/{self.session}/snapshot", 200, self.member)[0]
            command = dict(self.command, id=key, expectedRevision=state["revision"],
                           payload=dict(content=[dict(type="text", text=body)]))
            self.request(self.address, self.path, 202, self.member, command)
            deadline = time.monotonic()+10
            while self.request(self.address, f"sessions/{self.session}/snapshot", 200,
                               self.member)[0]["activeTurn"] is not None:
                self.assertLess(time.monotonic(),deadline)
                time.sleep(.05)
        self.stop()
        with closing(sqlite3.connect(self.db)) as db, db:
            db.execute("PRAGMA foreign_keys=ON")
            trigger, = db.execute("SELECT sql FROM sqlite_schema WHERE name='event_no_update'").fetchone()
            db.execute("DROP TRIGGER event_no_update")
            db.execute("UPDATE events SET recorded_at=1")
            db.execute(trigger)
            self.verified, = db.execute("SELECT item_id FROM items JOIN commands USING(command_id) "
                                        "WHERE request_id='send' AND role='user'").fetchone()
            self.assertEqual(db.execute("SELECT count(*) FROM events WHERE kind='message.delta' AND "
                                        "json_extract(payload,'$.revision')=revision AND "
                                        "json_extract(payload,'$.text')=?", (body,)).fetchone(), (2,))
            db.execute("UPDATE items SET body='unverified' WHERE role='user' AND item_id<>?", (self.verified,))
            self.upload = self.base.attachment("sample.txt", b"private-object")
            for i in range(count):
                data = b"private-object"
                db.execute("INSERT INTO attachments SELECT ?,session_id,server_id,user_id,device_id,?,"
                           "1,'sample.txt','text/plain',?,?,? FROM commands WHERE request_id='send'",
                           (f"{i:032x}", hashlib.sha256(f"key-{i}".encode()).digest(), len(data),
                            hashlib.sha256(data).digest(), data))
        self.reopen()
        self.keep = f"{count-1:032x}"
        for key in ("first", "second"):
            state = self.request(self.address, f"sessions/{self.session}/snapshot", 200, self.member)[0]
            msg = dict(self.command, id=key, type="queue.add", expectedRevision=state["revision"],
                       payload=dict(bindingId=state["binding"]["bindingId"],
                                    content=[dict(type="text", text="retain "+self.keep)]))
            self.request(self.address, self.path, 202, self.member, msg)

    def test_retention_batch(self):
        self.records()
        self.batch(denied=True)
        before = self.request(self.address, self.events, 200, self.member)[0]
        self.stop()
        source, digest = self.archive()
        preview = self.batch()
        self.assertEqual((preview["deltas"], preview["objects"], preview["more"]), (1, 31, True))
        self.assertGreater(preview["bytes"], 3000)
        self.batch("0"*64, denied=True)
        self.assertEqual(preview, self.batch())
        self.assertEqual(self.batch(preview["sha256"]), dict(preview, confirmed=True))
        self.batch(preview["sha256"], denied=True)
        last = self.batch()
        self.assertEqual((last["deltas"], last["objects"], last["more"]), (0, 4, False))
        self.batch(last["sha256"])
        self.assertEqual(self.batch()["bytes"], 0)
        with closing(sqlite3.connect(self.db)) as db:
            self.assertEqual(db.execute("SELECT attachment_id FROM attachments").fetchall(), [(self.keep,)])
            self.assertEqual(db.execute("SELECT count(*) FROM attachment_tombstones").fetchone(), (35,))
            self.assertEqual(db.execute("SELECT count(*) FROM retention_batches").fetchone(), (2,))
            self.assertEqual(db.execute("SELECT item_id FROM events WHERE kind='message.delta' AND payload='{}'")
                             .fetchall(), [(self.verified,)])
            with self.assertRaises(sqlite3.IntegrityError):
                db.execute("UPDATE items SET body='changed' WHERE item_id=?", (self.verified,))
            with self.assertRaises(sqlite3.IntegrityError):
                db.execute("INSERT OR REPLACE INTO items SELECT * FROM items WHERE item_id=?", (self.verified,))
            with self.assertRaises(sqlite3.IntegrityError):
                db.execute("INSERT OR REPLACE INTO attachment_tombstones SELECT * FROM attachment_tombstones LIMIT 1")
        final, endpoint = self.archive()
        into = self.db.parent.parent / "restored"
        into.mkdir(mode=0o700)
        receipt = json.loads(subprocess.check_output([self.cli, "server", "restore", "--backup", source,
            "--sha256", digest, "--into", into, "--mode", "recover", "--fenced-backup", final,
            "--fenced-sha256", endpoint], timeout=15))
        with closing(sqlite3.connect(into / ("restore-"+receipt["epoch"]) / "yiwocode.sqlite3")) as db:
            self.assertEqual(db.execute("SELECT attachment_id FROM attachments").fetchall(), [(self.keep,)])
        self.reopen()
        self.assertEqual(before, self.request(self.address, self.events, 200, self.member)[0])
        self.request(self.address, self.attachments+"/"+self.keep+"?offset=0", 200, self.member)
        self.request(self.address, self.attachments+"/"+("0"*32)+"?offset=0", 404, self.member)
        self.request(self.address, self.attachments, 409, {**self.member,"Idempotency-Key":"key-0"}, self.upload)
        self.stop()

    def test_retention_changed_impact(self):
        self.records(3)
        self.stop()
        preview = self.batch()
        with closing(sqlite3.connect(self.db)) as db, db:
            db.execute("INSERT INTO attachment_links SELECT attachment_id,command_id FROM attachments,commands "
                       "WHERE request_id IN ('first','second') AND attachment_id=?", ("0"*32,))
        self.batch(preview["sha256"], denied=True)
        current = self.batch()
        self.assertEqual(current["objects"], 1)
        self.batch(current["sha256"])
        with closing(sqlite3.connect(self.db)) as db:
            self.assertEqual(db.execute("SELECT count(*) FROM attachment_links").fetchone(), (2,))
            self.assertEqual(db.execute("SELECT count(*) FROM attachments").fetchone(), (2,))


if __name__ == "__main__":
    test_server.SERVER = Path(sys.argv.pop(1)).resolve()
    unittest.main()
