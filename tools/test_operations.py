"""Owner-only lifecycle, recovery and a separate loopback API administrator."""

from pathlib import Path
import json
import os
import subprocess
import sys
import threading
import time
import unittest

import test_projects
import test_restore
import test_server


class OperationsTests(unittest.TestCase):
    instance = test_projects.ProjectTests.instance
    login = test_projects.ProjectTests.login
    request = test_projects.ProjectTests.request
    restore = test_restore.Restore.restore

    def setUp(self):
        self.address, self.db = self.instance()
        self.root = self.db.parent
        self.env = {k: v for k, v in os.environ.items() if not k.upper().startswith("YIWO_")}
        self.env.update(YIWO_LOCALE="en", YIWO_THEME="system")
        self.cli = [test_restore.CLI, "server"]

    def command(self, operation, *extra, denied=False):
        result = subprocess.run([*self.cli, operation, "--data-dir", self.root, *extra],
                                capture_output=True, env=self.env, timeout=15)
        self.assertNotIn(os.fsencode(self.root), result.stderr + result.stdout)
        if denied:
            self.assertFalse(result.stdout)
            self.assertNotEqual(result.returncode, 0)
            self.assertIn("error", json.loads(result.stderr))
            return
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertFalse(result.stderr)
        return json.loads(result.stdout)

    def shutdown(self, proc):
        self.assertEqual(self.command("stop"), {"state": "stopRequested"})
        out, err = proc.communicate(timeout=10)
        self.assertEqual(proc.returncode, 0, err)
        self.assertEqual(json.loads(out), {"event": "stopped"})
        self.assertEqual(self.command("status"), {"state": "stopped"})

    def start(self):
        proc = subprocess.Popen([*self.cli, "start", "--data-dir", self.root,
                                 "--listen", "127.0.0.1:0"],
                                stdout=subprocess.PIPE, stderr=subprocess.PIPE, env=self.env)
        def cleanup():
            if proc.poll() is None:
                proc.kill()
            proc.communicate(timeout=5)
        self.addCleanup(cleanup)
        timer = threading.Timer(12, proc.kill)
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
        host, port = ready["listen"].split(":")
        self.address = (host, int(port))
        return proc

    def test_operations_lifecycle(self):
        live = {"state": "ready", "initialized": True, "transport": "http"}
        self.assertEqual(self.command("status"), live)
        self.shutdown(self.server_process)
        self.command("stop", denied=True)
        proc = self.start()
        self.command("start", "--listen", "127.0.0.1:0", denied=True)
        admin = self.login(self.address, "admin")
        before = self.request(self.address, "settings", 200, admin)[0]
        files = set(self.root.iterdir())
        db_files = {path: path.read_bytes() for path in files
                    if path.name in ("yiwocode.sqlite3", "yiwocode.sqlite3-wal")}
        for action in ("status", "start", "stop", "backup", "restore", "retention"):
            self.request(self.address, "server/" + action, 404, admin,
                         None if action == "status" else {})
        self.assertEqual(set(self.root.iterdir()), files)
        for path, content in db_files.items():
            self.assertTrue(path.read_bytes() == content)
        self.assertIsNone(proc.poll())
        self.assertEqual(self.command("status"), live)
        self.assertEqual(self.request(self.address, "settings", 200, admin)[0], before)
        receipt = self.command("backup")
        self.shutdown(proc)
        self.restore(self.root / "backups" / (receipt["id"] + ".sqlite3"), receipt)
        self.assertEqual(self.command("status"), {"state": "stopped"})

    def test_help_is_offline(self):
        absent = self.root / "absent"
        env = dict(self.env, YIWO_CONFIG=str(absent), YIWO_CLIENT_DIR=str(absent))
        for cmd, expected in (([test_restore.CLI], b"connect"),
                              ([test_restore.CLI, "setup"], b"127.0.0.1:8000"), (self.cli, b"retention"),
                              ([test_restore.CLI, "session", "create"], b"--workspace"),
                              ([test_server.SERVER, "service"], b"uninstall"),
                              ([test_server.SERVER], b"--tls-cert-file")):
            for option in ("--help", "-h"):
                output = subprocess.check_output([*cmd, option], env=env, timeout=5)
                self.assertIn(expected, output)
        self.assertFalse(absent.exists())
        output = subprocess.check_output([test_restore.CLI, "help", "add"],
                                         env=env | dict(YIWO_LOCALE="zh"), timeout=5)
        self.assertIn("连接名称".encode(), output)
        self.assertEqual(subprocess.check_output([test_restore.CLI, "-V"], env=env, timeout=5),
                         subprocess.check_output([test_server.SERVER, "--version"], env=env, timeout=5))

    def test_operations_stale(self):
        marker = self.root / "server.ready"
        original = marker.read_bytes()
        generation = original[:16].hex()
        self.shutdown(self.server_process)
        stale = self.root / ("stop-" + generation)
        stale.touch()
        marker.write_bytes(original)
        proc = self.start()
        self.assertTrue(marker.read_bytes()[:16] != original[:16])
        time.sleep(0.6)
        self.assertTrue(self.command("status")["initialized"])
        self.shutdown(proc)
        self.assertTrue(stale.exists())

    @unittest.skipUnless(os.name == "posix", "requires POSIX modes and symlinks")
    def test_operations_owner(self):
        self.shutdown(self.server_process)
        self.root.chmod(0o755)
        for command in ("start", "status", "stop", "backup"):
            self.command(command, denied=True)
        self.root.chmod(0o700)
        target = self.root.parent / "marker"
        target.write_bytes(b"unchanged")
        (self.root / "server.ready").symlink_to(target)
        self.command("start", "--listen", "127.0.0.1:0", denied=True)
        self.assertEqual(target.read_bytes(), b"unchanged")
        marker = self.root / "server.ready"
        marker.unlink()
        marker.write_bytes(b"existing")
        self.command("start", "--listen", "127.0.0.1:0", denied=True)
        self.assertEqual(marker.read_bytes(), b"existing")


if __name__ == "__main__":
    test_server.SERVER = Path(sys.argv.pop(1)).resolve()
    test_restore.CLI = test_server.SERVER.with_name("yiwo" + test_server.SERVER.suffix)
    unittest.main()
