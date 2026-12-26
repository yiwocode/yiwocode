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
import time
import unittest

import test_administration

import test_backup
import test_cli_auth
import test_server


class Restore:
    def restore(self, source, receipt, mode="recover", key=None, denied=False, fenced=None):
        dest = self.db.parent.parent / "targets"
        dest.mkdir(mode=0o700, exist_ok=True)
        previous = set(dest.iterdir())
        cmd = [CLI, "server", "restore", "--backup", source, "--sha256", receipt["sha256"],
               "--into", dest, "--mode", mode]
        if key:
            cmd += ["--mfa-key-file", key]
        if fenced:
            cmd += ["--fenced-backup", fenced[0], "--fenced-sha256", fenced[1]["sha256"]]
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
            self.assertFalse(check.execute("SELECT 1 FROM mfa_factors").fetchone())
            self.assertFalse(check.execute("SELECT 1 FROM mfa_recovery").fetchone())
            self.assertFalse(check.execute("SELECT 1 FROM sessions s LEFT JOIN restore_sessions r "
                                           "USING(session_id) WHERE r.isolated IS NOT 1 OR "
                                           "r.control_revision<>s.revision").fetchone())
            self.assertEqual(check.execute("SELECT fence_digest FROM restore_state").fetchone(),
                             (fenced[1]["sha256"] if fenced else None,))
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


