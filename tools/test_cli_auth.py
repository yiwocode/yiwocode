"""Protected login against a disposable keyed loopback server."""

from contextlib import closing
import base64
import hashlib
import hmac
import json
import os
from pathlib import Path
import re
import sqlite3
import shutil
import signal
import ssl
import subprocess
import sys
import tempfile
import time
import unittest

import test_http
import test_server


def enrollment_code(case, uri):
    match = re.search(rb"secret=([A-Z2-7]+)&", uri)
    case.assertTrue(bool(match))
    seed = match.group(1)
    if time.time() % 30 > 27:
        time.sleep(3)
    digest = hmac.digest(base64.b32decode(seed), (int(time.time()) // 30).to_bytes(8, "big"), "sha1")
    offset = digest[-1] & 15
    code = b"%06d" % ((int.from_bytes(digest[offset:offset+4], "big") & 0x7fffffff) % 1000000)
    return seed, code


def enroll_admin(self, address, server):
    headers = {"X-Yiwo-Server": server}

    def post(path, **body):
        return self.request(address, "auth/" + path, 200, headers, body)[0]

    login = post("login", username="admin", clientKind="cli", password="fixture-password",
                 enrollMfa=True)
    headers["Authorization"] = "Bearer " + login["setupToken"]
    proof = post("reauth", action="mfaEnroll", password="fixture-password")
    setup = post("mfa/enroll", recentAuth=proof["recentAuth"])
    _, code = enrollment_code(self, setup["provisioningUri"].encode())
    result = post("mfa/verify", challengeId=setup["challengeId"], code=code.decode())
    self.assertEqual(len(result["recoveryCodes"]), 8)
    return result["recoveryCodes"]


class LoginTests(unittest.TestCase):
    instance = test_http.HttpTests.instance
    request = test_http.HttpTests.request

    def setUp(self):
        root = tempfile.TemporaryDirectory(dir=os.environ["TMP"])
        self.addCleanup(root.cleanup)
        self.root = Path(root.name)
        key = self.root / "key"
        key.write_bytes(os.urandom(32))
        key.chmod(0o600)
        self.address, self.db = self.instance("--mfa-key-file", str(key))
        with closing(sqlite3.connect(self.db)) as db:
            self.server = db.execute("SELECT server_id FROM server_meta").fetchone()[0]
        self.headers = {"X-Yiwo-Server": self.server}
        self.login = dict(username="temporary", clientKind="cli", password="fixture-password")

    def test_refuse_mismatched_target_and_arguments(self):
        env = dict(os.environ, YIWO_CLIENT_DIR=str(self.root / "client"))
        host = "{}:{}".format(*self.address)
        server = "f" * 32
        for args in (["add", "home", "http://" + host, server, "admin"],
                     ["use", "home", "--confirm", server + "/admin@" + host]):
            subprocess.run([CLI, "connection", *args], env=env, capture_output=True, check=True, timeout=5)
        for args, status in ((["--json"], 3), (["--password", "secret-marker"], 2),
                             (["--server", "other"], 4)):
            result = subprocess.run([CLI, "login", *args], input=b"", env=env, timeout=8, capture_output=True)
            self.assertEqual(result.returncode, status)
            self.assertFalse(result.stdout or b"secret-marker" in result.stderr)

    def test_cli_status_requires_device_and_pin(self):
        def check(headers, code):
            return self.request(self.address, "auth/status", code, headers)[0]

        check(self.headers, 403)
        login = self.request(self.address, "auth/login", 200, self.headers,
                             dict(self.login, username="member"))[0]
        bearer = {"Authorization": "Bearer " + login["accessToken"]}
        check(bearer, 403)
        check({**bearer, "X-Yiwo-Server": "0" * 32}, 403)
        headers = {**bearer, **self.headers}
        self.assertEqual(check(headers, 200), {"web": True, "projectRootConfigured": False})
        self.request(self.address, "auth/logout", 204, headers, method="POST")
        check(headers, 401)

    def test_personal_factor(self):
        def post(token, status=200, **body):
            headers = {**self.headers, "Authorization": "Bearer " + token}
            return self.request(self.address, "auth/factor", status, headers, body or None)[0]

        def sign_in():
            return self.request(self.address, "auth/login", 200, self.headers,
                                dict(self.login, username="member"))[0]

        password = self.login["password"]
        token = sign_in()["accessToken"]
        second = sign_in()["accessToken"]
        self.assertEqual(post(token), {"available": True, "enabled": False})
        post(token, 401, action="enroll", password="incorrect")
        for cancel in (True, False):
            setup = post(token, action="enroll", password=password)
            _, code = enrollment_code(self, setup["provisioningUri"].encode())
            confirm = dict(action="verify", challengeId=setup["challengeId"], code=code.decode())
            post(second, 401, **confirm)
            if cancel:
                post(token, action="cancel", challengeId=setup["challengeId"])
                post(token, 401, **confirm)
                self.assertFalse(post(token)["enabled"])
        codes = post(token, **confirm)["recoveryCodes"]
        self.assertEqual(len(codes), 8)
        post(token, 401)
        post(second, 401)
        challenge = sign_in()
        verified = self.request(self.address, "auth/mfa", 200, self.headers,
                                dict(challengeId=challenge["challengeId"], recoveryCode=codes[0]))[0]
        active = verified["accessToken"]
        self.assertTrue(post(active)["enabled"])
        post(active, 401, action="disable", password=password, code=codes[0])
        post(active, 401, action="disable", password="incorrect", code=codes[1])
        self.assertTrue(post(active)["enabled"])
        with closing(sqlite3.connect(self.db)) as db, db:
            db.execute("CREATE TRIGGER abort_factor BEFORE INSERT ON mfa_audit "
                       "WHEN NEW.reason='disabled' BEGIN SELECT RAISE(ABORT,'fixture'); END")
        post(active, 503, action="disable", password=password, code=codes[1])
        self.assertTrue(post(active)["enabled"])
        with closing(sqlite3.connect(self.db)) as db, db:
            db.execute("DROP TRIGGER abort_factor")
        post(active, action="disable", password=password, code=codes[1])
        post(active, 401)
        self.assertFalse(post(sign_in()["accessToken"])["enabled"])

    def test_factor_write_counts(self):
        codes = enroll_admin(self, self.address, self.server)
        challenge = self.request(self.address, "auth/login", 200, self.headers,
                                 dict(self.login, username="admin"))[0]
        verified = self.request(self.address, "auth/mfa", 200, self.headers,
                                dict(challengeId=challenge["challengeId"], recoveryCode=codes[0]))[0]
        headers = {**self.headers, "Authorization": "Bearer " + verified["accessToken"]}
        body = dict(action="disable", password=self.login["password"], code=codes[1])
        for operation in ("DELETE ON mfa_factors", "UPDATE ON password_policy"):
            with closing(sqlite3.connect(self.db)) as db, db:
                db.execute(f"CREATE TRIGGER ignore_factor BEFORE {operation} BEGIN SELECT RAISE(IGNORE); END")
            self.request(self.address, "auth/factor", 503, headers, body)
            self.assertTrue(self.request(self.address, "auth/factor", 200, headers)[0]["enabled"])
            with closing(sqlite3.connect(self.db)) as db, db:
                db.execute("DROP TRIGGER ignore_factor")
                self.assertEqual(db.execute("SELECT count(*) FROM mfa_recovery").fetchone(), (7,))
        self.request(self.address, "auth/factor", 200, headers, body)

    def test_factor_restart_and_missing_protection(self):
        login = dict(self.login, username="member")
        token = self.request(self.address, "auth/login", 200, self.headers, login)[0]["accessToken"]
        headers = {**self.headers, "Authorization": "Bearer " + token}
        start = dict(action="enroll", password=login["password"])
        self.request(self.address, "auth/factor", 400, headers, dict(start, username="admin"))
        self.request(self.address, "auth/factor", 403, {"Authorization": "Bearer " + token}, start)
        setup = self.request(self.address, "auth/factor", 200, headers, start)[0]
        self.address = self.restart()
        _, code = enrollment_code(self, setup["provisioningUri"].encode())
        self.request(self.address, "auth/factor", 401, headers,
                     dict(action="verify", challengeId=setup["challengeId"], code=code.decode()))
        self.address = self.restart("--listen", "127.0.0.1:0")
        state = self.request(self.address, "auth/factor", 200, headers)[0]
        self.assertEqual(state, {"available": False, "enabled": False})
        self.request(self.address, "auth/factor", 403, headers, start)

    def test_reused_enrollment_proof(self):
        login = dict(self.login, enrollMfa=True, username="setup")
        def post(path, data, status=200, bearer=None):
            headers = dict(self.headers)
            if bearer:
                headers["Authorization"] = "Bearer " + bearer
            return self.request(self.address, "auth/" + path, status, headers, data)[0]

        first, second = [post("login", login)["setupToken"] for _ in range(2)]
        response = post("reauth", dict(action="mfaEnroll", password=login["password"]), bearer=first)
        data = dict(recentAuth=response["recentAuth"])
        post("mfa/enroll", data, 401, second)
        post("mfa/enroll", data, 200, first)
        post("mfa/enroll", data, 401, first)
        post("logout", b"", 204, first)
        post("reauth", dict(action="mfaEnroll", password=login["password"]), 401, first)

    @unittest.skipUnless(os.name == "posix", "requires a Unix pseudo-terminal")
    def test_protected_login(self):
        self.terminal_login(False)

    @unittest.skipUnless(os.name == "posix", "requires a Unix pseudo-terminal")
    def test_signal_at_logout(self):
        self.terminal_login(True)

    @unittest.skipUnless(os.name == "posix", "requires a Unix pseudo-terminal")
    def test_signal_during_request(self):
        self.terminal_login("during-request")

    @unittest.skipUnless(shutil.which("openssl"), "Requires OpenSSL")
    def test_https_saved_metadata(self):
        test_http.tls_fixture(self.root)
        ca = self.root / "ca.pem"
        env = dict(os.environ, YIWO_CLIENT_DIR=str(self.root / "client"))
        store = self.root / "client" / "connections.json"

        def register(address, *args, rc=2):
            result = subprocess.run([CLI, "connection", "add", "remote", address, self.server,
                                     "admin", *args, "--json"], env=env, capture_output=True, timeout=5)
            self.assertEqual(result.returncode, rc)
            self.assertNotIn(b"PRIVATE", result.stdout + result.stderr)
            return result.stdout

        url = "https://192.0.2.10:8443"
        register("http://192.0.2.10:8443")
        register(url)
        register("http://127.0.0.1:8800", "--ca-file", ca)
        for invalid in ("0.0.0.0:80", "[::]:443", "192.0.2.10:0", "224.0.0.1:1234"):
            register("https://" + invalid, "--ca-file", ca)
        register(url, "--ca-file", self.root / "server.pem", rc=5)
        subprocess.run(["openssl", "req", "-new", "-x509", "-key", "ca.key", "-days", "1",
                        "-subj", "/CN=Wrong Usage", "-addext", "basicConstraints=critical,CA:true",
                        "-addext", "keyUsage=critical,digitalSignature", "-out", "wrong.pem"],
                       cwd=self.root, capture_output=True, timeout=10, check=True)
        register(url, "--ca-file", self.root / "wrong.pem", rc=5)
        bad = self.root / "bad.pem"
        for data in (ca.read_bytes() * 2, ca.read_bytes() + (self.root / "server.key").read_bytes(),
                     b" " * 16384 + ca.read_bytes(), b""):
            bad.write_bytes(data)
            register(url, "--ca-file", bad, rc=5)
        self.assertFalse(store.exists())
        result = register(url, "--ca-file", ca, rc=0)
        self.assertIn(url + "#sha256=", json.loads(result)["connections"][0]["identity"])
        template = json.loads(store.read_bytes())["connections"][0]
        leaf = ssl.PEM_cert_to_DER_cert((self.root / "server.pem").read_text())
        modified = dict(template, tls=base64.b64encode(leaf).decode())
        store.write_text(json.dumps(dict(selected=None, connections=[modified])))
        result = subprocess.run([CLI, "connection", "list", "--json"], env=env,
                                capture_output=True, timeout=5)
        self.assertEqual(result.returncode, 5)
        rows = []
        for i in range(63):
            trial = [*rows, dict(template, name=f"r{i:05d}".ljust(256, "x"), account=f"u{i:04d}".ljust(256, "x"))]
            raw = json.dumps(dict(selected=None, connections=trial), separators=(",", ":")).encode()
            if len(raw) > 65536:
                break
            rows = trial
        # Grow a valid file to the reader limit using only distinct fixture labels.
        self.assertGreater(len(raw), 65536)
        excess = len(raw) - 65536
        for row in trial:
            trim = min(excess, 220)
            row["name"] = row["name"][:256-trim]
            excess -= trim
        before = json.dumps(dict(selected=None, connections=trial), separators=(",", ":")).encode()
        self.assertEqual(len(before), 65536)
        store.write_bytes(before)
        register(url, "--ca-file", ca, rc=5)
        self.assertEqual(store.read_bytes(), before)
        self.assertFalse(list(store.parent.glob("*.tmp")))

    @unittest.skipUnless(os.name == "posix" and shutil.which("openssl"), "Requires PTY and OpenSSL")
    def test_https_login_ignores_legacy_marker(self):
        self.address = self.restart(*test_http.tls_fixture(self.root))
        self.terminal_login(False, ca=self.root / "ca.pem")

    @unittest.skipUnless(os.name == "posix" and shutil.which("openssl"), "Requires PTY and OpenSSL")
    def test_https_unrelated_ca(self):
        self.address = self.restart(*test_http.tls_fixture(self.root))
        other = self.root / "other"
        other.mkdir()
        test_http.tls_fixture(other)
        self.terminal_login(False, ca=other / "ca.pem", rejected=True)

    @unittest.skipUnless(os.name == "posix" and shutil.which("openssl"), "Requires PTY and OpenSSL")
    def test_https_name_mismatch(self):
        args = test_http.tls_fixture(self.root, ip="127.0.0.2")
        args[2] = "127.0.0.1:0"
        self.address = self.restart(*args)
        self.terminal_login(False, ca=self.root / "ca.pem", rejected=True)

    def terminal_login(self, cancel, *, ca=None, rejected=False):
        import pty
        import select
        import termios

        with closing(sqlite3.connect(self.db)) as db, db:
            db.execute("UPDATE password_policy SET enroll_required=1 WHERE user_id='temporary'")
        env = dict(os.environ, YIWO_CLIENT_DIR=str(self.root / "client"))
        host = "{}:{}".format(*self.address)
        account = "admin" if cancel else "temporary"
        url = ("https://" if ca else "http://") + host
        identity = self.server + "/" + account + "@"
        add = ["add", "home", url, self.server, account]
        if ca:
            der = ssl.PEM_cert_to_DER_cert(ca.read_text())
            identity += url + "#sha256=" + hashlib.sha256(der).hexdigest()
            add.extend(["--ca-file", ca])
        else:
            identity += host
        for args in (add,
                     ["use", "home", "--confirm", identity]):
            subprocess.run([CLI, "connection", *args], env=env, capture_output=True, timeout=3, check=True)

        if ca:
            ca.unlink()
            saved = self.root / "client" / "connections.json"
            before = saved.read_bytes()
            self.assertNotIn(os.fsencode(ca), before)
            wrong = identity.split("#")[0]
            denied = subprocess.run([CLI, "connection", "use", "home", "--confirm", wrong],
                                    env=env, capture_output=True, timeout=3)
            self.assertEqual(denied.returncode, 4)
            self.assertEqual(saved.read_bytes(), before)

        import terminal_fixture

        master, slave = pty.openpty()
        self.addCleanup(os.close, master)
        self.addCleanup(os.close, slave)
        original = termios.tcgetattr(slave)
        proc = terminal_fixture.spawn([CLI, "login", "--server", "home", "--json"], env=dict(env, YIWO_EPHEMERAL="1"),
                                stdin=slave, stdout=subprocess.PIPE, stderr=subprocess.PIPE)
        self.addCleanup(terminal_fixture.release, proc)

        def finish():
            if proc.poll() is None:
                proc.kill()
            proc.communicate(timeout=3)

        self.addCleanup(finish)
        if rejected:
            out, err = proc.communicate(timeout=10)
            self.assertEqual(proc.returncode, 5)
            self.assertFalse(out)
            self.assertNotIn(b"BEGIN CERTIFICATE", err)
            self.assertFalse(select.select([master], [], [], 0)[0])
            self.assertEqual(termios.tcgetattr(slave), original)
            with closing(sqlite3.connect(self.db)) as db:
                self.assertEqual(db.execute("SELECT count(*) FROM password_audit").fetchone(), (0,))
            return

        def trailing(data):
            self.assertFalse(data.strip(b"\r\n"), "Unexpected protected terminal output")

        terminal_fixture.drain(proc, master, trailing)

        def read(prompt):
            deadline = time.monotonic() + 9
            result = b""
            while prompt not in result:
                if proc.poll() is not None or time.monotonic() > deadline:
                    self.fail("login ended or timed out before the expected prompt")
                if select.select([master], [], [], 0.05)[0]:
                    result += os.read(master, 4096)
                self.assertLess(len(result), 8192)
            self.assertFalse(termios.tcgetattr(slave)[3] & termios.ECHO)
            return result

        def send(prompt, answer):
            read(prompt)
            os.write(master, answer + b"\n")

        old = b"fixture-password"
        new = b"new fixture password"
        if cancel == "during-request":
            read(b"Password: ")
            with closing(sqlite3.connect(self.db)) as db:
                db.execute("BEGIN IMMEDIATE")
                os.write(master, old + b"\n")
                deadline = time.monotonic() + 2
                while termios.tcgetattr(slave) != original:
                    self.assertLess(time.monotonic(), deadline)
                    if select.select([master], [], [], 0.01)[0]:
                        trailing(os.read(master, 4096))
                time.sleep(0.1)
                proc.send_signal(signal.SIGTERM)
                time.sleep(0.15)
                db.rollback()
        else:
            send(b"Password: ", old)
        if cancel:
            if cancel is True:
                read(b"Type logout: ")
                proc.send_signal(signal.SIGTERM)
            out, err = proc.communicate(timeout=6)
            self.assertNotEqual(proc.returncode, 0)
            self.assertFalse(old in out + err)
            if cancel == "during-request":
                self.assertFalse(out)
            self.assertEqual(termios.tcgetattr(slave), original)
            with closing(sqlite3.connect(self.db)) as db:
                self.assertEqual(db.execute("SELECT count(*) FROM device_families WHERE revoked_at IS NULL").fetchone()[0], 0)
            return
        send(b"Current password: ", old)
        send(b"New password: ", new)
        send(b"Confirm password: ", new)
        send(b"Password: ", new)
        send(b"Type logout: ", b"logout")
        out, err = proc.communicate(timeout=6)
        self.assertEqual(proc.returncode, 0)
        self.assertFalse(err)
        self.assertEqual(termios.tcgetattr(slave), original)
        metadata = (self.root / "client" / "connections.json").read_bytes()
        for secret in [old, new, b"accessToken", b"recentAuth", b"setupToken", b"refreshToken"]:
            self.assertFalse(secret in out + err + metadata + repr(proc.args).encode())
        self.assertEqual([json.loads(line)["state"] for line in out.splitlines()],
                         ["authenticated", "loggedOut"])
        with closing(sqlite3.connect(self.db)) as db:
            self.assertEqual(db.execute("SELECT count(*) FROM device_families WHERE revoked_at IS NULL").fetchone()[0], 0)

    def test_browser_restricted_proof(self):
        origin = {"Origin": "http://%s:%s" % self.address}

        def step():
            view, jar = self.request(self.address, "auth/browser", 200, origin)
            self.assertEqual(view["state"], "guest")
            pre = dict(origin, Cookie="yiwo_pre=" + jar["yiwo_pre"])
            pre["X-CSRF-Token"] = view["csrfToken"]
            data, jar = self.request(self.address, "auth/login", 200, pre,
                                     dict(self.login, enrollMfa=True, username="setup", clientKind="web"))
            self.assertEqual(set(jar), {"yiwo_setup"})
            self.assertNotIn("setupToken", data)
            limited = dict(origin, Cookie="yiwo_setup=" + jar["yiwo_setup"])
            self.request(self.address, "projects", 401, limited)
            view, _ = self.request(self.address, "auth/browser", 200, limited)
            self.assertEqual(view["next"], "mfaEnroll")
            limited["X-CSRF-Token"] = view["csrfToken"]
            return limited

        a, b = step(), step()
        proof = dict(action="mfaEnroll", password=self.login["password"])
        for extra in ({"Origin": "null"}, {"X-CSRF-Token": b["X-CSRF-Token"]},
                      {"X-Yiwo-Server": self.server}):
            self.request(self.address, "auth/reauth", 403, {**a, **extra}, proof)
        grant = self.request(self.address, "auth/reauth", 200, a, proof)[0]
        enroll = dict(recentAuth=grant["recentAuth"])
        self.request(self.address, "auth/mfa/enroll", 401, b, enroll)
        self.request(self.address, "auth/mfa/enroll", 200, a, enroll)
        self.request(self.address, "auth/mfa/enroll", 401, a, enroll)
        self.request(self.address, "auth/logout", 204, a, b"")
        self.request(self.address, "auth/reauth", 403, a, proof)
        self.request(self.address, "auth/logout", 204, b, b"")

    def test_bound_proofs(self):
        def call(path, status, body=None, token=None):
            headers = dict(self.headers)
            if token:
                headers["Authorization"] = "Bearer " + token
            return self.request(self.address, path, status, headers, body)[0]

        self.request(self.address, "auth/login", 403, {"X-Yiwo-Server": "0" * 32}, self.login)
        call("auth/target", 204)
        setup = call("auth/login", 200, self.login)["setupToken"]
        call("auth/login", 401, self.login)
        call("server", 401, token=setup)
        proof = call("auth/reauth", 200, dict(action="password", password=self.login["password"]), setup)
        body = dict(recentAuth=proof["recentAuth"], newPassword="new fixture password")
        call("auth/mfa/enroll", 401, dict(recentAuth=proof["recentAuth"]), setup)
        call("auth/password", 200, body, setup)
        call("auth/password", 401, body, setup)
        token = call("auth/login", 200, dict(self.login, password=body["newPassword"]))["accessToken"]
        call("server", 200, token=token)
        call("auth/logout", 204, b"", token)
        call("server", 401, token=token)


if __name__ == "__main__":
    test_server.SERVER = Path(sys.argv.pop(1)).resolve()
    CLI = test_server.SERVER.with_name("yiwo" + test_server.SERVER.suffix)
    unittest.main()
