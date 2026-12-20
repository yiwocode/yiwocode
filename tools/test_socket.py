"""Loopback WebSocket checks using only the standard library."""

import base64
from concurrent.futures import ThreadPoolExecutor
import hashlib
import json
import os
from pathlib import Path
import socket
import struct
import sys
import threading
import unittest

import test_projects
import test_server


class Socket:
    def __init__(self, test, address, headers=None, status=101, path="ws", tls=None):
        self.conn = socket.create_connection(address, timeout=7)
        if tls is not None:
            self.conn = tls.wrap_socket(self.conn, server_hostname=address[0])
        test.addCleanup(self.conn.close)
        self.stream = self.conn.makefile("rb")
        test.addCleanup(self.stream.close)
        key = base64.b64encode(os.urandom(16)).decode()
        fields = {"Host": f"{address[0]}:{address[1]}", "Connection": "Upgrade",
                  "Upgrade": "websocket", "Sec-WebSocket-Version": "13",
                  "Sec-WebSocket-Key": key, **(headers or {})}
        request = f"GET /api/v1/{path} HTTP/1.1\r\n"
        request += "".join(f"{k}: {v}\r\n" for k, v in fields.items()) + "\r\n"
        self.conn.sendall(request.encode())
        test.assertEqual(int(self.stream.readline().split()[1]), status)
        result = {}
        while line := self.stream.readline().strip():
            name, value = line.split(b":", 1)
            result[name.lower()] = value.strip()
        if status == 101:
            proof = hashlib.sha1((key + "258EAFA5-E914-47DA-95CA-C5AB0DC85B11").encode()).digest()
            test.assertEqual(result[b"sec-websocket-accept"], base64.b64encode(proof))

    def send(self, obj, opcode=1):
        data = obj if isinstance(obj, bytes) else json.dumps(obj).encode()
        length = len(data)
        mask = os.urandom(4)
        size = bytes([128 + length]) if length < 126 else struct.pack(">BH", 254, length)
        self.conn.sendall(bytes([128 + opcode]) + size + mask
                          + bytes(b ^ mask[i % 4] for i, b in enumerate(data)))

    def read(self):
        head = self.stream.read(2)
        if not head:
            return None
        opcode, size = head
        if size == 126:
            size, = struct.unpack(">H", self.stream.read(2))
        elif size == 127:
            size, = struct.unpack(">Q", self.stream.read(8))
        if size > 1024 * 1024:
            raise AssertionError("Oversized response")
        body = self.stream.read(size)
        if opcode == 136:
            return None
        if opcode != 129:
            raise AssertionError("Unexpected frame")
        return json.loads(body)

    def auth(self, ticket, versions=(2, 1)):
        self.send(dict(type="auth.authenticate", ticket=ticket, versions=versions))
        return self.read()


