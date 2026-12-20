"""Run the production client against independent, disposable loopback services."""

import os
from pathlib import Path
import sys
import tempfile
import unittest

from tools import bootstrap as boot, web

sys.path.insert(0, str(boot.ROOT / "tools"))
import test_http
import test_projects
import test_server


class BrowserTests(unittest.TestCase):
    instance = test_http.HttpTests.instance
    request = test_http.HttpTests.request
    login = test_projects.ProjectTests.login
    register = test_projects.ProjectTests.register
    membership = test_projects.ProjectTests.membership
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
            projects = Path(tmp) / "projects"
            (projects / "studio").mkdir(parents=True)
            self.address, _ = self.instance("--project-root", projects, "--rpi-fixture", "missing-model")
            self.admin = self.login(self.address, "admin")
            project = self.register("studio", "studio", name="Studio")
            self.membership(project, "member", "execute", 1, "grant")
            self.membership(project, "peer", "execute", 2, "peer")
            (projects / "library").mkdir()
            library = self.register("library", "library", name="Library")
            self.membership(library, "peer", "view", 1, "view")
            timeline = self.address
            self.address, _ = self.instance("--project-root", projects, "--rpi-fixture", "histories")
            self.admin = self.login(self.address, "admin")
            project = self.register("studio", "import-target")
            route = "projects/" + project["id"] + "/histories"
            selected = self.request(self.address, route, 200, self.admin)[0]["items"][0]["id"]
            self.request(self.address, route + "/" + selected, 200, {**self.admin, "Idempotency-Key": "pick"},
                         dict(workspaceId=project["workspaceId"]), method="PUT")
            self.membership(project, "member", "view", 1, "history-viewer")
            shared = self.request(self.address, "sessions", 201, {**self.admin, "Idempotency-Key": "read"},
                                  dict(workspaceId=project["workspaceId"], profileId="mock",
                                       title="Review notes"))[0]
            self.request(self.address, f"sessions/{shared['id']}/members/member", 200,
                         {**self.admin, "If-Match": '"1"', "Idempotency-Key": "show"},
                         dict(scope="view", approve=False), method="PUT")
            history = self.address
            self.address, _ = self.instance("--project-root", projects, "--rpi-fixture", "histories")
            self.admin = self.login(self.address, "admin")
            target = self.register("library", "associate", name="Research")
            self.membership(target, "member", "view", 1, "view")
            with web.workspace(triple, base, True) as (work, env, run):
                env["YIWO_EVENTS"] = str(boot.ROOT / "crates/protocol/tests/fixtures/events-v1.json")
                env.update(YIWO_A=origins[0], YIWO_B=origins[1],
                           YIWO_C=f"http://127.0.0.1:{timeline[1]}",
                           YIWO_HISTORY=f"http://127.0.0.1:{history[1]}",
                           YIWO_IMPORT=f"http://127.0.0.1:{self.address[1]}")
                web.browser_tests(triple, work, env, run, "integration")


if __name__ == "__main__":
    test_server.SERVER = Path(sys.argv.pop(1)).resolve()
    unittest.main()
