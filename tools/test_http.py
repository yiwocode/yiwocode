"""Two independent loopback instances with disposable users and devices."""

from contextlib import closing
from http.client import BadStatusLine, HTTPConnection, HTTPSConnection
import base64
import hashlib
import os
import shutil
import ssl
import subprocess
import json
from pathlib import Path
import sqlite3
import sys
import unittest
from unittest.mock import patch

import test_server


def tls_fixture(root, ip="127.0.0.1", host=None, *, purpose="serverAuth"):
    """Create a private test CA and an unrelated service identity in disposable storage."""
    def openssl(*args):
        subprocess.run(["openssl", *args], cwd=root, check=True, timeout=10,
                       stdin=subprocess.DEVNULL, capture_output=True)

    create = ("req", "-new", "-newkey", "ec", "-pkeyopt", "ec_paramgen_curve:P-256", "-nodes")
    openssl(*create, "-x509", "-keyout", "ca.key", "-out", "ca.pem", "-days", "1",
            "-subj", "/CN=Test CA", "-addext", "basicConstraints=critical,CA:true",
            "-addext", "keyUsage=critical,keyCertSign,cRLSign",
            "-addext", "subjectKeyIdentifier=hash")
    openssl(*create, "-keyout", "server.key", "-out", "server.csr", "-subj", "/CN=Test")
    (root / "extensions").write_text(
        f"subjectAltName=IP:{ip},DNS:service.test\nextendedKeyUsage={purpose}\n"
        "basicConstraints=critical,CA:false\nsubjectKeyIdentifier=hash\nauthorityKeyIdentifier=keyid:always\n")
    openssl("x509", "-req", "-in", "server.csr", "-CA", "ca.pem", "-CAkey", "ca.key",
            "-set_serial", "2", "-days", "1", "-extfile", "extensions", "-out", "server.pem")
    (root / "factor").write_bytes(os.urandom(32))
    for name in ("ca.pem", "server.pem", "server.key", "factor"):
        (root / name).chmod(0o600)
    return ["--allow-non-loopback", "--listen", f"{ip}:0", "--tls-host", host or ip,
            "--tls-cert-file", root / "server.pem", "--tls-key-file", root / "server.key",
            "--tls-ca-file", root / "ca.pem", "--mfa-key-file", root / "factor"]