class SocketTests(unittest.TestCase):
    setUp = test_projects.ProjectTests.setUp
    login = test_projects.ProjectTests.login
    instance = test_projects.ProjectTests.instance
    request = test_projects.ProjectTests.request

    def ticket(self, headers):
        obj = self.request(self.address, "auth/ws-ticket", 200, headers, b"")[0]
        self.assertEqual(set(obj), {"ticket", "expiresAt"})
        return obj["ticket"]

    def test_race_and_shutdown(self):
        token = self.ticket(self.admin)
        sockets = [Socket(self, self.address) for _ in range(2)]
        gate = threading.Barrier(2, timeout=4)

        def race(client):
            gate.wait()
            return client.auth(token)

        with ThreadPoolExecutor(2) as pool:
            replies = list(pool.map(race, sockets))
        winner, = [i for i, reply in enumerate(replies) if reply is not None]
        reply = replies[winner]
        self.assertEqual(reply["type"], "auth.authenticated")
        self.assertEqual(reply["version"], 1)
        self.assertEqual(reply["serverId"], self.request(self.address, "server", 200, self.admin)[0]["serverId"])
        self.assertTrue(reply["connectionId"] and reply["heartbeatMs"] > 0)
        self.assertNotIn(token, str(reply))
        self.assertIsNone(Socket(self, self.address).auth(token))
        self.restart()
        self.assertEqual(sockets[winner].read(), {"type": "server.draining"})
        self.assertIsNone(sockets[winner].read())

    def test_invalid_first_message_and_scope(self):
        a = self.address
        self.request(a, "auth/ws-ticket", 401, {}, b"")
        self.request(a, "auth/ws-ticket", 426, self.admin, b"", version=2)
        Socket(self, a, self.admin, 403)
        Socket(self, a, {"Origin": "null"}, 403)
        Socket(self, a, {"Sec-WebSocket-Key": "invalid"}, 400)
        Socket(self, a, status=404, path="ws?ticket=fixture")
        for data in (dict(type="session.subscribe", sessionId="test", afterSeq=0, epoch="initial"),
                     dict(kind="command"), b'{"type":"auth.authenticate","ticket":"a","ticket":"b","versions":[1]}',
                     b"[]"):
            ws = Socket(self, a)
            ws.send(data)
            self.assertIsNone(ws.read())
        # The transport may drop an oversized frame before reading its body.
        oversized = Socket(self, a)
        try:
            oversized.send(b"x" * 16385)
            self.assertIsNone(oversized.read())
        except (ConnectionResetError, BrokenPipeError):
            pass
        token = self.ticket(self.member)
        self.assertIsNone(Socket(self, a).auth(token, [2]))
        self.assertIsNone(Socket(self, a).auth(token))
        token = self.ticket(self.member)
        b, _ = self.instance()
        self.assertIsNone(Socket(self, b).auth(token))
        self.assertIsNone(Socket(self, a, {"Host": f"localhost:{a[1]}"}).auth(token))

    def test_web_and_device_authorization(self):
        a = self.address
        origin = {"Origin": f"http://{a[0]}:{a[1]}"}

        def browser():
            pre, jar = self.request(a, "auth/csrf", 200, origin)
            headers = {**origin, "Cookie": "yiwo_pre=" + jar["yiwo_pre"], "X-CSRF-Token": pre["csrfToken"]}
            _, jar = self.request(a, "auth/login", 200, headers,
                                  dict(username="member", password="fixture-password", clientKind="web"))
            return {**origin, "Cookie": "yiwo_session=" + jar["yiwo_session"]}

        first, other = browser(), browser()
        self.request(a, "auth/ws-ticket", 403, first, b"")
        token = self.request(a, "auth/csrf", 200, first)[0]
        auth = {**first, "X-CSRF-Token": token["csrfToken"]}
        Socket(self, a, {**first, "Origin": "http://localhost:1"}, 403)
        Socket(self, a, {"Cookie": first["Cookie"], "Sec-Fetch-Site": "same-origin"}, 403)
        self.assertIsNone(Socket(self, a, other).auth(self.ticket(auth)))
        self.assertIsNone(Socket(self, a).auth(self.ticket(auth)))
        ws = Socket(self, a, first)
        self.assertEqual(ws.auth(self.ticket(auth))["type"], "auth.authenticated")
        revoked = self.ticket(auth)
        self.request(a, "auth/logout", 204, auth, b"")
        self.assertIsNone(Socket(self, a, first).auth(revoked))
        self.assertIsNone(ws.read())
        self.assertEqual(Socket(self, a).auth(self.ticket(self.member))["type"], "auth.authenticated")

    def test_shutdown_after_logout(self):
        revoked, current = Socket(self, self.address), Socket(self, self.address)
        for ws, actor in [(revoked, self.admin), (current, self.member)]:
            self.assertEqual(ws.auth(self.ticket(actor))["type"], "auth.authenticated")
        self.request(self.address, "auth/logout", 204, self.admin, b"")
        self.restart()
        self.assertIsNone(revoked.read())
        self.assertEqual(current.read(), {"type": "server.draining"})

    def test_bounded_tickets(self):
        tickets = [self.ticket(self.member) for _ in range(8)]
        self.request(self.address, "auth/ws-ticket", 429, self.member, b"")
        ws = Socket(self, self.address)
        self.assertEqual(ws.auth(tickets[0])["type"], "auth.authenticated")
        self.ticket(self.member)


if __name__ == "__main__":
    test_server.SERVER = Path(sys.argv.pop(1))
    unittest.main()
