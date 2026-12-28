"""Run the production client against independent, disposable loopback services."""

from contextlib import closing
import os
import sqlite3
import subprocess
from pathlib import Path
import sys
import tempfile
import time
import unittest

from tools import bootstrap as boot, web

sys.path.insert(0, str(boot.ROOT / "tools"))
import test_http
import test_projects
import test_server
import test_session_client


class BrowserTests(unittest.TestCase):
    instance = test_http.HttpTests.instance
    request = test_http.HttpTests.request
    login = test_projects.ProjectTests.login
    register = test_projects.ProjectTests.register
    membership = test_projects.ProjectTests.membership

    def administration(self, projects):
        self.account_ids = {name: f"{i:032x}" for i, name in
                            enumerate(["admin", "member", "peer", "setup", "temporary"], 1)}
        self.address, _ = self.instance("--project-root", projects)
        self.admin = self.login(self.address, "admin")
        project = self.register("studio", "manage", name="Studio")
        self.membership(project, self.account_ids["member"], "execute", 1, "initial")
        del self.account_ids
        return f"http://127.0.0.1:{self.address[1]}"
    run_mock = True

    def contention(self, projects):
        self.address, db = self.instance("--project-root", projects, "--mock-runtime", "interactive")
        self.admin = self.login(self.address, "admin")
        project = self.register("studio", "contention")
        self.membership(project, "member", "execute", 1, "grant")
        sid = self.request(self.address, "sessions", 201, {**self.admin, "Idempotency-Key": "race"},
                           dict(workspaceId=project["workspaceId"], profileId="mock", title="Contended"))[0]["id"]
        path = f"sessions/{sid}"
        self.request(self.address, path + "/members/member", 200,
                     {**self.admin, "If-Match": '"1"', "Idempotency-Key": "decision"},
                     dict(scope="control", approve=True), method="PUT")
        state = self.request(self.address, path + "/snapshot", 200, self.admin)[0]
        return dict(YIWO_RACE_SESSION=sid, YIWO_RACE_BINDING=state["binding"]["bindingId"],
                    YIWO_RACE_DB=str(db), YIWO_RACE_PORT=str(self.address[1]),
                    YIWO_RACE_PYTHON=sys.executable, YIWO_RACE_CLI=str(test_server.SERVER.with_name("yiwo")),
                    YIWO_RACE_DRIVER=str(boot.ROOT / "tools/contention.py"))

    def verify_contention(self, race):
        with closing(sqlite3.connect(race["YIWO_RACE_DB"])) as db:
            rows = db.execute("SELECT operation,client,user_id FROM commands ORDER BY revision").fetchall()
            self.assertEqual(rows, [("turn.start", "cli", "first"), ("queue.add", "web", "first"),
                                    ("queue.update", "cli", "first"), ("queue.cancel", "web", "first"),
                                    ("approval.respond", "cli", "member")])
            self.assertEqual(db.execute("SELECT count(*) FROM dispatch_attempts").fetchone(), (1,))
            self.assertEqual(db.execute("SELECT kind,state FROM interaction_requests "
                                        "WHERE attempted_at IS NOT NULL").fetchall(), [("approval", "completed")])
            self.assertEqual(db.execute("SELECT count(*) FROM events WHERE kind='tool.started'").fetchone(), (0,))
            self.assertEqual(db.execute("SELECT state FROM queue_entries JOIN outbox USING(command_id)").fetchall(),
                             [("cancelled",)])

    def blocked_queue(self, project, title="Blocked history"):
        session = self.request(self.address, "sessions", 201, {**self.admin, "Idempotency-Key": title.replace(" ", "-")},
                               dict(workspaceId=project["workspaceId"], profileId="mock", title=title))[0]["id"]
        path = f"sessions/{session}"

        def snapshot():
            return self.request(self.address, path + "/snapshot", 200, self.admin)[0]

        def submit(operation, revision, **payload):
            self.request(self.address, path + "/commands", 202, self.admin, dict(
                kind="command", version=1, sessionId=session, id=operation, expectedRevision=revision,
                type=operation, payload=payload))

        submit("turn.start", 1, content=[dict(type="text", text="first")])
        deadline = time.monotonic() + 5
        while not (state := snapshot())["approvals"]:
            self.assertLess(time.monotonic(), deadline)
            time.sleep(.02)
        submit("queue.add", state["revision"], bindingId=state["binding"]["bindingId"],
               content=[dict(type="text", text="held")])
        if title == "Review attempt":
            self.request(self.address, path + "/commands", 202, self.admin, dict(
                kind="command", version=1, sessionId=session, id="another", expectedRevision=snapshot()["revision"],
                type="queue.add", payload=dict(bindingId=state["binding"]["bindingId"],
                                               content=[dict(type="text", text="held")])))
        self.address = self.restart()
        self.admin = self.login(self.address, "admin")
        state = snapshot()
        if title != "Blocked history":
            self.assertEqual(state["activeTurn"]["state"], "unknown")
            return session
        submit("dispatch.resolve", state["revision"], decision="closeWithoutRetry", acknowledgeRisk=True,
               attemptId=state["dispatches"][0]["attemptId"])
        self.assertEqual(snapshot()["queue"][0]["state"], "blocked")

    def reconciliation(self, projects):
        self.address, db = self.instance("--project-root", projects, "--mock-runtime", "interactive")
        self.admin = self.login(self.address, "admin")
        project = self.register("studio", "recovery")
        review = self.blocked_queue(project, "Review attempt")
        stale = self.blocked_queue(project, "Stale generation")
        # Simulate a newer fenced writer without changing the session revision.
        with closing(sqlite3.connect(db)) as conn, conn:
            changed = conn.execute("UPDATE native_leases SET generation=generation+1 WHERE holder IS NULL "
                                   "AND (namespace,native_id) IN (SELECT namespace,native_id FROM bindings "
                                   "WHERE session_id=?)", (stale,)).rowcount
            self.assertEqual(changed, 1)
        return f"http://127.0.0.1:{self.address[1]}", db, review, stale

    def handoff_service(self, projects, *, lost=False):
        options = ("--mock-handoff", "lose-reply") if lost else ()
        self.address, db = self.instance("--project-root", projects, *options)
        self.admin = self.login(self.address, "admin")
        project = self.register("studio", "transfer", name="Studio")
        self.membership(project, "member", "execute", 1, "grant")
        self.request(self.address, f"projects/{project['id']}/profiles/mock-other", 200,
                     {**self.admin, "Idempotency-Key": "alias"},
                     dict(name="Second", environment="alternate", executable="mock", model="compact"), method="PUT")
        member = self.login(self.address, "member")
        url = f"http://127.0.0.1:{self.address[1]}"
        for name in (("unknown",) if lost else ("transfer", "expiry", "receipt")):
            self.request(self.address, "sessions", 201, {**member, "Idempotency-Key": name},
                         dict(workspaceId=project["workspaceId"], profileId="mock", title=name))
        if lost:
            return dict(YIWO_LOST_SWITCH=url, YIWO_LOST_SWITCH_DB=str(db))
        return dict(YIWO_SWITCH=url, YIWO_SWITCH_DB=str(db))

    def verify_reconciliation(self, db, review, stale):
        with closing(sqlite3.connect(db)) as conn:
            self.assertEqual(conn.execute("SELECT session_id, state FROM turns ORDER BY state").fetchall(),
                             [(review, "closed"), (stale, "unknown")])
            self.assertEqual(conn.execute("SELECT count(*) FROM dispatch_attempts").fetchone(), (2,))
            self.assertEqual(conn.execute("SELECT count(*) FROM dispatch_resolutions "
                                          "WHERE risk_confirmed=1 AND decision='closeWithoutRetry'").fetchone(), (1,))
            self.assertEqual(conn.execute("SELECT state FROM queue_entries JOIN outbox USING(command_id) "
                                          "ORDER BY state").fetchall(), [("blocked",), ("blocked",), ("cancelled",)])

    def git_controls(self, projects):
        repo = projects / "controls"
        repo.mkdir(parents=True)
        env = {k: v for k, v in os.environ.items() if not k.startswith("GIT_")}
        env.update(GIT_CONFIG_NOSYSTEM="1", GIT_CONFIG_GLOBAL=os.devnull)

        def git(*args):
            return subprocess.run(["git", *args], cwd=repo, env=env, capture_output=True,
                                  timeout=8, check=True).stdout.decode().strip()

        git("init", "-q", "--initial-branch=main", "--template=")
        git("config", "user.name", "Fixture")
        git("config", "user.email", "web@example.invalid")
        (repo / "file").write_bytes(b"initial\n")
        git("add", ".")
        git("commit", "-qm", "base")
        oid = git("rev-parse", "HEAD")
        git("branch", "dirty")
        git("branch", "clean")
        self.address, database = self.instance("--project-root", projects)
        self.admin = self.login(self.address, "admin")
        project = self.register("controls", "controls", name="Controls")
        self.membership(project, "member", "view", 1, "reader")
        self.membership(project, "peer", "gitWrite", 2, "writer")
        try:
            tree = self.request(self.address, f"projects/{project['id']}/worktrees", 200,
                                {**self.admin, "Idempotency-Key": "tree"},
                                dict(action="create", branch="dirty", expectedOid=oid, confirm=True))[0]
        except AssertionError:
            with closing(sqlite3.connect(database)) as db:
                counts = db.execute("SELECT (SELECT count(*) FROM worktree_attempts), "
                                    "(SELECT count(*) FROM worktree_results)").fetchone()
                print("Worktree attempts and results", counts, flush=True)
            raise
        marker = projects / ("yiwo-" + tree["workspaceId"]) / "untracked"
        marker.write_bytes(b"preserve")
        return dict(YIWO_CONTROLS=f"http://127.0.0.1:{self.address[1]}", YIWO_REPO=str(repo),
                    YIWO_MARKER=str(marker), YIWO_CONTROLS_PROJECT=project["id"])

    def file_review(self, projects):
        repo = projects / "review"
        repo.mkdir(parents=True)
        env = {k: v for k, v in os.environ.items() if not k.startswith("GIT_")}
        env.update(GIT_CONFIG_NOSYSTEM="1", GIT_CONFIG_GLOBAL=os.devnull)

        def git(*args):
            subprocess.run(["git", *args], cwd=repo, env=env, capture_output=True, timeout=8, check=True)

        git("init", "-q", "--initial-branch=main", "--template=")
        (repo / "code").mkdir()
        source = repo / "code/a + b.rs"
        source.write_bytes(b"fn old() {}\n")
        (repo / "large.bin").write_bytes(bytes(2 * 1024 * 1024))
        for i in range(80):
            (repo / f"row-{i:02}.txt").write_bytes(b"sample\n")
        git("add", ".")
        git("-c", "user.name=Fixture", "-c", "user.email=web@example.invalid", "commit", "-qm", "base")
        git("branch", "spare")
        source.write_bytes(b"fn staged() {}\n")
        git("add", ".")
        source.write_bytes(b"fn private_marker() {}\n// <img src=x>\n" + b" " * 17000 + b"tail_marker")
        self.account_ids = {name: f"{i:032x}" for i, name in
                            enumerate(["admin", "member", "peer", "setup", "temporary"], 1)}
        self.address, _ = self.instance("--project-root", projects, "--mock-runtime", "changes")
        self.admin = self.login(self.address, "admin")
        project = self.register("review", "review", name="Review project")
        self.membership(project, self.account_ids["member"], "view", 1, "grant")
        del self.account_ids
        sid = self.request(self.address, "sessions", 201, {**self.admin, "Idempotency-Key": "create"},
                           dict(workspaceId=project["workspaceId"], profileId="mock", title="Origins"))[0]["id"]
        self.request(self.address, f"sessions/{sid}/commands", 202, self.admin, dict(
            kind="command", version=1, sessionId=sid, id="start", expectedRevision=1,
            type="turn.start", payload=dict(content=[dict(type="text", text="review")])))
        deadline = time.monotonic() + 6
        while not self.request(self.address, f"sessions/{sid}/changes", 200, self.admin)[0]["items"]:
            self.assertLess(time.monotonic(), deadline)
            time.sleep(.05)
        def snapshot():
            return self.request(self.address, f"sessions/{sid}/snapshot", 200, self.admin)[0]

        while snapshot()["activeTurn"]:
            self.assertLess(time.monotonic(), deadline)
            time.sleep(.05)
        # Leave a second turn unresolved in the same session as the evidence.
        self.address = self.restart("--project-root", projects, "--mock-runtime", "interactive")
        self.admin = self.login(self.address, "admin")
        self.request(self.address, f"sessions/{sid}/commands", 202, self.admin, dict(
            kind="command", version=1, sessionId=sid, id="next", expectedRevision=snapshot()["revision"],
            type="turn.start", payload=dict(content=[dict(type="text", text="second")])))
        deadline = time.monotonic() + 6
        while not snapshot()["approvals"]:
            self.assertLess(time.monotonic(), deadline)
            time.sleep(.05)
        self.address = self.restart()
        self.admin = self.login(self.address, "admin")
        self.assertEqual(snapshot()["activeTurn"]["state"], "unknown")
        self.request(self.address, "sessions", 201, {**self.admin, "Idempotency-Key": "open"},
                     dict(workspaceId=project["workspaceId"], profileId="mock", title="Other session"))
        return dict(YIWO_REVIEW=f"http://127.0.0.1:{self.address[1]}", YIWO_REVIEW_PROJECT=project["id"])

    def registration(self, folder):
        allowed = folder / "registration"
        (allowed / "private-plain").mkdir(parents=True)
        (allowed / "private-lost").mkdir()
        (folder / "outside-private").mkdir()
        address, _ = self.instance("--project-root", allowed)
        self.registration_address = address
        env = {"YIWO_REGISTRATION": f"http://127.0.0.1:{address[1]}"}
        if os.name == "posix":
            repo = allowed / "private-repo"
            subprocess.run(["git", "init", "--quiet", "--template=", str(repo)],
                           env={k: v for k, v in os.environ.items() if not k.startswith("GIT_")},
                           timeout=5, check=True)
            test_session_client.CLI = test_server.SERVER.with_name("yiwo")
            actor = self.login(address, "admin")
            server = self.request(address, "server", 200, actor)[0]["serverId"]
            test_session_client.Device.connect_client(self, address, server, "admin")
            def register(name, root, key, status):
                return test_session_client.Device.call(
                    self, "register", "--name", name, "--key", key, group="project",
                    project_root=root, status=status)
            register("Denied", "../outside-private", "denied", 5)
            project = register("Repository", "private-repo", "repo", 0)
            self.assertEqual(project, register("Repository", "private-repo", "repo", 0))
            env["YIWO_GIT_WORKSPACE"] = project["workspaceId"]
        return env

    def verify_registration(self):
        address = self.registration_address
        actor = self.login(address, "admin")
        items = self.request(address, "projects", 200, actor)[0]["items"]
        self.assertEqual(sorted(p["name"] for p in items),
                         ["Plain", "Recovered", "Repository"] if os.name == "posix" else ["Plain", "Recovered"])
        if os.name == "posix":
            result = test_session_client.Device.call(self, "list", group="project")
            self.assertEqual(result["items"], items)
            self.assertNotIn("private-", str(result))

    def login_origins(self, folder):
        origins = []
        for host in ("127.0.0.1", "localhost"):
            key = folder / host
            key.write_bytes(os.urandom(32))
            key.chmod(0o600)
            address, _ = self.instance("--mfa-key-file", str(key))
            origins.append(f"http://{host}:{address[1]}")
        return origins

    def sign_in(self):
        """Explicitly selected standalone check with its own users and profile."""
        triple = boot.host()
        base = boot.environment(boot.BUILD)
        with tempfile.TemporaryDirectory(dir=boot.BUILD / "tmp") as tmp:
            first, second = self.login_origins(Path(tmp))
            policy, database = self.instance("--mock-turns", "2", "--mock-residents", "16")
            with web.workspace(triple, base, True) as (work, env, run):
                env.update(YIWO_A=first, YIWO_B=second, YIWO_PROFILE_DB=str(database),
                           YIWO_PROFILE=str(Path(tmp) / "renewal-profile"),
                           YIWO_SETTINGS=f"http://127.0.0.1:{policy[1]}", YIWO_SETTINGS_STAGE="edit")
                web.browser_tests(triple, work, env, run, "integration/login.spec.ts")
                web.browser_tests(triple, work, env, run, "integration/renewal.spec.ts")
                self.restart_profile(database, triple, work, env, run)

    def restart_profile(self, database, triple, work, env, run, *, settings=False):
        with closing(sqlite3.connect(database)) as db, db:
            db.execute("UPDATE device_tokens SET issued_at=1,access_until=901")
        policy = self.restart()
        env.update(YIWO_SETTINGS=f"http://127.0.0.1:{policy[1]}", YIWO_SETTINGS_STAGE="reset")
        if settings:
            web.browser_tests(triple, work, env, run, "integration/settings.spec.ts")
        web.browser_tests(triple, work, env, run, "integration/renewal.spec.ts")

    def test_browser(self):
        triple = boot.host()
        base = boot.environment(boot.BUILD)
        with tempfile.TemporaryDirectory(dir=boot.BUILD / "tmp") as tmp:
            registration = self.registration(Path(tmp))
            origins = self.login_origins(Path(tmp))
            projects = Path(tmp) / "projects"
            (projects / "studio").mkdir(parents=True)
            (projects / "studio" / "same.txt").write_text("project")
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
            import_port = self.address[1]
            actions = {}
            fixture_sessions = {}
            for mode in ("interactive", "follow-up"):
                self.address, db = self.instance("--project-root", projects, "--mock-runtime", mode)
                self.admin = self.login(self.address, "admin")
                project = self.register("studio", mode, name="Studio")
                self.membership(project, "member", "execute", 1, "grant")
                self.membership(project, "peer", "execute", 2, "add-peer")
                if mode == "interactive":
                    self.blocked_queue(project)
                # Provision test-only profiles outside the production model chooser.
                for key in (("approve", "deny", "input") if mode == "interactive" else ("steer", "follow")):
                    fixture_sessions["YIWO_CASE_" + key.upper()] = self.request(
                        self.address, "sessions", 201, {**self.admin, "Idempotency-Key": key},
                        dict(workspaceId=project["workspaceId"], profileId="mock", title=key))[0]["id"]
                actions[mode] = (f"http://127.0.0.1:{self.address[1]}", db)
            handoff = self.handoff_service(projects)
            handoff.update(self.handoff_service(projects, lost=True))
            controls = self.git_controls(projects)
            review = self.file_review(projects)
            recovery = self.reconciliation(projects)
            race = self.contention(projects) if os.name == "posix" else {}
            self.address, _ = self.instance("--project-root", projects, "--mock-runtime", "interactive")
            self.admin = self.login(self.address, "admin")
            inbox = self.register("studio", "inbox", name="Studio")
            self.membership(inbox, "member", "execute", 1, "grant")
            self.membership(inbox, "peer", "execute", 2, "peer")
            inbox_url = f"http://127.0.0.1:{self.address[1]}"
            uploads = test_projects.CodexReplayTests()
            self.addCleanup(uploads.doCleanups)
            uploads.setUp()
            reading = uploads.parent / "repo/reading.txt"
            reading.write_text("".join(f"row {i}\n" for i in range(140)))
            administration = self.administration(projects)
            policy, policy_db = self.instance("--mock-turns", "2", "--mock-residents", "16")
            with web.workspace(triple, base, True) as (work, env, run):
                env["YIWO_ADMINISTRATION"] = administration
                env["YIWO_PROFILE_DB"] = str(policy_db)
                env["YIWO_PROFILE"] = str(Path(tmp) / "renewal-profile")
                env["YIWO_INBOX"] = inbox_url
                env["YIWO_READING"] = str(reading)
                env["YIWO_UPLOADS"] = f"http://127.0.0.1:{uploads.address[1]}"
                env.update(YIWO_SETTINGS=f"http://127.0.0.1:{policy[1]}", YIWO_SETTINGS_STAGE="edit")
                env.update(fixture_sessions)
                env.update(registration, **review, **controls)
                env.update(race, **handoff, YIWO_RECOVERY=recovery[0])
                env.update(YIWO_INTERACTIVE=actions["interactive"][0], YIWO_LIVE=actions["follow-up"][0])
                env["YIWO_EVENTS"] = str(boot.ROOT / "crates/protocol/tests/fixtures/events-v1.json")
                env.update(YIWO_A=origins[0], YIWO_B=origins[1],
                           YIWO_C=f"http://127.0.0.1:{timeline[1]}",
                           YIWO_HISTORY=f"http://127.0.0.1:{history[1]}",
                           YIWO_IMPORT=f"http://127.0.0.1:{import_port}")
                web.browser_tests(triple, work, env, run, "integration")
                self.restart_profile(policy_db, triple, work, env, run, settings=True)
            self.assertEqual(uploads.received(), ["thread/start"])
            with closing(sqlite3.connect(uploads.db)) as db:
                self.assertEqual(db.execute("SELECT count(*) FROM attachments").fetchone(), (0,))
            self.verify_registration()
            self.verify_reconciliation(*recovery[1:])
            if race:
                self.verify_contention(race)
            with closing(sqlite3.connect(actions["interactive"][1])) as db:
                self.assertEqual(db.execute("SELECT kind,count(*) FROM interaction_requests WHERE attempted_at IS NOT NULL "
                                            "GROUP BY kind ORDER BY kind").fetchall(), [("approval", 2), ("input", 2)])
                self.assertEqual(db.execute("SELECT count(*) FROM dispatch_attempts JOIN commands USING(command_id) "
                                            "WHERE operation LIKE 'queue.%'").fetchone(), (0,))
            with closing(sqlite3.connect(actions["follow-up"][1])) as db:
                self.assertEqual(db.execute("SELECT operation,count(*) FROM dispatch_attempts JOIN commands USING(command_id) "
                                            "GROUP BY operation ORDER BY operation").fetchall(),
                                 [("turn.follow_up", 1), ("turn.start", 2), ("turn.steer", 1)])
                self.assertEqual(db.execute("SELECT count(*) FROM queue_entries").fetchone(), (0,))


if __name__ == "__main__":
    fresh = sys.argv[1:2] == ["--fresh-workspace"]
    if fresh:
        sys.argv.pop(1)
    test_server.SERVER = Path(sys.argv.pop(1)).resolve()
    if fresh:
        boot.reject_links(boot.BUILD)
        with tempfile.TemporaryDirectory(dir=boot.BUILD) as tmp:
            # The test, Web tooling and its caches all use the same private root.
            boot.BUILD = Path(tmp)
            unittest.main()
    else:
        unittest.main()
