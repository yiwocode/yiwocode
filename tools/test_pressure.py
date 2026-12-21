"""Run only on a private, explicitly size-limited Linux tmpfs."""
from contextlib import closing, contextmanager
import errno
import hashlib
import json
import os
from pathlib import Path
import shutil
import sqlite3
import subprocess
import sys
import tempfile
import time
import unittest

import test_retention
import test_server

LIMIT = 16 * 1024 * 1024
TEMP = Path(__file__).resolve().parents[1] / "build" / "tmp"


def isolated(server, options):
    if not sys.platform.startswith("linux") or not shutil.which("bwrap"):
        raise SystemExit("requires Linux and bubblewrap for a private tmpfs")
    with tempfile.TemporaryDirectory(dir=TEMP, prefix="pressure-") as folder:
        args = ["bwrap", "--die-with-parent", "--ro-bind", "/", "/", "--size", str(LIMIT),
                "--tmpfs", folder, "--setenv", "TMP", folder, "--setenv", "TMPDIR", folder,
                sys.executable, "-B", Path(__file__).resolve(), server, "--volume", *options]
        return subprocess.run(args, timeout=180).returncode


@contextmanager
def full(reserve=0):
    volume = Path(os.environ["TMP"])
    fs = os.statvfs(volume)
    if (volume.parent != TEMP or volume.stat().st_dev == TEMP.stat().st_dev
            or not volume.is_mount() or fs.f_frsize*fs.f_blocks != LIMIT):
        raise RuntimeError("missing private quota")
    filler = volume / "quota-fixture"
    with filler.open("xb", buffering=0) as space:
        try:
            for _ in range(LIMIT//65536+1):
                space.write(bytes(65536))
        except OSError as error:
            if error.errno != errno.ENOSPC:
                raise
        if os.statvfs(volume).f_bavail:
            raise RuntimeError("quota not exhausted")
        space.truncate(space.tell() - reserve)
        try:
            yield
        finally:
            space.truncate(0)
    filler.unlink()


class PressureTests(unittest.TestCase):
    base = test_retention.RetentionTests.base
    helper = test_retention.RetentionTests
    setUp = helper.setUp
    login = helper.login
    membership = helper.membership
    register = helper.register
    request = helper.request
    instance = helper.instance
    stop = helper.stop
    reopen = helper.reopen
    archive = helper.archive
    batch = helper.batch
    run_mock = True

    def state(self):
        with closing(sqlite3.connect(self.db.as_uri()+"?mode=ro", uri=True)) as db:
            return (db.execute("SELECT last_seq,revision FROM sessions").fetchall(),
                    db.execute("SELECT count(*),max(seq) FROM events").fetchall(),
                    db.execute("SELECT count(*) FROM dispatch_attempts").fetchone(),
                    db.execute("SELECT count(*) FROM commands").fetchone(),
                    db.execute("SELECT attachment_id,sha256 FROM attachments ORDER BY 1").fetchall(),
                    db.execute("SELECT count(*) FROM retention_batches").fetchone(),
                    db.execute("SELECT count(*) FROM compact_items").fetchone())

    def test_pressure_append(self):
        data = self.base.attachment("saved.txt", b"private-confirmed")
        stored = self.request(self.address, self.attachments, 201,
                              {**self.member, "Idempotency-Key":"saved"}, data)[0]
        self.request(self.address, self.path, 202, self.member, self.command)
        snapshot = f"sessions/{self.session}/snapshot"
        end = time.monotonic()+8
        while (snap := self.request(self.address, snapshot, 200, self.member)[0])["activeTurn"]:
            self.assertLess(time.monotonic(), end)
            time.sleep(.04)
        prior = self.request(self.address, self.events, 200, self.member)[0]
        expected = self.state()
        self.assertEqual(expected[2], (1,))
        self.archive()
        self.address = self.restart("--project-root", self.parent, "--mock-runtime", "auto")
        change = dict(self.command, id="quota", expectedRevision=snap["revision"],
                      payload=dict(content=[dict(type="text", text="private-append"*500)]))
        with full():
            error, _ = self.request(self.address, self.path, (503,504), self.member, change)
            self.assertNotIn("private", repr(error))
            self.assertEqual(error["code"], "OUTCOME_UNKNOWN")
        self.assertEqual(prior, self.request(self.address, self.events, 200, self.member)[0])
        self.assertEqual(self.state(), expected)
        report = test_server.ServerTests.stop(self, self.server_process)
        self.reopen()
        self.assertEqual(prior, self.request(self.address, self.events, 200, self.member)[0])
        self.assertEqual(expected, self.state())
        page = self.request(self.address, self.attachments+"/"+stored["attachmentId"]+"?offset=0",
                            200, self.member)[0]
        self.assertEqual(page["data"], data["data"])
        self.stop()
        print("append",error["code"],"attempts",expected[2][0], "diagnostic", bool(report))
        self.assertNotIn(b"private", report)
        self.checkpoints("append")
        self.assertTrue(report)
        self.assertEqual(json.loads(report), {"storage":"database", "kind":"StorageFull"})

    def test_pressure_maintenance(self):
        self.helper.records(self)
        before = self.request(self.address, self.events, 200, self.member)[0]
        self.stop()
        self.archive()
        expected = self.state()
        plan = self.batch()
        self.assertEqual(plan["deltas"],1)
        # Leave room for the 32 KiB WAL index and first WAL pages.
        # The compaction transaction must run out while writing its batch.
        with full(48*1024):
            self.assertEqual(self.batch(), plan)
            proc = subprocess.run([*self.args, "--confirm", plan["sha256"]], capture_output=True, timeout=15)
        self.assertNotEqual(proc.returncode,0)
        self.assertFalse(proc.stdout)
        self.assertNotIn(b"private",proc.stderr)
        report = json.loads(proc.stderr)
        self.assertEqual(expected,self.state())
        self.assertEqual(self.batch(),plan)
        self.batch(plan["sha256"])
        self.reopen()
        self.assertEqual(before,self.request(self.address,self.events,200,self.member)[0])
        self.request(self.address,self.attachments+"/"+self.keep+"?offset=0",200,self.member)
        self.stop()
        print("maintenance",report["kind"],"recovered",plan["objects"],plan["deltas"])
        self.checkpoints("maintenance")
        self.assertEqual(report["kind"],"StorageFull")
        self.assertIn("database",report["error"])

    def checkpoints(self, stage):
        original = self.state()
        sizes = []
        wal = Path(str(self.db)+"-wal")
        for i in range(5):
            self.reopen()
            content = hashlib.sha256(bytes([i])).hexdigest().encode()*1024
            self.request(self.address,self.attachments,201,{**self.member,"Idempotency-Key":f"new-{i}"},
                         self.base.attachment("sample.txt",content))
            size = wal.stat().st_size
            self.stop()
            sizes.append((size,wal.stat().st_size if wal.exists() else 0))
            current = self.state()
            self.assertEqual(current[:4], original[:4])
            self.assertEqual(current[5:], original[5:])
            self.assertTrue(set(original[4]).issubset(current[4]))
            self.assertEqual(len(current[4]),len(original[4])+i+1)
        print(stage, "WAL bytes",sizes)
        self.assertTrue(all(0 < before < 1024*1024 and after == 0 for before,after in sizes))


if __name__ == "__main__":
    server = Path(sys.argv.pop(1)).resolve()
    if sys.argv[1:2]!=["--volume"]:
        raise SystemExit(isolated(server,sys.argv[1:]))
    sys.argv.pop(1)
    test_server.SERVER=server
    unittest.main()
