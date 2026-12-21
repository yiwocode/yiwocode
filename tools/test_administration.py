"""Administrative boundaries on an isolated host with canonical account IDs."""
from contextlib import closing
import json
import sqlite3
from pathlib import Path
import sys
import uuid
import unittest

import test_projects
import test_server
import test_subscriptions


class AdministrationTests(unittest.TestCase):
    account_ids = {name: f"{i:032x}" for i, name in enumerate(["admin", "member", "peer", "setup", "temporary"], 1)}
    instance = test_projects.ProjectTests.instance
    request = test_projects.ProjectTests.request
    login = test_projects.ProjectTests.login
    membership = test_projects.ProjectTests.membership
    register = test_projects.ProjectTests.register
    connect = test_subscriptions.SubscriptionTests.connect
    ticket = test_subscriptions.SubscriptionTests.ticket

    def setUp(self):
        test_projects.ProjectTests.setUp(self)
        self.viewer = self.login(self.address, "peer")
        self.member_id = self.account_ids["member"]
        self.user = "users/" + self.member_id
        self.server = self.get("server")["serverId"]

    def get(self, path, actor=None, status=200):
        return self.request(self.address, path, status, actor or self.admin)[0]

    def proof(self, action, actor=None, status=200):
        headers = {**(actor or self.admin), "X-Yiwo-Server": self.server}
        result = self.request(self.address, "auth/reauth", status, headers,
                              dict(action=action, password="fixture-password"))[0]
        if status == 200:
            self.assertEqual(result["action"], action)
            return {**headers, "Idempotency-Key": uuid.uuid4().hex, "X-Recent-Auth": result["recentAuth"]}

    def stream(self):
        (self.parent / "shared").mkdir()
        p = self.register("shared", "new")
        self.membership(p, self.member_id, "execute", 1, "grant")
        sid = self.request(self.address, "sessions", 201, {**self.member, "Idempotency-Key": "private"},
                           dict(workspaceId=p["workspaceId"], profileId="mock"))[0]["id"]
        ws = self.connect(self.member)
        ws.send(dict(type="session.subscribe", sessionId=sid, epoch="initial", afterSeq=0))
        self.assertEqual(ws.read()["highSeq"], 0)
        return ws, "sessions/" + sid + "/snapshot", p

    def test_directory_and_grants(self):
        users = self.get("users")
        self.assertEqual(len(users["items"]), 5)
        self.assertTrue(users["sharedHostRequiresTrust"])
        self.assertEqual(users["items"][1], dict(userId=self.member_id, username="member", role="Member",
                                                 revision=1, disabled=False))
        ws, path, project = self.stream()
        members = "projects/" + project["id"] + "/members"
        page = self.get(members)
        self.assertEqual(page["aclRevision"], 2)
        self.assertEqual(page["items"], [dict(userId=self.member_id, scope="execute")])
        self.get(path, status=404)
        for actor in (self.member, self.viewer):
            for endpoint in ("users", "audit", self.user + "/devices" if actor == self.viewer else
                             "users/" + self.account_ids["peer"] + "/devices", members):
                self.get(endpoint, actor, 403)
            self.proof("disable", actor, 403)
        self.membership(project, self.member_id, None, 2, "remove")
        self.assertIsNone(ws.read())
        self.get(path, self.member, 404)
        self.assertFalse(self.get(members)["items"])
        audit = self.get("audit")["items"]
        self.assertTrue(any(row["action"] == "audit.query" and row["decision"] == "denied" for row in audit))
        self.assertTrue(any(row["action"] == "project.revoke" and row["targetId"] == self.member_id
                            and row["projectId"] == project["id"] for row in audit))
        for field in ("fixture-password", "accessToken", "recentAuth", "passwordHash", "username", path.split("/")[1]):
            self.assertNotIn(field, json.dumps(audit))

    def test_disable_and_downgrade(self):
        ws, path, _ = self.stream()

        def patch(headers, data, code, rev=1, user=None):
            self.request(self.address, user or self.user, code, {"Idempotency-Key": "missing", **headers, "If-Match": f'"{rev}"'}, data, method="PATCH")

        disable = dict(disabled=True)
        patch(self.admin, disable, 403)
        patch(self.proof("settings"), disable, 403)
        headers = self.proof("role")
        patch(headers, disable, 403)
        patch(headers, dict(role="Viewer"), 200)
        self.assertIsNone(ws.read())
        self.get(path, self.member, 401)
        patch(headers, dict(role="Viewer"), 200)
        patch(headers, dict(role="Member"), 409, 2)
        patch({**headers, "Idempotency-Key": "reused"}, dict(role="Member"), 403, 2)
        self.assertEqual(self.get("users")["items"][1]["role"], "Viewer")
        other = self.login(self.address, "member")
        patch(self.proof("disable"), disable, 409)
        self.get("devices", other)
        patch(self.proof("disable"), disable, 200, 2)
        self.get("devices", other, 401)
        self.assertTrue(self.get("users")["items"][1]["disabled"])
        patch(self.proof("disable"), disable, 403, user="users/" + self.account_ids["admin"])
        audit = self.get("audit")["items"]
        self.assertTrue(any(row["action"] == "account.disable" and row["decision"] == "allowed" for row in audit))

    def test_browser_guard_and_rollback(self):
        origin = {"Origin": f"http://{self.address[0]}:{self.address[1]}"}
        csrf, cookies = self.request(self.address, "auth/csrf", 200, origin)
        pre = {**origin, "Cookie": "yiwo_pre=" + cookies["yiwo_pre"], "X-CSRF-Token": csrf["csrfToken"]}
        _, cookies = self.request(self.address, "auth/login", 200, pre,
                                  dict(username="admin", password="fixture-password", clientKind="web"))
        browser = {**origin, "Cookie": "yiwo_session=" + cookies["yiwo_session"]}
        token, _ = self.request(self.address, "auth/csrf", 200, browser)
        protected = {**browser, "X-CSRF-Token": token["csrfToken"]}
        auth = dict(action="role", password="fixture-password")
        self.request(self.address, "auth/reauth", 403, browser, auth)
        grant, _ = self.request(self.address, "auth/reauth", 200, protected, auth)
        proof = {"Idempotency-Key": "web", "If-Match": '"1"', "X-Recent-Auth": grant["recentAuth"]}
        body = dict(role="Viewer")

        def patch(headers, code, data=body):
            self.request(self.address, self.user, code, {**headers, **proof}, data, method="PATCH")

        patch(browser, 403)
        patch(self.admin, 403)
        patch(protected, 400, dict(body, disabled=True))
        patch(protected, 400, dict(body, role="Owner"))
        with closing(sqlite3.connect(self.db)) as db:
            db.execute("CREATE TRIGGER reject_change BEFORE INSERT ON account_audit "
                       "BEGIN SELECT RAISE(ABORT,'test rollback'); END")
            patch(protected, 503)
            self.get("devices", self.member)
            self.assertEqual(self.get("users")["items"][1]["revision"], 1)
            db.execute("DROP TRIGGER reject_change")
        patch(protected, 200)
        self.get("devices", self.member, 401)

    def test_cursor_authority_and_self_service(self):
        for _ in range(65):
            self.get("devices", self.viewer)
        page = self.get("audit")
        self.assertEqual(len(page["items"]), 64)
        next_page = "audit?cursor=" + page["nextCursor"]
        for endpoint in (next_page, "users?cursor=" + self.member_id, "devices?cursor=" + self.member_id):
            self.request(self.address, endpoint, 426, self.admin, version=2)
        self.get(next_page, self.viewer, 403)
        more = self.get(next_page)
        self.assertTrue(more["items"])
        self.assertFalse({row["eventId"] for row in page["items"]} & {row["eventId"] for row in more["items"]})
        for path in ["audit?cursor=-1", next_page + "&extra", "users?cursor=a", "devices?userId=1"]:
            self.get(path, status=400)
        self.get("users?cursor=" + self.member_id, self.viewer, 403)
        self.assertEqual(len(self.get("users?cursor=" + self.member_id)["items"]), 3)
        login = self.get("devices", self.viewer)["items"][0]["loginId"]
        proof = self.proof("revokeDevice", self.viewer)
        self.request(self.address, "devices/" + login, 204, proof, method="DELETE")
        self.get("devices", self.viewer, 401)

    def test_device_revocation(self):
        ws, path, _ = self.stream()
        other = self.login(self.address, "member")
        devices = self.get("devices", self.member)["items"]
        self.assertEqual(len(devices), 2)
        target, = [row for row in devices if row["current"]]
        admin_path = self.user + "/devices"
        self.assertEqual(len(self.get(admin_path)["items"]), 2)
        url = admin_path + "/" + target["loginId"]
        for headers in [{**self.admin, "Idempotency-Key": "missing"}, self.proof("revokeDevice", self.viewer), self.proof("role")]:
            self.request(self.address, url, 403, headers, method="DELETE")
        self.get(path, self.member)
        proof = self.proof("revokeDevice")
        self.request(self.address, url, 204, proof, method="DELETE")
        self.request(self.address, url, 204, {**self.admin, "Idempotency-Key": proof["Idempotency-Key"]}, method="DELETE")
        self.assertIsNone(ws.read())
        self.get(path, self.member, 401)
        self.get(path, other)
        self.assertEqual(len(self.get(admin_path)["items"]), 1)


if __name__ == "__main__":
    test_server.SERVER = Path(sys.argv.pop(1))
    unittest.main()