class AuthorityTests(Restore, unittest.TestCase):
    base = test_administration.AdministrationTests
    account_ids = base.account_ids
    instance = base.instance
    login = base.login
    membership = base.membership
    register = base.register
    request = base.request
    ticket = base.ticket
    stream = base.stream
    proof = base.proof
    get = base.get
    connect = base.connect
    setUp = base.setUp
    run_mock = True

    def backup(self):
        receipt = json.loads(subprocess.check_output(
            [CLI, "server", "backup", "--data-dir", self.db.parent], timeout=10))
        return self.db.parent / "backups" / (receipt["id"] + ".sqlite3"), receipt

    def start_interactive(self):
        self.address = self.restart("--project-root", self.parent, "--mock-runtime", "interactive")
        self.member = self.login(self.address, "member")
        self.admin = self.login(self.address, "admin")
        _, path, _ = self.stream()
        start = dict(kind="command", version=1, id="start", type="turn.start",
                     sessionId=path.split("/")[1], expectedRevision=self.get(path, self.member)["revision"],
                     payload=dict(content=[dict(type="text", text="synthetic")]))
        endpoint = path.replace("/snapshot", "/commands")
        ack = self.request(self.address, endpoint, 202, self.member, start)[0]
        end = time.monotonic() + 6
        while not (state := self.get(path, self.member))["approvals"]:
            self.assertLess(time.monotonic(), end)
            time.sleep(.04)
        return path, endpoint, start, ack, state, self.backup()

    def test_restore_interruption(self):
        path, endpoint, start, ack, state, first = self.start_interactive()
        stop = dict(start, id="stop", type="turn.interrupt", expectedRevision=state["revision"],
                    payload=dict(turnId=ack["turnId"]))
        self.request(self.address, endpoint, 202, self.member, stop)
        end = time.monotonic() + 6
        with closing(sqlite3.connect(self.db)) as db:
            while db.execute("SELECT state FROM turns").fetchone() != ("interrupted",):
                self.assertLess(time.monotonic(), end)
                time.sleep(.04)
        test_server.ServerTests.stop(self, self.server_process)
        _, result = self.restore(*first, fenced=self.backup())
        with closing(sqlite3.connect(result)) as db:
            self.assertEqual(db.execute("SELECT decision,verified_attempt IS NOT NULL,final_state "
                                        "FROM restore_decisions").fetchall(), [("history", 1, "cancelled")])

    def test_restore_resolution(self):
        path, endpoint, start, _, _, first = self.start_interactive()
        self.address = self.restart("--project-root", self.parent, "--mock-runtime", "paused")
        state = self.get(path, self.member)
        attempt = state["dispatches"][0]["attemptId"]
        close = dict(start, id="close", type="dispatch.resolve", expectedRevision=state["revision"],
                     payload=dict(attemptId=attempt, decision="closeWithoutRetry", acknowledgeRisk=True))
        self.request(self.address, endpoint, 202, self.member, close)
        test_server.ServerTests.stop(self, self.server_process)
        _, result = self.restore(*first, fenced=self.backup())
        with closing(sqlite3.connect(result)) as db:
            self.assertEqual(db.execute("SELECT decision,verified_attempt,final_state FROM restore_decisions")
                             .fetchall(), [("history", attempt, "closed")])

    def test_restore_conflicting_terminal(self):
        *_, first = self.start_interactive()
        test_server.ServerTests.stop(self, self.server_process)
        for state in ("completed", "failed", "closed", "cancelled"):
            with self.subTest(state=state):
                with closing(sqlite3.connect(self.db)) as db, db:
                    db.execute("UPDATE outbox SET state=?", (state,))
                _, result = self.restore(*first, fenced=self.backup())
                with closing(sqlite3.connect(result)) as db:
                    self.assertEqual(db.execute("SELECT decision,verified_attempt FROM restore_decisions")
                                     .fetchall(), [("quarantined", None)])

    def test_restore_claim(self):
        self.address = self.restart("--project-root", self.parent, "--mock-runtime", "paused")
        self.member = self.login(self.address, "member")
        self.admin = self.login(self.address, "admin")
        _, path, _ = self.stream()
        state = self.get(path, self.member)
        msg = dict(kind="command", version=1, id="add", type="queue.add",
                   sessionId=path.split("/")[1], expectedRevision=state["revision"],
                   payload=dict(bindingId=state["binding"]["bindingId"],
                                content=[dict(type="text", text="private")]))
        self.request(self.address, path.replace("/snapshot", "/commands"), 202, self.member, msg)
        # Represent the durable point between separate library claim and attempt
        # transactions. HTTP auto mode does not stop at that boundary.
        with closing(sqlite3.connect(self.db)) as db, db:
            db.execute("PRAGMA foreign_keys=ON")
            db.execute("INSERT INTO native_leases(namespace,native_id,binding_id,generation,holder) "
                       "SELECT namespace,native_id,binding_id,1,randomblob(16) FROM bindings")
            db.execute("INSERT INTO dispatch_claims SELECT command_id,generation,holder,unixepoch() "
                       "FROM commands JOIN native_leases USING(binding_id)")
            db.execute("UPDATE outbox SET state='claimed'")
            self.assertEqual(db.execute("SELECT count(*) FROM dispatch_claims").fetchone(), (1,))
        first = self.backup()
        target, = [d for d in self.get("devices", self.member)["items"] if d["current"]]
        self.request(self.address, self.user + "/devices/" + target["loginId"], 204,
                     self.proof("revokeDevice"), method="DELETE")
        self.login(self.address, "member")
        test_server.ServerTests.stop(self, self.server_process)
        final = self.backup()
        _, result = self.restore(*first, fenced=final)
        with closing(sqlite3.connect(result)) as db:
            self.assertEqual(db.execute("SELECT decision,state,newer_login FROM restore_decisions "
                                        "JOIN outbox USING(command_id)").fetchall(), [("revoked", "cancelled", 1)])
            self.assertFalse(db.execute("SELECT 1 FROM dispatch_attempts").fetchall())
            self.assertFalse(db.execute("SELECT 1 FROM native_leases WHERE holder IS NOT NULL").fetchall())

        # A conflicting state cannot be presented as a verified attempt.
        with closing(sqlite3.connect(self.db)) as db, db:
            db.execute("UPDATE outbox SET state='unknown'")
        _, result = self.restore(*first, fenced=self.backup())
        with closing(sqlite3.connect(result)) as db:
            self.assertEqual(db.execute("SELECT decision,verified_attempt FROM restore_decisions").fetchall(),
                             [("quarantined", None)])

        # The audit still records a possible effect even if the projection
        # says claimed and no matching attempt was preserved.
        with closing(sqlite3.connect(self.db)) as db, db:
            db.execute("UPDATE outbox SET state='claimed'")
            db.execute("INSERT INTO dispatch_audit SELECT command_id,99,'attempting',unixepoch() "
                       "FROM outbox")
        _, result = self.restore(*first, fenced=self.backup())
        with closing(sqlite3.connect(result)) as db:
            self.assertEqual(db.execute("SELECT decision,verified_attempt FROM restore_decisions").fetchall(),
                             [("quarantined", None)])

    def test_restore_rpi_queue_authority(self):
        _, _, project = self.stream()
        self.check_rpi_authority(project, project["workspaceId"], "execute")

    def test_restore_managed_queue_authority(self):
        import test_scripts

        _, _, project = self.stream()
        git = test_scripts.git_fixture(self.parent / "shared")
        self.membership(project, self.member_id, "executeAndGitWrite", 2, "upgrade")
        tree = self.request(self.address, "projects/" + project["id"] + "/worktrees", 200,
                            {**self.member, "Idempotency-Key": "create-tree"},
                            dict(action="create", branch="managed", expectedOid=git("rev-parse", "HEAD"),
                                 confirm=True))[0]
        self.check_rpi_authority(project, tree["workspaceId"], "executeAndGitWrite")

    def check_rpi_authority(self, project, workspace, original):
        test_server.ServerTests.stop(self, self.server_process)
        # Model the durable boundary before claim, with no provider process.
        sid, binding = "a" * 32, "b" * 32
        with closing(sqlite3.connect(self.db)) as db, db:
            db.execute("PRAGMA foreign_keys=ON")
            db.execute("INSERT INTO sessions(session_id,owner_id,workspace_id,title,profile_id,"
                       "profile_revision,model,created_at,create_key,revision,last_seq) "
                       "VALUES(?,?,?,'Pending','rpi',1,'local/test',unixepoch(),randomblob(32),3,2)",
                       (sid, self.member_id, workspace))
            db.execute("INSERT INTO bindings(binding_id,session_id,profile_id,profile_revision,model,"
                       "namespace,native_id) VALUES(?,?,'rpi',1,'local/test','rpi-native','local')", (binding, sid))
            # The owner can review RPi calls, but a queued turn grants no live decision.
            self.assertEqual(db.execute("SELECT target_id,approve FROM current_responders WHERE session_id=?",
                                        (sid,)).fetchall(), [(self.member_id, 1)])
            self.assertIsNone(db.execute("SELECT 1 FROM live_requests WHERE session_id=?", (sid,)).fetchone())
            for seq, operation in enumerate(("queue.add", "queue.update"), 1):
                db.execute("INSERT INTO commands SELECT lower(hex(randomblob(16))),server_id,user_id,?,?,"
                           "device_id,0,client,login_id,?,?,randomblob(32),x'7b7d',?,lower(hex(randomblob(16))),"
                           "unixepoch() FROM device_families WHERE user_id=? AND revoked_at IS NULL LIMIT 1",
                           (sid, operation, binding, operation, seq+1, self.member_id))
                db.execute("INSERT INTO outbox(command_id,state) SELECT command_id,'queued' FROM commands "
                           "WHERE request_id=?", (operation,))
                db.execute("INSERT INTO queue_entries(entry_id,session_id,command_id) SELECT turn_id,session_id,"
                           "command_id FROM commands WHERE request_id=?", (operation,))
                kind = "queue.added" if seq == 1 else "queue.updated"
                db.execute("INSERT INTO queue_events SELECT session_id,?,command_id,recorded_at,?,revision "
                           "FROM commands WHERE request_id=?", (seq, kind, operation))
        first = self.backup()
        cases = [(None, original), ("execute", "view"), ("device", original)]
        if workspace != project["workspaceId"]:
            cases.insert(1, ("git", "execute"))
        for revoked, scope in cases:
            with closing(sqlite3.connect(self.db)) as db, db:
                db.execute("UPDATE project_members SET scope=? WHERE project_id=? AND user_id=?",
                           (scope, project["id"], self.member_id))
                if revoked == "device":
                    db.execute("UPDATE device_families SET revoked_at=unixepoch() WHERE user_id=?", (self.member_id,))
            _, result = self.restore(*first, fenced=self.backup())
            with closing(sqlite3.connect(result)) as check:
                expected = ("revoked", "cancelled") if revoked else ("blocked", "blocked")
                self.assertEqual(check.execute("SELECT decision,state FROM restore_decisions "
                                               "JOIN outbox USING(command_id)").fetchall(), [expected, expected])
                self.assertFalse(check.execute("SELECT 1 FROM ready_dispatch").fetchall())
                self.assertFalse(check.execute("SELECT 1 FROM dispatch_attempts").fetchall())
                self.assertFalse(check.execute("SELECT 1 FROM live_requests").fetchall())
                with self.assertRaises(sqlite3.IntegrityError):
                    check.execute("UPDATE outbox SET state='queued'")

    def test_restore_authority(self):
        self.address = self.restart("--project-root", self.parent, "--mock-runtime", "interactive")
        self.member = self.login(self.address, "member")
        self.admin = self.login(self.address, "admin")
        other = self.login(self.address, "member")
        _, path, _ = self.stream()
        sid = path.split("/")[1]
        content = [dict(type="text", text="synthetic-private-queue")]

        def submit(actor, key, kind, payload):
            msg = dict(kind="command", version=1, id=key, type=kind, payload=payload,
                       sessionId=sid, expectedRevision=self.get(path, actor)["revision"])
            return self.request(self.address, "sessions/" + sid + "/commands", 202, actor, msg)[0]

        submit(other, "start", "turn.start", dict(content=content))
        end = time.monotonic() + 6
        while not (state := self.get(path, other))["approvals"] or not state["inputs"]:
            self.assertLess(time.monotonic(), end)
            time.sleep(.04)
        add = dict(bindingId=state["binding"]["bindingId"], content=content)
        submit(self.member, "withdrawn", "queue.add", add)
        submit(other, "unchanged", "queue.add", add)
        replace = submit(other, "before", "queue.add", add)
        cancel = submit(other, "later-cancelled", "queue.add", add)
        first = self.backup()
        submit(other, "cancel", "queue.cancel", dict(entryId=cancel["entryId"]))
        submit(other, "after", "queue.update", dict(entryId=replace["entryId"], content=content))
        target, = [d for d in self.get("devices", self.member)["items"] if d["current"]]
        self.request(self.address, self.user + "/devices/" + target["loginId"], 204,
                     self.proof("revokeDevice"), method="DELETE")
        fresh = self.login(self.address, "member")
        self.get(path, fresh)
        test_server.ServerTests.stop(self, self.server_process)
        final = self.backup()

        self.restore(*first, fenced=first, denied=True)
        self.restore(*final, fenced=first, denied=True)
        self.restore(*first, fenced=(final[0], first[1]), denied=True)
        for mode in ("recover", "clone"):
            for evidence in (None, final):
                _, db = self.restore(*first, mode, fenced=evidence)
                with closing(sqlite3.connect(db)) as check:
                    states = dict(check.execute("SELECT request_id,decision FROM restore_decisions "
                                                "JOIN commands USING(command_id)"))
                    self.assertEqual(states["withdrawn"], "revoked" if evidence else "quarantined")
                    self.assertEqual(states["unchanged"], "blocked" if evidence else "quarantined")
                    self.assertEqual(states["before"], "history" if evidence else "quarantined")
                    self.assertEqual(states["later-cancelled"], "history" if evidence else "quarantined")
                    self.assertEqual(states["start"], "unknown" if evidence else "quarantined")
                    self.assertEqual(check.execute("SELECT count(*) FROM restore_decisions WHERE newer_login").fetchone(),
                                     (6 if evidence else 0,))
                    self.assertEqual(check.execute("SELECT count(*) FROM restore_decisions "
                                                   "WHERE verified_attempt IS NOT NULL").fetchone(), (int(bool(evidence)),))
                    self.assertFalse(check.execute("SELECT 1 FROM ready_dispatch").fetchall())
                    self.assertFalse(check.execute("SELECT 1 FROM device_families WHERE revoked_at IS NULL").fetchall())
                    self.assertEqual(check.execute("SELECT count(*) FROM interaction_requests "
                                                   "WHERE state='cancelled'").fetchone(), (2,))
                    self.assertFalse(check.execute("SELECT 1 FROM live_requests").fetchall())
                    self.assertFalse(check.execute("SELECT 1 FROM outbox WHERE state IN "
                                                   "('queued','claimed','attempting','dispatched')").fetchall())
                    self.assertEqual(check.execute("SELECT count(*) FROM dispatch_attempts").fetchone(), (1,))
                    with self.assertRaises(sqlite3.IntegrityError):
                        check.execute("UPDATE interaction_requests SET state='completed'")
                    with self.assertRaises(sqlite3.IntegrityError):
                        check.execute("UPDATE outbox SET state='queued'")
                    with self.assertRaises(sqlite3.IntegrityError):
                        check.execute("UPDATE queue_entries SET command_id=command_id")
                    self.assertFalse("synthetic-private-queue" in repr(
                        check.execute("SELECT * FROM restore_decisions").fetchall()))

        # Projected states alone cannot undo or invent a withdrawal.
        with closing(sqlite3.connect(self.db)) as db, db:
            db.execute("UPDATE outbox SET state='queued' WHERE command_id IN "
                       "(SELECT command_id FROM commands WHERE request_id IN ('later-cancelled','before'))")
            db.execute("UPDATE outbox SET state='cancelled' WHERE command_id IN "
                       "(SELECT command_id FROM commands WHERE request_id='unchanged')")
        _, result = self.restore(*first, fenced=self.backup())
        with closing(sqlite3.connect(result)) as check:
            states = dict(check.execute("SELECT request_id,decision FROM restore_decisions "
                                        "JOIN commands USING(command_id)"))
            for key in ("later-cancelled", "unchanged", "before"):
                with self.subTest(key=key):
                    self.assertEqual(states[key], "quarantined")


class KeyTests(Restore, unittest.TestCase):
    instance = test_cli_auth.LoginTests.instance
    request = test_cli_auth.LoginTests.request
    setUp = test_cli_auth.LoginTests.setUp

    def test_restore_key(self):
        test_cli_auth.enroll_admin(self, self.address, self.server)
        with closing(sqlite3.connect(self.db)) as db:
            self.assertEqual(db.execute("SELECT count(*) FROM mfa_factors").fetchone(), (1,))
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
