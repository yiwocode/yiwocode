"""Check the real RPi 0.1.11 permission hook with synthetic loopback inference."""

import http.server
import json
from pathlib import Path
import shutil
import subprocess
import tempfile
import threading
import unittest


ROOT = Path(__file__).resolve().parents[1]
GUEST = ROOT / "crates/server/src/infrastructure/rpi/live/approval.wat"
CONTENT = 'an escaped "quote" and \\ slash\n多行\n'


class Receiver(http.server.BaseHTTPRequestHandler):
    def do_POST(self):
        request = json.loads(self.rfile.read(int(self.headers["Content-Length"])))
        self.server.calls.append(request["model"])
        self.send_response(200)
        self.send_header("Content-Type", "text/event-stream")
        self.end_headers()
        if len(self.server.calls) == 1:
            args = {"path": "note", "content": CONTENT}
            call = {"name": "write", "arguments": json.dumps(args)}
            delta = {"role": "assistant", "tool_calls": [
                {"index": 0, "id": "call_1", "type": "function", "function": call}
            ]}
            finish = "tool_calls"
        else:
            delta = {"role": "assistant", "content": "done"}
            finish = "stop"
        for body, reason in [(delta, None), ({}, finish)]:
            chunk = {"id": "chatcmpl-fixture", "object": "chat.completion.chunk",
                     "model": "one", "created": 1,
                     "choices": [{"index": 0, "delta": body, "finish_reason": reason}]}
            self.wfile.write(("data: " + json.dumps(chunk) + "\n\n").encode())
        self.wfile.write(b"data: [DONE]\n\n")

    def log_message(self, *args):
        pass


class PermissionTests(unittest.TestCase):
    def test_only_matching_confirmation_releases_native_write(self):
        program = shutil.which("rpi")
        self.assertIsNotNone(program, "RPi 0.1.11 must be on PATH")
        server = http.server.HTTPServer(("127.0.0.1", 0), Receiver)
        self.addCleanup(server.server_close)
        thread = threading.Thread(target=server.serve_forever, daemon=True)
        thread.start()
        self.addCleanup(thread.join)
        self.addCleanup(server.shutdown)
        for answer in ({"confirmed": False}, {"cancelled": True}, {"confirmed": True}):
            with self.subTest(answer=answer), tempfile.TemporaryDirectory(dir=ROOT / "build") as directory:
                server.calls = []
                self.exercise(program, Path(directory), server.server_port, answer)
                self.assertEqual(server.calls, ["one", "one"])

    def exercise(self, program, home, port, answer):
        work = home / "work"
        work.mkdir()
        gate = home / "approvals"
        gate.mkdir()
        manifest = dict(wasm="approval.wasm", rpiAbi=1, capabilities=["ui"])
        (gate / "rpi-extension.json").write_text(json.dumps(manifest))
        (gate / "approval.wasm").write_text(GUEST.read_text().replace("@TAG@", "fixture"))
        model = dict(id="one", name="one", reasoning=True, input=["text"],
                     contextWindow=32000, maxTokens=2048)
        provider = dict(baseUrl=f"http://127.0.0.1:{port}/v1", api="openai-completions",
                        apiKey="fixture-only", models=[model])
        (home / "models.json").write_text(json.dumps({"providers": {"fixture": provider}}))
        env = dict(HOME=str(home), TMPDIR=str(home), PATH="/usr/bin:/bin")
        self.assertEqual(subprocess.check_output([program, "--version"], cwd=work, env=env,
                                                timeout=5).strip(), b"0.1.11")
        args = [program, "--mode", "rpc", "--offline", "--agent-dir", home, "--no-session",
                "--no-extensions", "--no-mcp", "--no-approve", "--no-context-files",
                "--tools", "write", "-e", gate]
        with subprocess.Popen(args, cwd=work, env=env, stdin=subprocess.PIPE,
                              stdout=subprocess.PIPE, stderr=subprocess.DEVNULL, text=True) as peer:
            def send(**fields):
                peer.stdin.write(json.dumps(fields) + "\n")
                peer.stdin.flush()

            timer = threading.Timer(15, peer.kill)
            timer.start()
            try:
                send(type="get_state", id="probe")
                startup = json.loads(peer.stdout.readline())
                self.assertEqual(startup["method"], "notify")
                self.assertTrue(startup["message"].startswith("yiwo-fixture:"))
                self.assertTrue(json.loads(peer.stdout.readline())["success"])
                send(type="prompt", id="request", message="Write the note")
                events = []
                target = work / "note"
                granted = answer.get("confirmed", False)
                for row in peer.stdout:
                    event = json.loads(row)
                    if event["type"] == "extension_ui_request":
                        self.assertEqual(event["method"], "confirm")
                        self.assertEqual(event["title"], "yiwo-fixture")
                        payload = json.loads(event["message"])["payload"]
                        self.assertEqual(payload["toolName"], "write")
                        self.assertEqual(payload["input"], dict(path="note", content=CONTENT))
                        self.assertFalse(target.exists())
                        send(type="extension_ui_response", id="unrelated", confirmed=True)
                        send(type="extension_ui_response", id=event["id"], **answer)
                        events.append("confirm")
                    elif event["type"] == "tool_execution_end":
                        self.assertEqual(event["isError"], not granted)
                        self.assertEqual(target.exists(), granted)
                        if granted:
                            self.assertEqual(target.read_text(), CONTENT)
                        else:
                            reason = event["result"]["content"][0]["text"]
                            self.assertIn("new user request", reason)
                            self.assertIn("fresh approval", reason)
                        events.append("result")
                    elif event["type"] == "agent_end":
                        events.append("end")
                        break
                self.assertEqual(events, ["confirm", "result", "end"])
                peer.stdin.close()
                self.assertEqual(peer.wait(timeout=3), 0)
            finally:
                timer.cancel()
                if peer.poll() is None:
                    peer.kill()


if __name__ == "__main__":
    unittest.main()
