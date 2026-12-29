"""DR-06. Compete for a disposable index through real Web and Rust clients."""

from concurrent.futures import ThreadPoolExecutor
from contextlib import closing, contextmanager
import hashlib
from http.client import HTTPConnection
from http.server import BaseHTTPRequestHandler, HTTPServer
import sqlite3
import threading

import test_scripts
import test_server
import test_session_client


def digest(value):
    return hashlib.sha256(value.encode()).hexdigest()


@contextmanager
def lost_replies(case):
    """Discard only completed action responses. Count every write and readback."""
    upstream = case.address
    trace = []

    class Relay(BaseHTTPRequestHandler):
        def log_message(self, *args):
            pass

        def do_GET(self):
            size = int(self.headers.get("Content-Length", 0))
            headers = {k: v for k, v in self.headers.items() if k.lower() != "host"}
            with closing(HTTPConnection(*upstream, timeout=5)) as client:
                client.request(self.command, self.path, self.rfile.read(size) if size else None, headers)
                response = client.getresponse()
                data = response.read()
                if self.path.endswith("/git/actions"):
                    trace.append(("write", digest(self.headers["idempotency-key"]), response.status))
                    if response.status == 200:
                        self.close_connection = True
                        return
                if "/git/actions/" in self.path:
                    trace.append(("read", digest(self.path.rsplit("/", 1)[1]), response.status))
                self.send_response(response.status)
                self.end_headers()
                self.wfile.write(data)

        do_POST = do_GET

    with HTTPServer(("127.0.0.1", 0), Relay) as server:
        loop = threading.Thread(target=server.serve_forever, kwargs=dict(poll_interval=0.02))
        loop.start()
        try:
            case.connect_client(server.server_address, case.server)
            case.identity = case.server + "/member@{}:{}".format(*server.server_address)
            yield trace
        finally:
            server.shutdown()
            loop.join(timeout=3)


def exercise(browser, winner):
    test_session_client.CLI = test_server.SERVER.with_name("yiwo" + test_server.SERVER.suffix)
    case = test_scripts.ScriptTests()
    try:
        case.setUp()
        case.membership(case.project, "member", "gitWrite", 2, "writer")
        repo = case.parent / "timeline"
        git = test_scripts.git_fixture(repo)
        git("switch", "-q", "managed")
        (repo / "file").write_bytes(b"next\n")
        git("commit", "-qam", "next")
        git("switch", "-q", "main")
        with closing(browser(case.address)) as web, lost_replies(case) as trace:
            web.call("git-open")
            compete(case, repo, git, web, trace, winner)
    finally:
        case.doCleanups()


