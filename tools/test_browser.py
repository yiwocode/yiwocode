"""Run the production client against independent, disposable loopback services."""

import os
from pathlib import Path
import sys
import tempfile
import unittest

from tools import bootstrap as boot, web

sys.path.insert(0, str(boot.ROOT / "tools"))
import test_http
import test_server


class BrowserTests(unittest.TestCase):
    instance = test_http.HttpTests.instance
    run_mock = True

    def test_browser(self):
        triple = boot.host()
        base = boot.environment(boot.BUILD)
        with tempfile.TemporaryDirectory(dir=boot.BUILD / "tmp") as tmp:
            origins = []
            for host in ("127.0.0.1", "localhost"):
                key = Path(tmp) / host
                key.write_bytes(os.urandom(32))
                key.chmod(0o600)
                address, _ = self.instance("--mfa-key-file", str(key))
                origins.append(f"http://{host}:{address[1]}")
            with web.workspace(triple, base, True) as (work, env, run):
                env.update(YIWO_A=origins[0], YIWO_B=origins[1])
                web.browser_tests(triple, work, env, run, "integration")


if __name__ == "__main__":
    test_server.SERVER = Path(sys.argv.pop(1)).resolve()
    unittest.main()
