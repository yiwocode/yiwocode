"""Named client records in disposable device directories."""

import json
import os
from pathlib import Path
import subprocess
import sys
import tempfile
import unittest


class ConnectionTests(unittest.TestCase):
    def test_confirm_isolate_remove(self):
        with tempfile.TemporaryDirectory(dir=os.environ["TMP"]) as root:
            def call(*args, code=0, device="device1"):
                env = dict(os.environ, YIWO_CLIENT_DIR=str(Path(root) / device))
                result = subprocess.run([CLI, "connection", *args, "--json"], env=env,
                                        capture_output=True, input=b"", timeout=5)
                self.assertEqual(result.returncode, code, result.stderr)
                if code:
                    self.assertFalse(result.stdout)
                    self.assertNotIn(b"SECRET", result.stderr)
                    return
                self.assertFalse(result.stderr)
                return json.loads(result.stdout)

            first, second = "1" * 32, "2" * 32
            for name, host, server, user in [("a", "127.0.0.1:8811", first, "admin"),
                                             ("b", "[::1]:8812", second, "admin"),
                                             ("c", "127.0.0.1:8811", first, "member")]:
                call("add", name, "http://" + host, server, user)
            a, b, c = call("list")["connections"]
            self.assertEqual(call("list", device="device2")["connections"], [])
            for bad in ("http://example.com:80", "http://SECRET@127.0.0.1:89", "http://127.0.0.1:0"):
                call("add", "x", bad, first, "guest", code=2)
            call("use", "a", "--confirm", a["identity"])
            call("use", "b", "--confirm", a["identity"], code=4)
            call("use", "c", "--confirm", a["identity"], code=4)
            call("remove", "a", "--confirm", "SECRET", code=4)
            self.assertEqual(call("list")["selected"], "a")
            call("use", "b", "--confirm", b["identity"])
            call("remove", "a", "--confirm", a["identity"])
            self.assertEqual(call("list"), dict(selected="b", connections=[b, c]))
            call("remove", "b", "--confirm", b["identity"])
            self.assertEqual(call("list"), dict(selected=None, connections=[c]))
            data = Path(root) / "device1" / "connections.json"
            data.write_text(data.read_text().replace("member", "SECRET\\n"), encoding="utf-8")
            call("list", code=5)
            if os.name == "posix":
                data.rename(data.with_suffix(".old"))
                data.symlink_to(data.with_suffix(".old"))
                call("list", code=5)
                data.unlink()
                data.parent.chmod(0o755)
                call("list", code=5)


if __name__ == "__main__":
    CLI = sys.argv.pop(1)
    unittest.main()