def compete(case, repo, git, web, trace, winner):
    scope = dict(projectId=case.project["id"], workspaceId=case.project["workspaceId"])
    selected = repo / "file"
    external = repo / "other"
    tip = git("rev-parse", "managed")
    initial = git("rev-parse", "main")
    message = "confirmed\n\nsecond line"

    def contents():
        return {p.name: (p.lstat().st_mode, p.read_bytes()) for p in repo.iterdir() if p.name != ".git"}

    def snapshot():
        return (git("show-ref"), git("symbolic-ref", "HEAD"), git("rev-parse", "HEAD^{tree}"),
                (repo / ".git/index").read_bytes(), contents())

    def check_files(action, sentinel, before):
        # The branch switch publishes a private non-executable regular file.
        working = {"branchCreate": b"base\n", "branchSwitch": b"next\n",
                   "commit": b"unapproved\n"}.get(action, b"approved\n")
        expected = {"file": working, "other": sentinel}
        if action in ("stage", "unstage", "commit"):
            expected["kept"] = b"unrelated\n"
        after = contents()
        case.assertTrue({p: data for p, (_, data) in after.items()} == expected, "Unexpected file set or bytes")
        for name, (mode, _) in after.items():
            if action == "branchSwitch" and name == "file":
                case.assertEqual(mode, 0o100600)
            else:
                case.assertEqual(mode, before[4][name][0])
        indexed = {"file": {"branchCreate": b"base\n", "stage": b"approved\n",
                            "commit": b"approved\n"}.get(action, b"next\n")}
        if action in ("stage", "unstage"):
            indexed["kept"] = b"unrelated\n"
        rows = []
        for path, data in indexed.items():
            blob = git("hash-object", "--stdin", data=data)
            rows.append(f"100644 {blob} 0\t{path}\0".encode())
        case.assertTrue(git("ls-files", "--stage", "-z", raw=True) == b"".join(rows),
                        "Unexpected index paths, stages, modes or blob IDs")

    def attempts():
        with closing(sqlite3.connect(case.db)) as db:
            return {key.hex(): (actor, action, state, commit) for key, actor, action, state, commit in db.execute(
                "SELECT key_digest,user_id,action,outcome,commit_id FROM git_attempts "
                "LEFT JOIN git_results USING(attempt_id)")}

    def preview(action):
        before, prior = snapshot(), attempts()
        state = case.pipe("review", dict(target=scope["workspaceId"], query=dict(kind="status")))
        plan = dict(action=action, revision=state["revision"])
        if action in ("branchCreate", "branchSwitch"):
            plan.update(branch="topic")
            if action == "branchCreate":
                plan.update(startPoint="managed")
        else:
            plan.update(paths=["file"])
            if action == "commit":
                plan.update(message=message)
        draft = dict(scope, plan=plan)
        with ThreadPoolExecutor(1) as pool:
            other = pool.submit(web.call, "git-preview", action)
            view = case.pipe("git-preview", draft)
            peer = other.result(timeout=16)
        case.assertTrue(snapshot() == before and attempts() == prior, "Unconfirmed preview had effects")
        details = view["details"]
        case.assertTrue(peer["plan"] == plan == view["plan"])
        case.assertTrue((peer["head"], peer["index"], peer["worktree"]) ==
                        (details["head"], details["indexDigest"], details["worktreeDigest"]))
        if action == "commit":
            case.assertTrue(peer["tree"] == details["treeId"] and peer["author"] == details["author"])
            case.assertEqual(len(view["patches"]), 1)
            patch = view["patches"][0]["patch"]
            case.assertTrue("+approved" in patch and "unapproved" not in patch)
        return dict(draft, requestId=view["requestId"], previewId=view["previewId"],
                    confirmDigest=view["confirmDigest"]), details

    def reject_both(action, change):
        draft, _ = preview(action)
        change()
        changed = snapshot()
        prior = attempts()
        trace.clear()
        with ThreadPoolExecutor(1) as pool:
            pending = pool.submit(web.call, "git-confirm", "stale")
            case.pipe("git-confirm", draft, status=4)
            pending.result(timeout=16)
        case.assertTrue(trace == [("write", digest(draft["requestId"]), 409)])
        case.assertTrue(changed == snapshot() and prior == attempts(), "Stale confirmation had effects")

    def publish(action):
        draft, details = preview(action)
        key = digest(draft["requestId"])
        prior = attempts()
        trace.clear()
        if winner == "web":
            effect = web.call("git-confirm", "drop")
            after = snapshot()
            case.pipe("git-confirm", draft, status=4)
            case.assertTrue(trace == [("write", key, 409)])
        else:
            reply = case.pipe("git-confirm", draft)
            case.assertTrue(reply["state"] == "completed" and reply["requestId"] == draft["requestId"])
            case.assertTrue(trace == [("write", key, 200), ("read", key, 200)])
            effect = key
            after = snapshot()
            web.call("git-confirm", "stale")
            query = dict(scope, requestId=draft["requestId"])
            case.assertTrue(case.pipe("git-receipt", query) == reply)
            case.pipe("git-receipt", query, actor=case.login(case.address, "member"), status=3)
            case.assertTrue(trace[2:] == [("read", key, 200), ("read", key, 404)])
        case.assertTrue(snapshot() == after, "Losing client changed the repository")
        actor = "first" if winner == "web" else "member"
        commit = git("rev-parse", "HEAD") if action == "commit" else None
        case.assertTrue(effect not in prior and attempts() ==
                        {**prior, effect: (actor, action, "completed", commit)}, "Unexpected durable effects")
        return draft, details

    for action in ("branchCreate", "branchSwitch", "stage", "unstage", "commit"):
        sentinel = (action + "\n").encode()
        external.write_bytes(sentinel)
        if action == "branchSwitch":
            reject_both(action, lambda: git("update-ref", "refs/heads/topic", initial, tip))
            git("update-ref", "refs/heads/topic", tip, initial)
            occupied = case.parent / "occupied"
            reject_both(action, lambda: git("worktree", "add", "-q", str(occupied), "topic"))
            case.assertTrue((occupied / "file").read_bytes() == b"next\n")
            git("worktree", "remove", str(occupied))
        if action == "stage":
            (repo / "kept").write_bytes(b"unrelated\n")
            git("add", "kept")
            selected.write_bytes(b"proposed\n")
            state = case.pipe("review", dict(target=scope["workspaceId"], query=dict(kind="status")))
            before = snapshot()
            for paths in ([], ["file", "file"]):
                bad = dict(action="stage", paths=paths, revision=state["revision"])
                case.pipe("git-preview", dict(scope, plan=bad), status=2)
            case.assertTrue(snapshot() == before)
            reject_both(action, lambda: selected.write_bytes(b"approved\n"))
        if action == "unstage" and winner == "cli":
            # The member's successful CLI stage cannot grant Web ownership.
            before, prior = snapshot(), attempts()
            indexed = git("ls-files", "--stage", "-z", raw=True)
            web.call("git-protected")
            case.assertTrue(snapshot() == before and attempts() == prior)
            # The fixture withdraws its own change. Establish a Web receipt
            # before racing both clients on the same unstage preview.
            git("restore", "--staged", "--", "file")
            trace.clear()
            web.call("git-preview", "stage")
            effect = web.call("git-confirm", "drop")
            case.assertTrue(trace == [] and attempts() ==
                            {**prior, effect: ("first", "stage", "completed", None)})
            restored = snapshot()
            case.assertTrue(restored[:3] == before[:3] and restored[4] == before[4])
            case.assertEqual(git("ls-files", "--stage", "-z", raw=True), indexed)
        if action == "commit":
            git("restore", "--staged", "--", "kept")
            git("add", "file")
            selected.write_bytes(b"unapproved\n")
        reject_both(action, lambda: git("add", "other"))
        # Restore only the external writer's own entry after comparing both refusals.
        git("restore", "--staged", "--", "other")
        before = snapshot()
        draft, details = publish(action)
        check_files(action, sentinel, before)
        case.assertEqual(git("branch", "--show-current"), "main" if action == "branchCreate" else "topic")
        case.assertTrue(git("rev-parse", "main") == initial and git("rev-parse", "managed") == tip)
        case.assertTrue(git("for-each-ref", "--format=%(refname)") ==
                        "refs/heads/main\nrefs/heads/managed\nrefs/heads/topic")
        if action != "commit":
            case.assertTrue(git("rev-parse", "topic") == tip)
        if action == "branchCreate":
            case.assertTrue(snapshot()[3] == before[3])
        if action == "commit":
            case.assertTrue(snapshot()[3] == before[3])
            case.assertTrue(git("rev-list", "--parents", "-1", "HEAD").split()[1:] == [tip])
            case.assertTrue(details["head"] == tip)
            case.assertTrue(git("rev-parse", "HEAD^{tree}") == details["treeId"])
            case.assertTrue(git("show", "HEAD:file", raw=True) == b"approved\n")
            commit = git("cat-file", "commit", "HEAD", raw=True)
            case.assertTrue(commit.partition(b"\n\n")[2] == message.encode())
            author = details["author"]
            case.assertTrue(git("log", "-1", "--format=%an <%ae>") == f'{author["name"]} <{author["email"]}>')
            case.assertEqual(git("rev-list", "--count", "HEAD"), "3")
            if winner == "cli":
                case.membership(case.project, "member", "view", 3, "revoke")
                case.pipe("git-receipt", dict(scope, requestId=draft["requestId"]), status=3)
    case.assertEqual(len(attempts()), 6 if winner == "cli" else 5)
    case.assertEqual(len(trace), 1 if winner == "web" else 4)
