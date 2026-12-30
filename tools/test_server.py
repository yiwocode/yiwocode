"""End-to-end checks against the host executable, using disposable data only."""

from contextlib import closing
import json
import os
from pathlib import Path
import signal
import shutil
import socket
import sqlite3
import subprocess
import sys
import tempfile
import threading
import unittest


class ServerTests(unittest.TestCase):
    def setUp(self):
        tmp = tempfile.TemporaryDirectory(prefix="server 测试 ", dir=os.environ["TMP"])
        self.addCleanup(tmp.cleanup)
        self.root = Path(tmp.name)
        self.data = self.root / "private data"
        self.database = self.data / "yiwocode.sqlite3"
        self.env = {k: v for k, v in os.environ.items() if not k.upper().startswith("YIWO_")}
        self.env.update(HOME=str(self.root), USERPROFILE=str(self.root),
                        YIWO_DATA_DIR=str(self.data), YIWO_LISTEN="127.0.0.1:0")

    def reject(self, *args, reason):
        result = subprocess.run([SERVER, *args], env=self.env, capture_output=True, timeout=5)
        self.assertNotEqual(result.returncode, 0)
        self.assertEqual(result.stdout, b"")
        self.assertNotIn(b"secret", result.stderr)
        diagnostic = json.loads(result.stderr)
        self.assertIn(reason, diagnostic["error"])
        return diagnostic

    def start(self, *args):
        proc = subprocess.Popen([SERVER, *args], env=self.env, stdout=subprocess.PIPE,
                                cwd=getattr(self, "working_dir", None),
                                stdin=getattr(self, "service_input", None),
                                stderr=subprocess.PIPE,
                                creationflags=subprocess.CREATE_NEW_PROCESS_GROUP if os.name == "nt" else 0)

        def cleanup():
            if proc.poll() is None:
                proc.kill()
            proc.communicate(timeout=5)

        self.addCleanup(cleanup)
        timer = threading.Timer(10, proc.kill)
        timer.start()
        try:
            line = proc.stdout.readline()
        finally:
            timer.cancel()
            timer.join()
        if not line:
            self.fail(proc.communicate(timeout=5)[1])
        ready = json.loads(line)
        self.assertEqual(ready["event"], "ready")
        self.ready = ready
        host, port = ready["listen"].rsplit(":", 1)
        return proc, (host.strip("[]"), int(port))

    def stop(self, proc, sig=signal.SIGTERM):
        proc.send_signal(signal.CTRL_BREAK_EVENT if os.name == "nt" else sig)
        output, errors = proc.communicate(timeout=5)
        self.assertEqual(proc.returncode, 0, errors)
        self.assertEqual(json.loads(output), {"event": "stopped"})
        return errors

    def test_network_requires_explicit_process_consent(self):
        self.env["YIWO_LISTEN"] = "192.0.2.1:0"
        self.reject(reason="listen")
        self.env["YIWO_ALLOW_NON_LOOPBACK"] = "true"
        self.reject(reason="environment")
        del self.env["YIWO_ALLOW_NON_LOOPBACK"]
        path = self.root / "server.toml"
        path.write_text('[server]\nallow_non_loopback = "true"\n')
        self.reject("--config", path, reason="unknown field")
        flag = "--allow-non-loopback"
        self.reject(flag, flag, reason="duplicate")
        self.reject(flag, reason="tls")
        self.reject(flag, "--trusted-proxy", "secret-ip", reason="numeric peer IP")
        for invalid in ("secret-port", "0", "65536"):
            self.reject(flag, "--trusted-proxy", "127.0.0.1", "--proxy-port", invalid,
                        reason="nonzero port")
        self.reject("--tls-host", "example.test", reason="listen")
        self.assertFalse(self.data.exists())

    def test_factor_key_storage_boundaries(self):
        key = self.root / "outside"
        key.write_bytes(os.urandom(31))
        key.chmod(0o600)
        self.reject("--mfa-key-file", key, reason="mfa")
        key.write_bytes(os.urandom(32))
        projects = self.root / "projects"
        projects.mkdir(mode=0o700)
        candidate = projects / "private"
        candidate.write_bytes(os.urandom(32))
        candidate.chmod(0o600)
        self.reject("--mfa-key-file", candidate, "--project-root", projects, reason="mfa")
        inside = self.data / "key"
        inside.write_bytes(os.urandom(32))
        inside.chmod(0o600)
        self.reject("--mfa-key-file", inside, reason="mfa")
        if os.name == "posix":
            alias = self.root / "alias"
            alias.symlink_to(key)
            self.reject("--mfa-key-file", alias, reason="mfa")
            key.chmod(0o644)
            self.reject("--mfa-key-file", key, reason="mfa")

    def test_invalid_config_has_no_side_effects(self):
        for address in ("0.0.0.0:8080", "[::]:8080", "192.0.2.1:1234", "secret:8888"):
            self.reject("--listen", address, reason="listen")
        self.reject("--mode", "public", reason="mode")
        self.reject("--mock-runtime", "unsafe", reason="mock_runtime")
        for option, value in (("--mock-turns", "0"), ("--mock-turns", "9"),
                              ("--mock-residents", "33"), ("--mock-residents", "secret")):
            self.reject(option, value, reason="mock_limits")
        self.reject("--secret", reason="argument")
        self.reject("--listen", reason="listen")
        config = self.root / "secret.toml"
        self.reject("--config", config, reason="config")
        for text in ("[server", "secret = 1", "[server]\nsecret='abc'", "[server]\nlisten=42"):
            config.write_text(text)
            self.reject("--config", config, reason="config")
        config.write_text("#" * 65537)
        self.reject("--config", config, reason="64 KiB")
        self.env["YIWO_SECRET"] = "secret"
        self.reject(reason="environment")
        self.assertFalse(self.data.exists())

    def test_config_path_and_precedence(self):
        config = self.root / "host.toml"
        config.write_text('[server]\nlisten="0.0.0.0:8443"\ndata_dir="~/from-file"\n')
        del self.env["YIWO_DATA_DIR"]
        del self.env["YIWO_LISTEN"]
        self.reject("--config", config, reason="loopback")
        self.env["YIWO_CONFIG"] = str(config)
        self.env["YIWO_LISTEN"] = "127.0.0.1:0"
        proc, _ = self.start()
        self.assertTrue((self.root / "from-file/server.lock").is_file())
        self.stop(proc)

    def test_bind_failure_releases_lock(self):
        with socket.socket() as occupied:
            occupied.bind(("127.0.0.1", 0))
            occupied.listen()
            self.reject("--listen", f"127.0.0.1:{occupied.getsockname()[1]}", reason="bind")
            self.assertTrue(self.database.is_file())
            self.assertFalse(Path(str(self.database) + "-wal").exists())
            self.stop(self.start()[0])

    def test_private_database_identity(self):
        def restart():
            self.stop(self.start()[0])
            self.assertTrue(self.database.is_file())
            if os.name == "posix":
                self.assertEqual(self.database.stat().st_mode & 0o077, 0)
            with closing(sqlite3.connect(self.database)) as db:
                self.assertEqual(db.execute("PRAGMA journal_mode").fetchone(), ("wal",))
                [(identity,)] = db.execute("SELECT server_id FROM server_meta")
                self.assertRegex(identity, r"^[0-9a-f]{32}$")
                return identity

        original = restart()
        self.assertEqual(restart(), original)
        copy = self.root / "copy"
        copy.mkdir(mode=0o700)
        self.env["YIWO_DATA_DIR"] = str(copy)
        self.database = copy / self.database.name
        other = restart()
        self.assertNotEqual(other, original)
        shutil.copy(self.data / self.database.name, self.database)
        self.assertEqual(restart(), original)

    def test_reject_foreign_database_unchanged(self):
        self.data.mkdir(mode=0o700)
        self.database.touch(mode=0o600)
        for kind in ("empty", "foreign", "wal", "invalid"):
            with self.subTest(kind=kind):
                if kind == "foreign":
                    with closing(sqlite3.connect(self.database)) as db:
                        db.execute("CREATE TABLE secret(value TEXT)")
                elif kind == "wal":
                    with closing(sqlite3.connect(self.database)) as db:
                        db.execute("PRAGMA journal_mode=WAL")
                elif kind == "invalid":
                    self.database.write_bytes(b"secret")
                before = self.database.read_bytes()
                self.reject(reason="database")
                self.assertEqual(self.database.read_bytes(), before)
                self.assertEqual(set(self.data.iterdir()), {self.database, self.data / "server.lock"})
        self.database.unlink()
        self.stop(self.start()[0])

    def test_startup_integrity_and_lock_release(self):
        self.stop(self.start()[0])
        with closing(sqlite3.connect(self.database)) as db:
            db.executescript("""
                CREATE TABLE secret_parent(id INTEGER PRIMARY KEY);
                CREATE TABLE secret_child(id INTEGER REFERENCES secret_parent, label TEXT);
                CREATE INDEX secret_index ON secret_child(label);
                INSERT INTO secret_parent VALUES (1);
                INSERT INTO secret_child VALUES (1, 'secret-payload');
            """)
        healthy = self.database.read_bytes()
        for fault, reason in (("orphan", "foreign key"), ("index", "integrity")):
            with self.subTest(fault=fault):
                if fault == "orphan":
                    with closing(sqlite3.connect(self.database)) as db:
                        db.execute("PRAGMA foreign_keys=OFF")
                        db.execute("DELETE FROM secret_parent")
                        db.commit()
                else:
                    # Leave the index and table with different keys of identical size.
                    self.assertEqual(healthy.count(b"secret-payload"), 2)
                    self.database.write_bytes(healthy.replace(b"secret-payload", b"secret-damaged", 1))
                before = self.database.read_bytes()
                self.assertEqual(self.reject(reason=reason),
                                 {"error": f"database: {reason} check failed", "kind": "InvalidInput"})
                self.assertEqual(self.database.read_bytes(), before)
                self.assertEqual(set(self.data.iterdir()), {self.database, self.data / "server.lock"})
                self.database.write_bytes(healthy)
                self.stop(self.start()[0])

    def test_reject_null_schema_version(self):
        self.stop(self.start()[0])
        with closing(sqlite3.connect(self.database)) as db:
            # A v0 fixture keeps the zero and NULL serial types the same size.
            db.executescript("DROP TABLE schema_migrations; PRAGMA user_version=0; "
                             "UPDATE server_meta SET schema_version=0; VACUUM;")
            identity, = db.execute("SELECT server_id FROM server_meta").fetchone()
        # In the bootstrap row, the final serial type precedes the ID payload.
        # Both integer zero (8) and NULL (0) occupy zero payload bytes.
        damaged = bytearray(self.database.read_bytes())
        offset = damaged.index(identity.encode("ascii")) - 1
        self.assertEqual(damaged[offset], 8)
        damaged[offset] = 0
        self.database.write_bytes(damaged)
        with closing(sqlite3.connect(self.database)) as db:
            self.assertEqual(db.execute("SELECT typeof(schema_version) FROM server_meta").fetchone(),
                             ("null",))
        self.reject(reason="database")
        self.assertEqual(self.database.read_bytes(), damaged)

    def test_reject_unknown_or_incomplete_identity(self):
        self.stop(self.start()[0])
        original = self.database.read_bytes()
        for statement in ("PRAGMA application_id=0", "PRAGMA user_version=9999",
                          "UPDATE server_meta SET schema_version=9999", "DELETE FROM server_meta",
                          "DROP TABLE server_meta",
                          "DROP TABLE password_policy", "DROP TABLE workspaces", "DROP INDEX active_root",
                          "DROP TABLE recent_auth", "DROP TABLE step_up_audit",
                          "DROP TABLE mfa_challenges", "DROP TABLE mfa_factors",
                          "DROP TABLE mfa_recovery", "DROP TABLE mfa_audit",
                          "DROP TABLE device_families", "DROP TABLE device_tokens",
                          "DROP TABLE device_audit", "DROP TABLE device_management_audit",
                          "DROP INDEX family_listing",
                          "DROP TABLE recovery_audit", "DROP TRIGGER recovery_audit_no_replace",
                          "DROP TABLE account_audit", "DROP TRIGGER account_audit_no_replace",
                          "DROP TABLE audit_queries", "DROP TRIGGER password_audit_no_update",
                          "CREATE TRIGGER secret AFTER INSERT ON password_audit "
                          "BEGIN UPDATE password_policy SET consumed_at=NULL; END",
                          "DROP TABLE schema_migrations", "DELETE FROM schema_migrations"):
            with self.subTest(statement=statement):
                self.database.write_bytes(original)
                with closing(sqlite3.connect(self.database)) as db:
                    db.execute(statement)
                    db.commit()
                before = self.database.read_bytes()
                diagnostic = self.reject(reason="database")
                if statement in ("PRAGMA user_version=9999", "UPDATE server_meta SET schema_version=9999"):
                    self.assertEqual(diagnostic["version"], 9999)
                self.assertEqual(self.database.read_bytes(), before)
        self.database.write_bytes(original)
        wal = Path(str(self.database) + "-wal")
        wal.write_bytes(b"secret")
        wal.chmod(0o600)
        self.reject(reason="database")
        self.assertEqual(wal.read_bytes(), b"secret")
        self.assertEqual(self.database.read_bytes(), original)
        wal.unlink()
        self.stop(self.start()[0])

    @unittest.skipUnless(os.name == "posix", "Unix file permissions and links")
    def test_database_path_safety(self):
        self.stop(self.start()[0])
        self.database.chmod(0o644)
        self.reject(reason="database")
        self.database.chmod(0o600)
        target = self.root / "secret"
        target.write_bytes(b"keep")
        for suffix in ("-wal", "-shm", "-journal", ""):
            path = Path(str(self.database) + suffix)
            if not suffix:
                self.database.unlink()
            path.symlink_to(target)
            self.reject(reason="database")
            self.assertEqual(target.read_bytes(), b"keep")
            path.unlink()

    def test_data_directory_safety(self):
        self.data.write_bytes(b"secret")
        self.reject(reason="data_dir")
        self.assertEqual(self.data.read_bytes(), b"secret")
        self.data.unlink()
        if os.name == "posix":
            self.data.mkdir()
            self.data.chmod(0o755)
            self.reject(reason="private")
            self.data.chmod(0o700)
            alias = self.root / "redirect"
            alias.symlink_to(self.data, target_is_directory=True)
            for suffix in ("", "/", "/.", "//"):
                self.reject("--data-dir", str(alias) + suffix, reason="data_dir")
                self.assertFalse((self.data / "server.lock").exists())
            target = self.root / "secret"
            target.write_bytes(b"keep")
            (self.data / "server.lock").symlink_to(target)
            self.reject(reason="lock")
            self.assertEqual(target.read_bytes(), b"keep")
            pipe = self.root / "config.pipe"
            os.mkfifo(pipe)
            self.reject("--config", pipe, reason="config")

    def test_exclusion_health_shutdown_and_restart(self):
        proc, address = self.start()
        self.assertEqual(address[0], "127.0.0.1")
        self.reject(reason="locked")
        if os.name == "posix":
            self.assertEqual(self.data.stat().st_mode & 0o077, 0)
            self.assertEqual((self.data / "server.lock").stat().st_mode & 0o077, 0)
        host = f"{address[0]}:{address[1]}"
        for route, authority, headers, status in (
                ("GET /api/v1/health", host, "", 200),
                ("GET /api/v1/health", host, f"Origin: http://{host}\r\n", 200),
                ("GET /api/v1/health", "evil.invalid", "", 403),
                ("GET /api/v1/health", host, "Origin: null\r\n", 403),
                ("GET /api/v1/health", host, "Origin: https://evil.invalid\r\n", 403),
                ("GET /api/v1/health", host, "Host: evil.invalid\r\n", 403),
                ("POST /api/v1/health", host, "", 405),
                ("POST /api/v1/admin/init", host, "", 404),
                ("POST /api/v1/admin/recover", host, "", 404),
                ("GET /api/v1/sessions", host, "", 404)):
            with socket.create_connection(address, timeout=3) as stream:
                stream.sendall(f"{route} HTTP/1.1\r\nHost: {authority}\r\n{headers}\r\n".encode())
                with stream.makefile("rb") as reader:
                    response = reader.read()
            head, body = response.split(b"\r\n\r\n", 1)
            self.assertEqual(int(head.split()[1]), status, head)
            if status == 200:
                self.assertEqual(json.loads(body), {"ready": True})
        with socket.create_connection(address, timeout=3) as slow:
            slow.sendall(b"GET /")
            self.stop(proc)
        # Windows may reserve the recently closed socket until TIME_WAIT expires.
        restart = [] if os.name == "nt" else ["--listen", host]
        self.stop(self.start(*restart)[0], signal.SIGINT)

    def test_configuration_and_crash_recovery(self):
        config = self.root / "local.toml"
        config.write_text('[server]\nmode = "local"\nlisten = "127.0.0.1:8443"\n'
                          'data_dir = "unused"\n[logging]\nlevel = "info"\nformat = "json"\n')
        self.env["YIWO_CONFIG"] = str(config)
        self.env["YIWO_LISTEN"] = "127.0.0.1:0"
        self.env["YIWO_DATA_DIR"] = str(self.root / "other")
        proc, _ = self.start("--data-dir", self.data)
        self.assertTrue(self.data.is_dir())
        self.assertFalse((self.root / "other").exists())
        proc.kill()
        proc.wait(timeout=5)
        self.stop(self.start("--data-dir", self.data)[0])


if __name__ == "__main__":
    SERVER = Path(sys.argv.pop(1))
    unittest.main()