class HttpTests(unittest.TestCase):
    def instance(self, *args, working_dir=None):
        harness = test_server.ServerTests()
        harness.setUp()
        if not getattr(self, "run_mock", False):
            # Earlier boundary probes inspect queued work before dispatch.
            harness.env["YIWO_MOCK_RUNTIME"] = "paused"
        self.addCleanup(harness.doCleanups)
        harness.stop(harness.start()[0])
        # Synthetic verifier for a public fixture password. No user config or credentials.
        verifier = ("$argon2id$v=19$m=19456,t=2,p=1$9SFBtk00WkyevMWrVfzW+A$"
                    "gud7zP2k1l4q3dkpb2YQZlecmOWpZ9Z+8P/4AQHh6Yw")
        with closing(sqlite3.connect(harness.database)) as db, db:
            ids = getattr(self, "account_ids", {})
            first = ids.get("admin", "first")
            db.execute("INSERT INTO users VALUES (?, 'admin', 'Admin', ?, 1)", (first, verifier))
            db.execute("INSERT INTO password_policy(user_id) VALUES (?)", (first,))
            db.execute("INSERT INTO bootstrap_audit(event_id, server_id, action, resource_type, "
                       "request_id, result, reason, created_user_id) "
                       "SELECT lower(hex(randomblob(16))), server_id, 'admin.init', 'server', "
                       "lower(hex(randomblob(16))), 'created', 'first_admin', ? FROM server_meta", (first,))
            for name in ("member", "peer", "setup", "temporary"):
                user = ids.get(name, name)
                db.execute("INSERT INTO users VALUES (?, ?, 'Member', ?, 1)", (user, name, verifier))
                db.execute("INSERT INTO password_policy(user_id, enroll_required) VALUES (?, ?)",
                           (user, int(name == "setup")))
            db.execute("UPDATE password_policy SET temporary_until=4102444800 WHERE user_id=?",
                       (ids.get("temporary", "temporary"),))
            if ids:
                db.execute("UPDATE users SET role='Viewer' WHERE user_id=?", (ids["peer"],))
            if getattr(self, "settings_accounts", False):
                db.execute("UPDATE users SET role='Admin' WHERE user_id='peer'")
                db.execute("UPDATE users SET role='Viewer' WHERE user_id='member'")
        harness.working_dir = working_dir
        harness.service_input = getattr(self, "service_input", None)
        harness.env.update(getattr(self, "service_settings", {}))
        proc, address = harness.start(*args)
        self.ready = harness.ready
        self.server_process = proc

        def restart(*replacement):
            nonlocal proc
            harness.stop(proc)
            proc, new_address = harness.start(*(replacement or args))
            self.server_process = proc
            return new_address

        self.restart = restart
        self.addCleanup(lambda: harness.stop(proc) if proc.poll() is None else None)
        return address, harness.database

    def request(self, address, path, status, headers=None, body=None, version=1, method=None):
        method = method or ("GET" if body is None else "POST")
        payload = body if body in (None, b"") else json.dumps(body)
        tls = getattr(self, "test_tls", None)
        connection = (HTTPSConnection(*address, timeout=8, context=tls) if tls is not None
                      else HTTPConnection(*address, timeout=8))
        with closing(connection) as conn:
            conn.request(method, f"/api/v{version}/" + path, payload,
                         {"Content-Type": "application/json", **(headers or {})})
            response = conn.getresponse()
            self.assertIn(response.status, status if isinstance(status, tuple) else (status,), path)
            status = response.status
            self.assertEqual(response.getheader("Cache-Control"), "no-store")
            data = response.read()
            self.assertFalse(b"fixture-password" in data)
            obj = json.loads(data) if data else {}
            if status >= 400:
                self.assertEqual(obj["kind"], "error")
                self.assertNotIn("serverId", obj)
                self.assertFalse(response.getheader("Set-Cookie"))
            cookies = {}
            for field, value in response.getheaders():
                if field.lower() == "set-cookie":
                    self.assertTrue("HttpOnly" in value and "SameSite=Strict" in value)
                    self.assertFalse("Domain=" in value)
                    if tls is not None:
                        self.assertIn("Secure", value.split("; "))
                    name, token = value.split(";", 1)[0].split("=", 1)
                    if token:
                        self.assertFalse(token.encode() in data)
                        cookies[name] = token
            return obj, cookies

    def test_notification_browser(self):
        address, db = self.instance()
        origin = {"Origin": f"http://{address[0]}:{address[1]}"}
        csrf, cookies = self.request(address, "auth/csrf", 200, origin)
        pre = {**origin, "Cookie": "yiwo_pre=" + cookies["yiwo_pre"], "X-CSRF-Token": csrf["csrfToken"]}
        login = dict(username="member", password="fixture-password", clientKind="web")
        _, cookies = self.request(address, "auth/login", 200, pre, login)
        web = {**origin, "Cookie": "yiwo_session=" + cookies["yiwo_session"]}
        token, _ = self.request(address, "auth/csrf", 200, web)
        cli = self.request(address, "auth/login", 200, {}, dict(login, clientKind="cli"))[0]
        second = {"Authorization": "Bearer " + cli["accessToken"]}
        with closing(sqlite3.connect(db)) as conn:
            conn.execute("CREATE TRIGGER reject_notice BEFORE INSERT ON notifications "
                         "BEGIN SELECT RAISE(ABORT,'fixture'); END")
            self.request(address, "auth/logout", (500, 503), second, b"")
            conn.execute("DROP TRIGGER reject_notice")
        self.assertFalse(self.request(address, "notifications", 200, second)[0]["items"])
        self.request(address, "auth/logout", 204, second, b"")
        item, = self.request(address, "notifications", 200, web)[0]["items"]
        self.assertEqual(item["kind"], "auth")
        path = "notifications/" + item["id"] + "/read"
        headers = {**web, "Idempotency-Key": "seen"}
        self.request(address, path, 403, headers, b"")
        headers["X-CSRF-Token"] = token["csrfToken"]
        self.request(address, path, 400, headers, {"userId": "peer"})
        self.assertFalse(self.request(address, "notifications", 200, web)[0]["items"][0]["read"])
        self.request(address, path, 200, headers, b"")
        self.assertTrue(self.request(address, "notifications", 200, web)[0]["items"][0]["read"])

    def test_settings_browser(self):
        address, _ = self.instance()
        origin = {"Origin": f"http://{address[0]}:{address[1]}"}
        csrf, cookies = self.request(address, "auth/csrf", 200, origin)
        pre = {**origin, "Cookie": "yiwo_pre=" + cookies["yiwo_pre"], "X-CSRF-Token": csrf["csrfToken"]}
        login = dict(username="admin", password="fixture-password", clientKind="web")
        _, cookies = self.request(address, "auth/login", 200, pre, login)
        browser = {**origin, "Cookie": "yiwo_session=" + cookies["yiwo_session"]}
        token, _ = self.request(address, "auth/csrf", 200, browser)
        protected = {**browser, "X-CSRF-Token": token["csrfToken"]}
        self.request(address, "settings", 200, browser)
        auth = dict(action="settings", password=login["password"])
        self.request(address, "auth/reauth", 403, browser, auth)
        grant, _ = self.request(address, "auth/reauth", 200, protected, auth)
        headers = {**browser, "If-Match": '"1"', "Idempotency-Key": "browser",
                   "X-Recent-Auth": grant["recentAuth"]}
        body = dict(changes=dict(approval="deny", approvalTimeoutMinutes=2))
        self.request(address, "settings", 403, headers, body, method="PATCH")
        headers.update(protected)
        self.request(address, "settings", 400, headers, {"changes": {}}, method="PATCH")
        result, _ = self.request(address, "settings", 200, headers, body, method="PATCH")
        self.assertEqual(result["revision"], 2)
        self.request(address, "auth/logout", 204, protected, b"")
        self.request(address, "settings", (401, 403), headers, body, method="PATCH")

    def test_versioned_settings(self):
        from concurrent.futures import ThreadPoolExecutor
        from threading import Barrier

        self.settings_accounts = True
        address, database = self.instance("--mock-turns", "2")

        def login(name):
            record, _ = self.request(address, "auth/login", 200, {},
                                     dict(username=name, password="fixture-password", clientKind="cli"))
            token = {"Authorization": "Bearer " + record["accessToken"]}
            server, _ = self.request(address, "server", 200, token)
            return {**token, "X-Yiwo-Server": server["serverId"]}

        def read(user):
            return self.request(address, "settings", 200, user)[0]

        def proof(user, status=200):
            response, _ = self.request(address, "auth/reauth", status, user,
                                       dict(action="settings", password="fixture-password"))
            return response.get("recentAuth")

        def save(user, fresh, revision, key, changes, status):
            headers = {**user, "If-Match": f'"{revision}"', "Idempotency-Key": key}
            if fresh:
                headers["X-Recent-Auth"] = fresh
            return self.request(address, "settings", status, headers, {"changes": changes},
                                method="PATCH")[0]

        admins = [login("admin"), login("peer")]
        viewer = login("member")
        initial = read(admins[0])
        self.assertEqual(read(admins[1]), initial)
        self.assertEqual(initial["revision"], 1)
        fields = initial["items"]
        self.assertEqual(fields["activeTurns"]["effective"], 2)
        self.assertEqual(fields["activeTurns"]["default"], 4)
        self.assertEqual(fields["residentAgents"]["max"], 32)
        self.assertEqual(fields["idleMinutes"]["value"], 15)
        self.assertEqual(fields["approval"]["value"], "wait")
        self.assertEqual(fields["restart"]["activation"], "nextRestart")
        self.request(address, "settings", 403, viewer)
        proof(viewer, 403)
        changes = dict(activeTurns=1, idleMinutes=7, disconnect="interrupt")
        grants = list(map(proof, admins))
        save(viewer, grants[0], 1, "viewer", changes, 403)
        save(admins[1], grants[0], 1, "foreign", changes, 403)
        save(admins[0], None, 1, "missing", changes, 403)
        save(admins[0], "malformed", 1, "malformed", changes, 403)
        for invalid in (dict(activeTurns=0), dict(residentAgents=33), dict(idleMinutes=True),
                        dict(approval="approve"), dict(history="short"), dict(unknown=None)):
            save(admins[0], grants[0], 1, "invalid", changes | invalid, 400)
        self.assertEqual(read(admins[0]), initial)

        barrier = Barrier(2)

        def race(i):
            barrier.wait(timeout=5)
            return save(admins[i], grants[i], 1, f"race-{i}", changes, (200, 409))

        with ThreadPoolExecutor(max_workers=2) as pool:
            replies = list(pool.map(race, range(2)))
        winners = [i for i, reply in enumerate(replies) if "revision" in reply]
        self.assertEqual(len(winners), 1)
        i = winners[0]
        result = replies[i]
        self.assertEqual(result["revision"], 2)
        for name, value in changes.items():
            self.assertEqual(result["items"][name]["value"], value)
            self.assertEqual(result["items"][name]["source"], "administrator")
        self.assertEqual(result["items"]["idleMinutes"]["effective"], 7)
        self.assertEqual(result["items"]["idleMinutes"]["effectiveSource"], "administrator")
        self.assertEqual(result["items"]["disconnect"]["effective"], "interrupt")
        self.assertEqual(result["items"]["disconnect"]["effectiveSource"], "administrator")
        self.assertEqual(read(admins[1-i]), result)
        self.assertEqual(save(admins[i], grants[i], 1, f"race-{i}", changes, 200), result)
        save(admins[i], grants[i], 2, "reuse-proof", changes, 403)
        save(admins[i], grants[i], 1, f"race-{i}", dict(activeTurns=2), 409)
        before_restart = proof(admins[i])
        address = self.restart()
        self.assertEqual(read(admins[i]), result)
        reset = dict.fromkeys(changes)
        save(admins[i], before_restart, 2, "restart", reset, 403)
        save(admins[i], proof(admins[i]), 1, "stale", reset, 409)
        self.assertEqual(read(admins[i]), result)
        restored = save(admins[i], proof(admins[i]), 2, "reset", reset, 200)
        self.assertEqual(restored, initial | {"revision": 3})
        self.assertEqual(read(login("admin")), restored)
        address = self.restart()
        self.assertEqual(read(admins[0]), restored)
        with closing(sqlite3.connect(database)) as db:
            self.assertEqual(db.execute("SELECT count(*) FROM step_up_audit WHERE "
                                        "action='settings.change' AND outcome='success'").fetchone(), (2,))

    @unittest.skipUnless(shutil.which("openssl"), "TLS fixture requires OpenSSL")
    def test_additional_tls_origin(self):
        import socket
        import test_socket

        harness = test_server.ServerTests()
        harness.setUp()
        self.addCleanup(harness.doCleanups)
        args = tls_fixture(harness.root)
        listener = ["--tls-extra-listen", "127.0.0.1:0"]
        name = ["--tls-extra-host", "service.test"]
        harness.reject(*args, *listener, reason="tls")
        harness.reject(*args, *name, reason="tls")
        harness.reject(*args, *listener, name[0], "other.test", reason="tls")
        harness.reject(*args, listener[0], "[::]:0", *name, reason="tls")
        harness.reject(*args, *listener, *name, "--trusted-proxy", "127.0.0.1",
                       "--proxy-port", "443", "--proxy-ca-file", harness.root / "ca.pem", reason="tls")

        family, ip = socket.AF_INET, "127.0.0.1"
        if socket.has_ipv6:
            try:
                with socket.socket(socket.AF_INET6) as probe:
                    probe.bind(("::1", 0))
                family, ip = socket.AF_INET6, "::1"
            except OSError:
                pass
        literal = "[::1]" if family == socket.AF_INET6 else ip
        address, database = self.instance(*args, listener[0], f"{literal}:0", *name)
        secondary = self.ready["extra"]
        port = int(secondary["listen"].rsplit(":", 1)[1])
        self.assertEqual(secondary, dict(listen=f"{literal}:{port}", scheme="https", host="service.test"))
        self.test_tls = ssl.create_default_context(cafile=str(harness.root / "ca.pem"))
        self.request(address, "health", 200)
        self.request(address, "health", 403, {"Host": f"service.test:{address[1]}"})
        endpoint = ("service.test", port)
        resolve = socket.getaddrinfo(ip, port, family, socket.SOCK_STREAM)
        with patch("socket.getaddrinfo", return_value=resolve):
            self.request(endpoint, "health", 200, {"Origin": f"https://service.test:{port}"})
            self.request(endpoint, "health", 403, {"Host": f"127.0.0.1:{port}"})
            self.request(endpoint, "health", 403, {"Origin": f"https://127.0.0.1:{address[1]}"})
            self.request(endpoint, "server", 401)
            cli = dict(username="admin", password="fixture-password", clientKind="cli")
            result, _ = self.request(endpoint, "auth/login", 200, {}, cli)
            bearer = {"Authorization": "Bearer " + result["accessToken"]}
            ticket, _ = self.request(endpoint, "auth/ws-ticket", 200, bearer, b"")
            ws = test_socket.Socket(self, endpoint, tls=self.test_tls)
            self.assertEqual(ws.auth(ticket["ticket"])["type"], "auth.authenticated")
            ws.stream.close()
            ws.conn.close()
        self.request(address, "auth/logout", 204, bearer, b"")
        with patch("socket.getaddrinfo", return_value=resolve):
            self.request(endpoint, "server", 401, bearer)
        self.restart(*args)
        with socket.socket(family) as released:
            released.setsockopt(socket.SOL_SOCKET, socket.SO_REUSEADDR, 1)
            released.bind((ip, port))
        harness.stop(self.server_process)
        harness.env["YIWO_DATA_DIR"] = str(database.parent)
        with socket.socket() as occupied:
            occupied.bind(("127.0.0.1", 0))
            occupied.listen()
            conflict = f"127.0.0.1:{occupied.getsockname()[1]}"
            harness.reject(*args, listener[0], conflict, *name, reason="bind")

    @unittest.skipUnless(shutil.which("openssl"), "TLS fixture requires OpenSSL")
    def test_recent_auth_stays_on_issuing_listener(self):
        harness = test_server.ServerTests()
        harness.setUp()
        self.addCleanup(harness.doCleanups)
        args = tls_fixture(harness.root)
        first, _ = self.instance(*args, "--tls-extra-listen", "127.0.0.1:0",
                                 "--tls-extra-host", "127.0.0.1")
        second = ("127.0.0.1", int(self.ready["extra"]["listen"].rsplit(":", 1)[1]))
        self.test_tls = ssl.create_default_context(cafile=str(harness.root / "ca.pem"))
        session, _ = self.request(first, "auth/login", 200, {},
                                  dict(username="admin", password="fixture-password", clientKind="cli"))
        actor = {"Authorization": "Bearer " + session["accessToken"]}
        actor["X-Yiwo-Server"] = self.request(first, "server", 200, actor)[0]["serverId"]

        def reauthenticate(address, action):
            grant, _ = self.request(address, "auth/reauth", 200, actor,
                                    dict(action=action, password="fixture-password"))
            return {**actor, "X-Recent-Auth": grant["recentAuth"], "Idempotency-Key": action}

        original = self.request(first, "settings", 200, actor)[0]
        headers = {**reauthenticate(second, "settings"), "If-Match": '"1"'}
        body = dict(changes=dict(activeTurns=1))
        self.request(first, "settings", 403, headers, body, method="PATCH")
        self.assertEqual(self.request(second, "settings", 200, actor)[0], original)
        saved, _ = self.request(second, "settings", 200, headers, body, method="PATCH")
        self.assertEqual(saved["revision"], 2)

        devices = self.request(first, "devices", 200, actor)[0]
        target = "devices/" + devices["items"][0]["loginId"]
        proof = reauthenticate(first, "revokeDevice")
        self.request(second, target, 403, proof, method="DELETE")
        self.assertEqual(self.request(first, "devices", 200, actor)[0], devices)
        self.request(first, target, 204, proof, method="DELETE")
        self.request(second, "server", 401, actor)

    @unittest.skipUnless(shutil.which("openssl"), "TLS fixture requires OpenSSL")
    def test_network_tls(self):
        import test_socket

        harness = test_server.ServerTests()
        harness.setUp()
        self.addCleanup(harness.doCleanups)
        args = tls_fixture(harness.root)
        harness.stop(harness.start()[0])
        harness.reject(*args, reason="initialize")
        for option, bad in (("--tls-host", "other.test"), ("--tls-cert-file", harness.root / "secret"),
                            ("--tls-ca-file", harness.root / "server.pem"),
                            ("--tls-key-file", harness.root / "ca.key")):
            invalid = args.copy()
            invalid[args.index(option) + 1] = bad
            harness.reject(*invalid, reason="tls")
        address, _ = self.instance(*args)
        with closing(HTTPConnection(*address, timeout=3)) as plain:
            with self.assertRaises((ConnectionError, BadStatusLine)):
                plain.request("GET", "/api/v1/health")
                plain.getresponse()
        self.test_tls = ssl.create_default_context(cafile=str(harness.root / "ca.pem"))
        self.request(address, "health", 200)
        self.request(address, "server", 401)
        host = f"{address[0]}:{address[1]}"
        for bad in ({"Host": f"localhost:{address[1]}"}, {"Origin": f"http://{host}"},
                    {"Origin": "https://other.test", "X-Forwarded-Host": host}):
            self.request(address, "health", 403, bad)
        origin = {"Origin": f"https://{host}"}
        csrf, jar = self.request(address, "auth/csrf", 200, origin)
        login = {**origin, "Cookie": "yiwo_pre=" + jar["yiwo_pre"], "X-CSRF-Token": csrf["csrfToken"]}
        body = dict(username="admin", password="fixture-password", clientKind="web")
        response, cookies = self.request(address, "auth/login", 200, login, body)
        self.assertEqual(response["state"], "authenticated")
        self.assertEqual(set(cookies), {"yiwo_session", "yiwo_refresh"})
        browser = {**origin, "Cookie": "yiwo_session=" + cookies["yiwo_session"]}
        info, _ = self.request(address, "server", 200, browser)
        cli = dict(body, clientKind="cli")
        target = {"X-Yiwo-Server": info["serverId"]}
        setup, _ = self.request(address, "auth/login", 200, target, dict(cli, enrollMfa=True))
        self.assertEqual(setup["next"], "mfaEnroll")
        self.assertNotIn("accessToken", setup)
        restricted = {**target, "Authorization": "Bearer " + setup["setupToken"]}
        self.request(address, "server", 401, restricted)
        self.request(address, "auth/logout", 204, restricted, b"")
        self.request(address, "auth/login", 400, target, dict(cli, enrollMfa=None))
        self.request(address, "auth/login", 400, {}, dict(cli, enrollMfa=True))
        member, _ = self.request(address, "auth/login", 200, {}, dict(cli, username="member"))
        self.assertEqual(member["state"], "authenticated")
        result, _ = self.request(address, "auth/login", 200, {}, cli)
        bearer = {"Authorization": "Bearer " + result["accessToken"]}
        ticket, _ = self.request(address, "auth/ws-ticket", 200, bearer, b"")
        ws = test_socket.Socket(self, address, tls=self.test_tls)
        self.assertEqual(ws.auth(ticket["ticket"])["type"], "auth.authenticated")
        self.request(address, "auth/logout", 204, bearer, b"")
        self.request(address, "server", 401, bearer)

    def test_standalone_web(self):
        harness = test_server.ServerTests()
        harness.setUp()
        self.addCleanup(harness.doCleanups)
        clean = harness.root / "isolated"
        clean.mkdir()
        binary = clean / test_server.SERVER.name
        shutil.copy2(test_server.SERVER, binary)
        with patch.object(test_server, "SERVER", binary):
            address, database = self.instance(working_dir=clean)
        with closing(sqlite3.connect(database)) as db:
            identity = db.execute("SELECT server_id FROM server_meta").fetchone()[0]
        digest = hashlib.sha256(b"yiwo-local-web-v1:" + identity.encode()).digest()
        scope = base64.urlsafe_b64encode(digest[:16]).decode().rstrip("=")
        self.assertEqual(list(clean.iterdir()), [binary])
        version = subprocess.check_output([binary, "--version"], cwd=clean, timeout=5).decode().strip()
        assets = Path(__file__).resolve().parents[1] / "build/web/dist"
        for path, name in (("/", "index.html"), ("/app/sessions", "index.html"),
                           ("/app.js", "app.js"), ("/app.css", "app.css")):
            with closing(HTTPConnection(*address, timeout=5)) as conn:
                conn.request("GET", path)
                response = conn.getresponse()
                self.assertEqual(response.status, 200)
                self.assertEqual(response.getheader("X-Yiwo-Web-Version"), version)
                expected = (assets / name).read_bytes()
                if name == "index.html":
                    expected = expected.replace(b"<html ", f'<html data-yiwo-local="{scope}" '.encode(), 1)
                self.assertEqual(response.read(), expected)
        for path in ("/app.js.map", "/.env", "/inventory.txt", "/app/missing", "/api/v1/missing"):
            with closing(HTTPConnection(*address, timeout=5)) as conn:
                conn.request("GET", path)
                self.assertEqual(conn.getresponse().status, 404)

    @unittest.skipUnless(shutil.which("openssl"), "Proxy fixture requires OpenSSL")
    def test_proxy_boundary(self):
        import socket
        import test_proxy
        import test_socket

        harness = test_server.ServerTests()
        harness.setUp()
        self.addCleanup(harness.doCleanups)
        root = harness.root
        args = tls_fixture(root)
        proxy = root / "proxy"
        proxy.mkdir(mode=0o700)
        tls_fixture(proxy, purpose="clientAuth")
        listener = socket.socket()
        self.addCleanup(listener.close)
        listener.bind(("127.0.0.1", 0))
        address = listener.getsockname()
        host = f"{address[0]}:{address[1]}"
        options = ["--trusted-proxy", "127.0.0.1", "--proxy-port", str(address[1]),
                   "--proxy-ca-file", proxy / "ca.pem"]
        harness.reject(*options, reason="proxy")
        harness.reject(*args, *options[:-2], reason="proxy")
        harness.reject(*args, *options[:-1], root / "ca.pem", reason="proxy")
        harness.reject(*args, "--trusted-proxy", "192.0.2.1", *options[2:], reason="proxy")
        harness.reject(*args[:2], "0.0.0.0:0", *args[3:], *options, reason="proxy")
        backend, _ = self.instance(*args, *options)
        public = ssl.create_default_context(cafile=str(root / "ca.pem"))
        identity = ssl.create_default_context(cafile=str(root / "ca.pem"))
        identity.load_cert_chain(proxy / "server.pem", proxy / "server.key")
        test_proxy.start(self, listener, backend, root, identity)

        forwarded = {"Host": host, "X-Forwarded-Host": host, "X-Forwarded-Proto": "https",
                     "X-Forwarded-For": "127.0.0.1"}
        other = root / "other"
        other.mkdir(mode=0o700)
        tls_fixture(other, purpose="clientAuth")
        unrelated = ssl.create_default_context(cafile=str(root / "ca.pem"))
        unrelated.load_cert_chain(other / "server.pem", other / "server.key")
        rejected = [(public, None), (unrelated, None)]
        if sys.platform.startswith("linux"):
            rejected.append((identity, ("127.0.0.2", 0)))
        for context, source in rejected:
            with closing(HTTPSConnection(*backend, timeout=5, context=context, source_address=source)) as conn:
                with self.assertRaises((ssl.SSLError, ConnectionError)):
                    conn.request("GET", "/api/v1/health", headers=forwarded)
                    conn.getresponse()
        self.test_tls = identity
        self.request(backend, "health", 200, forwarded)
        for field in ("X-Forwarded-Host", "X-Forwarded-Proto", "X-Forwarded-For"):
            self.request(backend, "health", 403, {k: v for k, v in forwarded.items() if k != field})
        for field, value in (("X-Forwarded-Host", "other.test"), ("X-Forwarded-Proto", "http"),
                             ("X-Forwarded-For", "127.0.0.1, 127.0.0.2"), ("Forwarded", "conflict"),
                             ("X-Forwarded-For", "0.0.0.0"), ("X-Real-IP", "127.0.0.1")):
            self.request(backend, "health", 403, {**forwarded, field: value})
        test_socket.Socket(self, backend, {**forwarded, "X-Forwarded-Proto": "http"}, status=403, tls=identity)

        self.test_tls = public
        origin = {"Origin": "https://" + host}
        self.request(address, "health", 200, {**origin, "X-Forwarded-Host": "ignored.test"})
        self.request(address, "server", 401)
        self.request(address, "health", 403, {"Origin": "http://" + host})
        test_socket.Socket(self, address, {"Origin": "https://other.test"}, status=403, tls=public)
        _, cookies = self.request(address, "auth/csrf", 200, origin)
        self.assertIn("yiwo_pre", cookies)
        result, _ = self.request(address, "auth/login", 200, {}, dict(
            username="admin", password="fixture-password", clientKind="cli"))
        self.assertEqual(result["state"], "authenticated")
        bearer = {"Authorization": "Bearer " + result["accessToken"]}
        self.request(address, "server", 200, bearer)
        ticket, _ = self.request(address, "auth/ws-ticket", 200, bearer, b"")
        other_source = {**forwarded, "X-Forwarded-For": "192.0.2.2"}
        wrong = test_socket.Socket(self, backend, other_source, tls=identity)
        self.assertIsNone(wrong.auth(ticket["ticket"]))
        ticket, _ = self.request(address, "auth/ws-ticket", 200, bearer, b"")
        ws = test_socket.Socket(self, address, tls=public)
        self.assertEqual(ws.auth(ticket["ticket"])["type"], "auth.authenticated")
        self.request(address, "auth/logout", 204, bearer, b"")
        self.request(address, "server", 401, bearer)
        self.assertFalse(harness.stop(self.server_process), "Unexpected proxy diagnostics")

    def test_direct_listener_rejects_forwarding(self):
        address, _ = self.instance()
        for field in ("Forwarded", "X-Forwarded-For", "X-Real-IP", "X-Forwarded-Host",
                      "X-Forwarded-Proto", "X-Forwarded-User"):
            self.request(address, "health", 403, {field: "untrusted"})

    def test_uninitialized_is_health_only(self):
        harness = test_server.ServerTests()
        harness.setUp()
        self.addCleanup(harness.doCleanups)
        proc, address = harness.start()
        self.addCleanup(harness.stop, proc)
        origin = {"Origin": f"http://{address[0]}:{address[1]}"}
        self.request(address, "health", 200)
        self.request(address, "auth/csrf", 404, origin)
        self.request(address, "auth/login", 404, {}, {
            "username": "admin", "password": "fixture-password", "clientKind": "cli"})
        self.request(address, "server", 404)
        with closing(sqlite3.connect(harness.database)) as db:
            for table in ("password_attempts", "password_audit", "device_families", "device_audit"):
                self.assertEqual(db.execute(f"SELECT count(*) FROM {table}").fetchone()[0], 0)

    def test_version_and_limits(self):
        address, _ = self.instance()
        error, _ = self.request(address, "server", 426, version=2)
        self.assertEqual(error["code"], "VERSION_UNSUPPORTED")
        for name in ("member", "unknown"):
            login = {"username": name, "password": "wrong", "clientKind": "cli"}
            for _ in range(5):
                self.request(address, "auth/login", 401, {}, login)
            error, _ = self.request(address, "auth/login", 429, {}, login)
            self.assertEqual((error["code"], error["retryAfterMs"]), ("RATE_LIMITED", 60000))

    def test_renew_after_restart_and_replay(self):
        a, db = self.instance()
        web = {"username": "member", "password": "fixture-password", "clientKind": "web"}
        origin = {"Origin": f"http://{a[0]}:{a[1]}"}
        obj, jar = self.request(a, "auth/csrf", 200, origin)
        pre = {**origin, "Cookie": "yiwo_pre=" + jar["yiwo_pre"], "X-CSRF-Token": obj["csrfToken"]}
        login, cookies = self.request(a, "auth/login", 200, pre, web)
        cli, _ = self.request(a, "auth/login", 200, {}, dict(web, clientKind="cli"))
        old = {"Authorization": "Bearer " + cli["accessToken"]}
        server = self.request(a, "server", 200, old)[0]["serverId"]
        with closing(sqlite3.connect(db)) as conn, conn:
            conn.execute("UPDATE device_tokens SET issued_at=1,access_until=901")
        a = self.restart()
        self.request(a, "server", 401, old)
        headers = {"Authorization": "Bearer " + cli["refreshToken"]}
        path = "auth/refresh"
        body = dict(clientKind="cli")
        self.request(a, path, 403, headers, body)
        self.request(a, path, 403, {**headers, "X-Yiwo-Server": "0" * 32}, body)
        headers["X-Yiwo-Server"] = server
        self.request(a, path, 403, headers, dict(clientKind="web"))
        rotated, _ = self.request(a, path, 200, headers, body)
        self.assertTrue(rotated["deviceId"] == cli["deviceId"])
        active = {"Authorization": "Bearer " + rotated["accessToken"]}
        self.request(a, "server", 200, active)
        self.request(a, path, 401, headers, body)
        self.request(a, "server", 401, active)
        browser = {"Origin": f"http://{a[0]}:{a[1]}", "Cookie": "yiwo_refresh=" + cookies["yiwo_refresh"]}
        both = {**browser, "Cookie": browser["Cookie"] + "; yiwo_session=" + cookies["yiwo_session"]}
        with closing(HTTPConnection(*a, timeout=8)) as conn:
            conn.request("GET", "/api/v1/auth/browser", headers=both)
            legacy = conn.getresponse()
            self.assertEqual(legacy.status, 401)
            self.assertIn("Max-Age=0", legacy.getheader("Set-Cookie", ""))
            legacy.read()
        both["X-Yiwo-Renewal"] = "1"
        state, _ = self.request(a, "auth/browser", 200, both)
        self.assertEqual((state["state"], state["deviceId"]), ("renewal", login["deviceId"]))
        self.request(a, path, 403, browser, dict(clientKind="web"))
        browser["X-CSRF-Token"] = state["csrfToken"]
        self.request(a, path, 403, browser, body)
        new, jar = self.request(a, path, 200, browser, dict(clientKind="web"))
        self.assertFalse({"accessToken", "refreshToken"}.intersection(new))
        self.assertTrue(new["deviceId"] == login["deviceId"])
        self.request(a, "server", 200, {"Cookie": "yiwo_session=" + jar["yiwo_session"], "Origin": browser["Origin"]})
        self.request(a, path, 403, browser, dict(clientKind="web"))

    def test_transport_isolation(self):
        a, db = self.instance()
        b, _ = self.instance()
        web = {"username": "member", "password": "fixture-password", "clientKind": "web"}
        cli = dict(web, clientKind="cli")
        origin = {"Origin": f"http://{a[0]}:{a[1]}"}
        obj, jar = self.request(a, "auth/csrf", 200, origin)
        pre = {"Cookie": "yiwo_pre=" + jar["yiwo_pre"], "X-CSRF-Token": obj["csrfToken"]}
        headers = {**origin, **pre}
        for bad in (pre, origin, {**headers, "Origin": "null"},
                    {**headers, "X-CSRF-Token": "wrong"}, {**origin, "Cookie": pre["Cookie"]}):
            self.request(a, "auth/login", 403, bad, web)
        self.request(a, "auth/login", 403, origin, cli)
        self.request(a, "auth/login", 403, {"Sec-Fetch-Site": "same-origin"}, cli)
        self.request(a, "auth/login", 403, headers, cli)
        self.request(b, "auth/login", 403, {**pre, "Origin": f"http://{b[0]}:{b[1]}"}, web)
        self.request(a, "auth/login", 413, {}, dict(cli, password="x" * 20000))
        with closing(sqlite3.connect(db)) as con:
            self.assertEqual(con.execute("SELECT count(*) FROM password_attempts").fetchone()[0], 0)
        result, jar = self.request(a, "auth/login", 200, headers, web)
        self.assertEqual(set(result), {"state", "clientKind", "deviceId", "accessExpiresAt",
                                       "refreshExpiresAt"})
        self.assertEqual(set(jar), {"yiwo_session", "yiwo_refresh"})
        self.request(a, "auth/login", 403, headers, web)
        cookie = {"Cookie": "yiwo_session=" + jar["yiwo_session"]}
        browser = {**cookie, **origin}
        info, _ = self.request(a, "server", 200, browser)
        self.request(a, "server", 200, {**cookie, "Sec-Fetch-Site": "same-origin"})
        self.request(a, "server", 403, {**browser, "Sec-Fetch-Site": "cross-site"})
        self.request(a, "server", 403, cookie)
        self.request(a, "server", 403, {**origin, "Cookie": cookie["Cookie"] + "; " + cookie["Cookie"]})
        self.request(a, "server", 401, {"Authorization": "Bearer " + jar["yiwo_session"]})
        self.request(b, "server", 401, {**cookie, "Origin": f"http://{b[0]}:{b[1]}"})
        self.request(a, "auth/login", 401, {}, dict(cli, password="wrong"))
        result, cookies = self.request(a, "auth/login", 200, {}, cli)
        self.assertFalse(cookies)
        bearer = {"Authorization": "Bearer " + result["accessToken"]}
        self.assertTrue(info == self.request(a, "server", 200, bearer)[0])
        self.request(a, "server", 401, {"Authorization": "Bearer " + result["refreshToken"]})
        self.request(a, "server", 403, {**bearer, **cookie})
        self.request(a, "server", 403, {**bearer, **origin})
        self.request(a, "server", 401, {**origin, "Cookie": "yiwo_session=" + result["accessToken"]})
        self.request(b, "server", 401, bearer)
        other, _ = self.request(b, "auth/login", 200, {}, cli)
        second, _ = self.request(b, "server", 200, {"Authorization": "Bearer " + other["accessToken"]})
        self.assertTrue(info["serverId"] != second["serverId"])
        setup, _ = self.request(a, "auth/login", 200, {}, dict(cli, username="setup"))
        self.assertEqual(setup["state"], "authenticated")
        self.request(a, "server", 200, {"Authorization": "Bearer " + setup["accessToken"]})
        self.request(a, "auth/login", 401, {}, dict(cli, username="temporary"))
        with closing(sqlite3.connect(db)) as con:
            self.assertEqual(con.execute("SELECT count(*) FROM device_families").fetchone()[0], 3)
            self.assertIsNone(con.execute("SELECT consumed_at FROM password_policy "
                                          "WHERE user_id='temporary'").fetchone()[0])
        self.request(a, "auth/logout", 204, bearer, b"")
        self.request(a, "server", 401, bearer)
        self.request(a, "server", 200, browser)
        csrf, _ = self.request(a, "auth/csrf", 200, browser)
        self.request(a, "auth/logout", 403, browser, b"")
        self.request(a, "auth/logout", 403, {**browser, "X-CSRF-Token": pre["X-CSRF-Token"]}, b"")
        self.request(a, "server", 200, browser)
        self.request(a, "auth/logout", 204, {**browser, "X-CSRF-Token": csrf["csrfToken"]}, b"")
        self.request(a, "server", 401, browser)
        fresh, cookies = self.request(a, "auth/csrf", 200, origin)
        login = {**origin, "Cookie": "yiwo_pre=" + cookies["yiwo_pre"],
                 "X-CSRF-Token": fresh["csrfToken"]}
        upgraded, jar = self.request(a, "auth/login", 200, login, dict(web, username="setup"))
        self.assertEqual(upgraded["state"], "authenticated")
        self.assertEqual(set(jar), {"yiwo_session", "yiwo_refresh"})
        active = {**origin, "Cookie": "yiwo_session=" + jar["yiwo_session"]}
        self.request(a, "server", 200, active)
        token, _ = self.request(a, "auth/csrf", 200, active)
        self.request(a, "auth/logout", 204, {**active, "X-CSRF-Token": token["csrfToken"]}, b"")
        self.request(a, "auth/csrf", 401, active)


if __name__ == "__main__":
    test_server.SERVER = Path(sys.argv.pop(1))
    unittest.main()
