"""End-to-end checks against the host executable, using disposable data only."""

import json
import os
from pathlib import Path
import signal
import socket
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
        self.env = {k: v for k, v in os.environ.items() if not k.upper().startswith("YIWO_")}
        self.env.update(HOME=str(self.root), USERPROFILE=str(self.root),
                        YIWO_DATA_DIR=str(self.data), YIWO_LISTEN="127.0.0.1:0")

    def reject(self, *args, reason):
        result = subprocess.run([SERVER, *args], env=self.env, capture_output=True, timeout=5)
        self.assertNotEqual(result.returncode, 0)
        self.assertEqual(result.stdout, b"")
        self.assertNotIn(b"secret", result.stderr)
        self.assertIn(reason, json.loads(result.stderr)["error"])

    def start(self, *args):
        proc = subprocess.Popen([SERVER, *args], env=self.env, stdout=subprocess.PIPE,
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
        host, port = ready["listen"].rsplit(":", 1)
        return proc, (host.strip("[]"), int(port))

    def stop(self, proc, sig=signal.SIGTERM):
        proc.send_signal(signal.CTRL_BREAK_EVENT if os.name == "nt" else sig)
        output, errors = proc.communicate(timeout=5)
        self.assertEqual(proc.returncode, 0, errors)
        self.assertEqual(json.loads(output), {"event": "stopped"})

    def test_invalid_config_has_no_side_effects(self):
        for address in ("0.0.0.0:8080", "[::]:8080", "192.0.2.1:1234", "secret:8888"):
            self.reject("--listen", address, reason="listen")
        self.reject("--mode", "public", reason="mode")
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
            self.stop(self.start()[0])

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
