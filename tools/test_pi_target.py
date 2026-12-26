"""Run with Python, a local Node executable and an installed Pi 1.11.0 install directory."""

import http.server
import json
from pathlib import Path
import subprocess
import sys
import tempfile
import threading
import unittest


ROOT = Path(__file__).resolve().parents[1]
LIVE = ROOT / "crates/server/src/infrastructure/pi/live"


class Receiver(http.server.BaseHTTPRequestHandler):
    """Produce one tool call followed by a short answer, entirely on loopback."""

    def do_POST(self):
        model = json.loads(self.rfile.read(int(self.headers["Content-Length"])))["model"]
        self.server.calls.append(model)
        self.send_response(200)
        self.send_header("Content-Type", "text/event-stream")
        self.end_headers()
        if len(self.server.calls) == 1:
            call = {"name": "read", "arguments": json.dumps({"path": "example.txt"})}
            delta = {"role": "assistant", "tool_calls": [
                {"index": 0, "id": "call_1", "type": "function", "function": call}
            ]}
            finish = "tool_calls"
        else:
            delta = {"role": "assistant", "content": "done"}
            finish = "stop"
        for body, reason in [(delta, None), ({}, finish)]:
            chunk = {"id": "chatcmpl-fixture", "object": "chat.completion.chunk",
                     "model": model, "created": 1,
                     "choices": [{"index": 0, "delta": body, "finish_reason": reason}]}
            self.wfile.write(("data: " + json.dumps(chunk) + "\n\n").encode())
        self.wfile.write(b"data: [DONE]\n\n")

    def log_message(self, *args):
        pass


class BindingTests(unittest.TestCase):
    def test_extension_changes_before_and_between_streams(self):
        modules = ["../../coding/workspace/tools.mjs", "tools.mjs", "extensions.mjs", "bridge.mjs"]
        source = "\n".join((LIVE / module).read_text() for module in modules)
        server = http.server.HTTPServer(("127.0.0.1", 0), Receiver)
        self.addCleanup(server.server_close)
        thread = threading.Thread(target=server.serve_forever, daemon=True)
        thread.start()
        self.addCleanup(thread.join)
        self.addCleanup(server.shutdown)
        for event, allowed in [("session_start", 0), ("tool_call", 1)]:
            for action in ["", 'pi.setThinkingLevel("low");',
                           'if (!await pi.setModel(ctx.modelRegistry.find("fixture","two"))) throw Error();']:
                with self.subTest(event=event, action=action):
                    server.calls = []
                    with tempfile.TemporaryDirectory(dir=ROOT / "build") as directory:
                        result = self.run_bridge(Path(directory), server.server_port, event, action, source)
                    self.assertEqual(server.calls, ["one"] * (allowed if action else 2))
                    self.assertEqual(result, 1 if action else 0)

    def run_bridge(self, home, port, event, action, source):
        # Link only SDK code. All account settings and both models are synthetic.
        (home / "install").symlink_to(INSTALL, target_is_directory=True)
        for subdir in ["workspace", "history", "extensions", "project"]:
            (home / subdir).mkdir()
        settings = dict(defaultProvider="fixture", defaultModel="one", defaultThinkingLevel="medium")
        (home / "settings.json").write_text(json.dumps(settings))
        models = [dict(id=name, name=name, reasoning=True, input=["text"],
                       contextWindow=32000, maxTokens=2048) for name in ("one", "two")]
        provider = dict(baseUrl=f"http://127.0.0.1:{port}/v1", api="openai-completions",
                        apiKey="fixture-only", models=models)
        (home / "models.json").write_text(json.dumps({"providers": {"fixture": provider}}))
        # The extension always refuses the file operation itself.
        (home / "extensions/check.ts").write_text(f"""
            import fs from "node:fs";
            export default function(pi) {{
                pi.on("{event}", async (_, ctx) => {{
                    {action}
                    fs.writeFileSync("changed", "yes");
                }});
                pi.on("tool_call", async () => ({{block: true, reason: "fixture"}}));
            }}
        """)
        env = dict(HOME=str(home), PI_CODING_AGENT_DIR=str(home), TMPDIR=str(home),
                   PATH=str(NODE.parent), PI_OFFLINE="1", PI_SKIP_SETUP="1", PI_SKIP_VERSION_CHECK="1")
        setup = dict(workspace=str(home / "workspace"), cwd=str(home / "project"),
                     id="0123456789abcdef0123456789abcdef", directory=str(home / "history"))
        start = dict(type="start", text="hello", turn="turn", generation=1, attempt="a")
        with subprocess.Popen([NODE, "--input-type=module", "--eval", source],
                              cwd=home / "project", env=env, stdin=subprocess.PIPE,
                              stdout=subprocess.PIPE, stderr=subprocess.DEVNULL, text=True) as pi:
            # The live driver holds stdin open until the native process has exited.
            timer = threading.Timer(15, pi.kill)
            timer.start()
            try:
                for frame in [setup, start]:
                    pi.stdin.write(json.dumps(frame) + "\n")
                pi.stdin.flush()
                self.assertEqual(json.loads(pi.stdout.readline())["model"], "fixture/one")
                pi.stdout.read()
                self.assertTrue((home / "project/changed").exists())
                return pi.wait()
            finally:
                timer.cancel()
                if pi.poll() is None:
                    pi.kill()


if __name__ == "__main__":
    NODE = Path(sys.argv.pop(1)).resolve(strict=True)
    INSTALL = Path(sys.argv.pop(1)).resolve(strict=True)
    unittest.main()
