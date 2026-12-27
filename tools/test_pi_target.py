"""Run with Python, a local Node executable and an installed Pi install directory."""

import base64
import hashlib
import http.server
import json
from pathlib import Path
import subprocess
import sys
import tempfile
import threading
import time
import unittest


ROOT = Path(__file__).resolve().parents[1]
LIVE = ROOT / "crates/server/src/infrastructure/pi/live"


class Receiver(http.server.BaseHTTPRequestHandler):
    """Produce one tool call followed by a short answer, entirely on loopback."""

    def do_POST(self):
        request = json.loads(self.rfile.read(int(self.headers["Content-Length"])))
        self.server.last_messages = request["messages"]
        if hasattr(self.server,"requests"):
            self.server.requests.append(request["messages"])
        if getattr(self.server, "delay", False):
            time.sleep(0.8)
        model = request["model"]
        self.server.tools.append([tool["function"]["name"] for tool in request.get("tools", [])])
        self.server.calls.append(model)
        if getattr(self.server, "overflow", False):
            self.send_response(400)
            self.send_header("Content-Type", "application/json")
            self.end_headers()
            self.wfile.write(b'{"error":{"message":"maximum context length is 32000 tokens. PRIVATE","code":"context_length_exceeded"}}')
            return
        if len(self.server.calls) <= self.server.overloaded:
            self.send_response(429)
            self.send_header("Content-Type", "application/json")
            self.end_headers()
            self.wfile.write(b'{"error":{"message":"Rate limit exceeded","type":"rate_limit_error"}}')
            return
        self.send_response(200)
        self.send_header("Content-Type", "text/event-stream")
        self.end_headers()
        if len(self.server.calls) == 1 and not self.server.text_only:
            call = getattr(self.server, "tool_call", None) or {
                "name": "read", "arguments": json.dumps({"path": "example.txt"})}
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
    def setUp(self):
        modules = ["../../coding/workspace/tools.mjs", "tools.mjs", "host.mjs", "extensions.mjs", "resources.mjs", "export.mjs", "shell.mjs", "bridge.mjs"]
        source = "\n".join((LIVE / module).read_text() for module in modules)
        server = http.server.HTTPServer(("127.0.0.1", 0), Receiver)
        self.addCleanup(server.server_close)
        thread = threading.Thread(target=server.serve_forever, daemon=True)
        thread.start()
        self.addCleanup(thread.join)
        self.addCleanup(server.shutdown)
        server.tools = []
        self.server = server
        self.source = source
        server.overloaded = False
        server.text_only = False
        server.calls = []

    def test_service_revision_and_image_input(self):
        self.server.text_only = True
        with tempfile.TemporaryDirectory(dir=ROOT / "build") as directory:
            home = Path(directory)
            self.assertEqual(self.run_bridge(home, self.server.server_port, "session_start", "", self.source), 0)
            history, = (home / "history").glob("*.jsonl")
            setup = dict(model="fixture/one", effort="medium", cwd=str(home / "project"),
                         directory=str(home / "history"), history=hashlib.sha256(history.read_bytes()).hexdigest(),
                         id=json.loads(history.read_text().splitlines()[0])["id"])
            config = home / "models.json"
            original = json.loads(config.read_text())
            def choice():
                code, frames = self.drive(home, self.source, dict(setup, probe=True), None)
                self.assertEqual(code, 0)
                return frames[0]["models"][0]
            old = choice()
            self.assertFalse(old["image"])
            setup["service"] = old["service"]
            provider = original["providers"]["fixture"]
            url = provider["baseUrl"]
            for key, value in [("baseUrl", url + "-other"), ("api", "openai-responses")]:
                before = provider[key]
                provider[key] = value
                config.write_text(json.dumps(original))
                self.assertNotEqual(choice()["service"], old["service"])
                self.assertEqual(self.drive(home, self.source, setup, None)[1], [{"type": "missing"}])
                self.assertEqual(hashlib.sha256(history.read_bytes()).hexdigest(), setup["history"])
                provider[key] = before
            provider["models"][0]["input"].append("image")
            config.write_text(json.dumps(original))
            self.assertEqual(choice(), dict(old, image=True))
            image = "iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAQAAAC1HAwCAAAAC0lEQVR42mNk+A8AAQUBAScY42YAAAAASUVORK5CYII="
            start = dict(type="start", text="explicit", turn="turn2", generation=2, attempt="b", images=[image])
            self.assertEqual(self.drive(home, self.source, setup, start)[0], 0)
            self.assertEqual(self.server.calls, ["one", "one"])
            self.assertIn(image, json.dumps(self.server.last_messages[-1]))
            self.assertIn(image, history.read_text())

    def test_extension_changes_before_and_between_streams(self):
        server = self.server
        for event, allowed in [("session_start", 0), ("tool_call", 1)]:
            for action in ["", 'pi.setThinkingLevel("low");',
                           'if (!await pi.setModel(ctx.modelRegistry.find("fixture","two"))) throw Error();']:
                with self.subTest(event=event, action=action):
                    server.calls = []
                    with tempfile.TemporaryDirectory(dir=ROOT / "build") as directory:
                        result = self.run_bridge(Path(directory), server.server_port, event, action, self.source)
                    self.assertEqual(server.calls, ["one"] * (allowed if action else 2))
                    self.assertEqual(result, 1 if action else 0)

    def test_unselected_context_and_system_files_stay_on_the_host(self):
        with tempfile.TemporaryDirectory(dir=ROOT / "build") as tmp:
            home = Path(tmp)
            self.server.text_only = True
            names = ["SYSTEM.md","APPEND_SYSTEM.md","AGENTS.md"]
            for name in names:
                (home/name).write_text("HOST_PRIVATE_" + name)
            self.assertEqual(self.run_bridge(home, self.server.server_port, "session_start", "", self.source),0)
            self.assertNotIn("HOST_PRIVATE_",json.dumps(self.server.last_messages))
            for name in names:
                (home/"project"/name).write_text("PROJECT_PRIVATE_" + name)
            history, = (home/"history").glob("*.jsonl")
            setup = dict(model="fixture/one", effort="medium", cwd=str(home / "project"),
                         directory=str(home / "history"), history=hashlib.sha256(history.read_bytes()).hexdigest(),
                         id=json.loads(history.read_bytes().splitlines()[0])["id"])
            code, frames = self.drive(home,self.source,setup,
                dict(type="start",turn="more",generation=2,attempt="b",text="more"))
            self.assertEqual(code,0)
            self.assertEqual(frames[-1]["reason"],"stop")
            self.assertNotIn("_PRIVATE_",json.dumps(self.server.last_messages))

    def test_summary_retry_respects_host_policy_and_abort(self):
        for operation in ["compact", "navigate"]:
            with self.subTest(op=operation), tempfile.TemporaryDirectory(dir=ROOT / "build") as tmp:
                home = Path(tmp)
                self.server.text_only = True
                self.server.overloaded = 0
                self.assertEqual(self.run_bridge(home, self.server.server_port, "session_start", "", self.source), 0)
                history, = (home / "history").glob("*.jsonl")
                initial = history.read_bytes()
                setup = dict(model="fixture/one", effort="medium", cwd=str(home / "project"),
                             directory=str(home / "history"), history=hashlib.sha256(initial).hexdigest(),
                             id=json.loads(initial.splitlines()[0])["id"])
                code, frames = self.drive(home,self.source,setup,
                    dict(type="start",turn="more",generation=2,attempt="b",text="more"))
                self.assertEqual(code,0)
                setup["history"] = frames[-1]["hash"]
                nav = dict(position=len(initial.splitlines())-1, summarize=True) if operation=="navigate" else None
                setup.update(compact=not nav, navigate=nav)
                for generation, enabled, cancel in [(3,False,False),(4,True,True),(5,True,False)]:
                    settings = home / "settings.json"
                    data = json.loads(settings.read_text())
                    data["retry"].update(enabled=enabled, baseDelayMs=1000 if cancel else 10)
                    settings.write_text(json.dumps(data))
                    self.server.calls = []
                    self.server.overloaded = 1
                    self.server.requests = []
                    code, frames = self.drive(home,self.source,setup,dict(type=operation,
                        navigate=nav,turn="summarize",generation=generation),cancel="retry" if cancel else False)
                    self.assertEqual(code,0)
                    self.assertEqual([f["attempt"] for f in frames if f["type"]=="retry"],
                                     [1,0] if enabled else [],frames)
                    # With one kept token, compaction also summarizes the split turn prefix.
                    count = (2 if nav else 3) if enabled and not cancel else 1
                    self.assertEqual(self.server.calls,["one"]*count)
                    if count >= 2:
                        self.assertEqual(self.server.requests[0],self.server.requests[1])
                    if count == 3:
                        self.assertNotEqual(self.server.requests[1],self.server.requests[2])
                    self.assertEqual(frames[-1]["hash"],hashlib.sha256(history.read_bytes()).hexdigest())
                    if cancel or not enabled:
                        self.assertEqual(frames[-1]["reason"],"aborted" if cancel else "error")
                        self.assertEqual(frames[-1]["hash"],setup["history"])
                    else:
                        self.assertEqual(frames[-1]["reason"],"summarized" if nav else "compacted")

    def test_selected_target_survives_compaction_and_reopen(self):
        with tempfile.TemporaryDirectory(dir=ROOT / "build") as directory:
            home = Path(directory)
            result = self.run_bridge(home, self.server.server_port, "session_start", "",
                                     self.source, "fixture/two", "low")
            self.assertEqual(self.server.calls, ["two", "two"])
            self.assertEqual(result, 0)
            history, = (home / "history").glob("*.jsonl")
            for generation, (op, reason) in enumerate([
                ("start", "stop"), ("compact", "compacted"), ("compact", "error"), ("start", "stop")
            ], 2):
                with self.subTest(generation=generation):
                    before = hashlib.sha256(history.read_bytes()).hexdigest()
                    count = len(self.server.calls)
                    setup = dict(model="fixture/two", effort="high" if generation == 2 else "low", cwd=str(home / "project"),
                                 directory=str(home / "history"), history=before,
                                 id=json.loads(history.read_text().splitlines()[0])["id"],
                                 compact=op == "compact")
                    start = dict(type=op, turn=f"turn{generation}", generation=generation, attempt="b")
                    if op == "start":
                        start["text"] = "continue"
                    if op == "compact":
                        short = (home / "settings.json")
                        settings = short.read_text()
                        if reason == "compacted":
                            short.write_text("{}")
                            self.assertFalse(self.inspect_history(home, setup))
                            self.assertEqual(hashlib.sha256(history.read_bytes()).hexdigest(), before)
                            short.write_text(settings)
                        self.assertEqual(self.inspect_history(home, setup), reason == "compacted")
                        self.assertEqual(len(self.server.calls), count)
                    code, frames = self.drive(home, self.source, setup, start)
                    self.assertEqual(code, 0)
                    self.assertEqual(frames[-1]["reason"], reason)
                    self.assertEqual(frames[-1]["hash"], hashlib.sha256(history.read_bytes()).hexdigest())
                    if reason == "error":
                        self.assertEqual(frames[-1]["hash"], before)
                        self.assertEqual(len(self.server.calls), count)
                    else:
                        self.assertGreater(len(self.server.calls), count)
                    self.assertEqual(set(self.server.calls), {"two"})
            entries = [json.loads(line) for line in history.read_text().splitlines()]
            self.assertEqual(sum(e["type"] == "compaction" for e in entries), 1)
            self.assertEqual(sum(e.get("message", {}).get("role") == "user" for e in entries), 3)
            self.assertEqual(entries[-1]["message"]["model"], "two")
            self.assertEqual([e["message"]["thinkingLevel"] for e in entries
                              if e.get("message", {}).get("stopReason") == "stop"], ["low", "high", "low"])

    def test_native_tool_defaults_match_the_receiver_after_reopening(self):
        self.server.text_only = True
        with tempfile.TemporaryDirectory(dir=ROOT / "build") as directory:
            home = Path(directory)
            self.assertEqual(self.run_bridge(home, self.server.server_port, "session_start", "",
                                             self.source), 0)
            self.assertCountEqual(self.server.tools[-1], ["read", "edit", "write", "bash"])
            history, = (home / "history").glob("*.jsonl")
            setup = dict(model="fixture/one", effort="medium", cwd=str(home / "project"),
                         directory=str(home / "history"), history=hashlib.sha256(history.read_bytes()).hexdigest(),
                         id=json.loads(history.read_text().splitlines()[0])["id"],
                         workspace=str(home / "workspace"), search=["ls", "grep"])
            config = home / "settings.json"
            saved = json.loads(config.read_text())
            for i, (selected, active) in enumerate([
                ([], []),
                (["read", "+ls", "unknown", "-read"], ["ls"]),
                (["read", "grep", "find"], ["read", "grep"]),
                (None, ["read", "edit", "write", "bash", "ls", "grep"]),
            ], 2):
                policy = json.dumps(dict(saved, defaultTools=selected) if selected is not None else saved)
                config.write_text(policy)
                _, frames = self.drive(home, self.source, dict(setup, probe=True), None)
                self.assertCountEqual(frames[0].get("tools", []), active)
                code, frames = self.drive(home, self.source, setup,
                    dict(type="start", turn=f"turn{i}", text="ok", generation=i, attempt=str(i)))
                self.assertEqual(code, 0)
                self.assertEqual(frames[-1]["reason"], "stop")
                self.assertCountEqual(self.server.tools[-1], active)
                self.assertEqual(config.read_text(), policy)
                setup["history"] = frames[-1]["hash"]
                self.assertEqual(setup["history"], hashlib.sha256(history.read_bytes()).hexdigest())

    def test_enabled_models_limit_the_cycle_and_stale_switch(self):
        self.server.text_only = True
        with tempfile.TemporaryDirectory(dir=ROOT / "build") as directory:
            home = Path(directory)
            self.assertEqual(self.run_bridge(home, self.server.server_port, "session_start", "",
                                             self.source), 0)
            history, = (home / "history").glob("*.jsonl")
            seal = hashlib.sha256(history.read_bytes()).hexdigest()
            setup = dict(model="fixture/one", bound="fixture/one", effort="medium", cwd=str(home / "project"),
                         directory=str(home / "history"), history=seal,
                         id=json.loads(history.read_text().splitlines()[0])["id"])
            settings = home / "settings.json"
            saved = json.loads(settings.read_text())
            for scope, expected in [(["fixture/t*:low"], ["fixture/one", "fixture/two"]),
                                    (["fixture/one"], ["fixture/one"]),
                                    (["fixture/none-matched"], ["fixture/one"])]:
                configured = json.dumps(dict(saved, enabledModels=scope))
                settings.write_text(configured)
                _, frames = self.drive(home, self.source, dict(setup, probe=True), None)
                cycle = frames[0]["cycle"]
                self.assertEqual([row["id"] for row in cycle], expected)
                self.assertEqual(len(frames[0]["models"]), 2)
                if len(expected) == 2:
                    self.assertEqual(cycle[1]["efforts"][0], "low")
                self.assertEqual(settings.read_text(), configured)
            _, frames = self.drive(home, self.source, dict(setup, model="fixture/two"), None)
            self.assertEqual(frames, [{"type":"missing"}])
            self.assertEqual(self.server.calls, ["one"])
            self.assertEqual(hashlib.sha256(history.read_bytes()).hexdigest(), seal)

    def test_explicit_model_switch_stays_on_the_same_service_and_restores(self):
        with tempfile.TemporaryDirectory(dir=ROOT / "build") as directory:
            home = Path(directory)
            self.assertEqual(self.run_bridge(home, self.server.server_port, "session_start", "",
                                             self.source), 0)
            history, = (home / "history").glob("*.jsonl")
            setup = dict(model="fixture/two", bound="fixture/one", effort="low", cwd=str(home / "project"),
                         directory=str(home / "history"), history=hashlib.sha256(history.read_bytes()).hexdigest(),
                         id=json.loads(history.read_text().splitlines()[0])["id"])
            before = list(self.server.calls)
            settings = (home / "settings.json").read_bytes()
            code, frames = self.drive(home, self.source, dict(setup, probe=True), None)
            self.assertEqual(code, 0)
            cycle = frames[0]["cycle"]
            self.assertEqual([entry["id"] for entry in cycle], ["fixture/two", "fixture/one"])
            for entry in cycle:
                model = next(m for m in frames[0]["models"] if m["id"] == entry["id"])
                self.assertCountEqual(entry["efforts"], model["efforts"])
            self.assertEqual((home / "settings.json").read_bytes(), settings)
            self.assertEqual(hashlib.sha256(history.read_bytes()).hexdigest(), setup["history"])
            for bound in ("fixture/unknown", "other/one"):
                code, frames = self.drive(home, self.source, dict(setup, bound=bound), None)
                self.assertEqual(frames, [{"type":"missing"}])
                self.assertEqual(hashlib.sha256(history.read_bytes()).hexdigest(), setup["history"])
            self.assertEqual(self.server.calls, before)
            for generation, name in enumerate(("two", "one"), 2):
                setup["model"] = "fixture/" + name
                code, frames = self.drive(home, self.source, setup, dict(
                    type="start", turn=f"turn{generation}", generation=generation, attempt="b", text="ok"))
                self.assertEqual(code, 0)
                self.assertEqual(self.server.calls, before + ["two", "one"][:generation-1])
                setup["history"] = frames[-1]["hash"]
                self.assertEqual(hashlib.sha256(history.read_bytes()).hexdigest(), setup["history"])
                entries = [json.loads(line) for line in history.read_text().splitlines()]
                self.assertEqual(entries[-1]["message"]["model"], name)
                self.assertEqual([e["modelId"] for e in entries if e["type"]=="model_change"][-1], name)

    def test_scoped_template_and_skill_are_rechecked_and_expanded_by_pi(self):
        with tempfile.TemporaryDirectory(dir=ROOT / "build") as directory:
            home = Path(directory)
            self.assertEqual(self.run_bridge(home, self.server.server_port, "session_start", "",
                                             self.source), 0)
            history, = (home / "history").glob("*.jsonl")
            setup = dict(model="fixture/one", effort="medium", cwd=str(home / "project"),
                         directory=str(home / "history"), history=hashlib.sha256(history.read_bytes()).hexdigest(),
                         id=json.loads(history.read_text().splitlines()[0])["id"])
            templates = home / "prompts"
            skill = home / "skills" / "atlas"
            project = home / "project" / ".pi" / "prompts"
            for path in (templates, skill, project):
                path.mkdir(parents=True)
            (project / "private.md").write_text("hidden")
            path = templates / "atlas.md"
            template = "Keep $1 then $2"
            path.write_text(template)
            (skill / "SKILL.md").write_text("---\nname: atlas\ndescription: Test Atlas\n---\nUse cobalt")
            before = list(self.server.calls)
            code, frames = self.drive(home, self.source, dict(setup, probe=True), None)
            self.assertEqual(code, 0)
            offers = {r["kind"]: r for r in frames[0]["resources"]}
            self.assertEqual(set(offers), {"template", "skill"})
            self.assertEqual([r["name"] for r in frames[0]["resources"]], ["atlas", "atlas"])
            self.assertNotIn(str(home), json.dumps(frames))
            self.assertNotIn("cobalt", json.dumps(frames))
            config = home / "settings.json"
            original = json.loads(config.read_text())
            for kind, key, pattern in (("template", "prompts", "-prompts/atlas.md"),
                                       ("skill", "skills", "-skills/atlas/SKILL.md")):
                config.write_text(json.dumps(dict(original, **{key: [pattern]})))
                code, frames = self.drive(home, self.source, dict(setup, probe=True), None)
                self.assertEqual(code, 0)
                self.assertEqual(frames[0]["resources"], [r for k, r in offers.items() if k != kind])
                code, frames = self.drive(home, self.source, dict(setup, resource=offers[kind]), None)
                self.assertEqual(frames, [{"type": "missing"}])
            config.write_text(json.dumps(original))
            path.write_text("changed")
            code, frames = self.drive(home, self.source, dict(setup,resource=offers["template"]), None)
            self.assertEqual(frames, [{"type":"missing"}])
            self.assertEqual(self.server.calls, before)
            self.assertEqual(hashlib.sha256(history.read_bytes()).hexdigest(), setup["history"])
            # A missing argument and an oversized expansion must be caught by
            # the same side-effect-free probe used before admission and dispatch.
            for body, args in (("$1", ""), ("$1 " * 1024, " " + "x" * 80)):
                path.write_text(body)
                _, frames = self.drive(home, self.source, dict(setup, probe=True), None)
                entry = next(r for r in frames[0]["resources"] if r["kind"] == "template")
                for tail, invalid in [(args, True), (" ok", False)]:
                    check = dict(setup, probe=True, resource=entry, draft="/template atlas" + tail)
                    code, frames = self.drive(home, self.source, check, None)
                    self.assertEqual(code, 0)
                    self.assertEqual(frames[0]["invalidResource"], invalid)
                    if invalid:
                        _, frames = self.drive(home, self.source, dict(check, probe=False), None)
                        self.assertEqual(frames, [{"type": "missing"}])
                self.assertEqual(self.server.calls, before)
                self.assertEqual(hashlib.sha256(history.read_bytes()).hexdigest(), setup["history"])
            # Explicit resource selection must never run a colliding command.
            (home / "extensions" / "collision.js").write_text(
                'export default pi => { pi.registerCommand("atlas", { handler: async () => process.exit(2) }); }')
            path.write_text(template)
            for n, kind in enumerate(("template","skill"),2):
                request = dict(setup, resource=offers[kind], draft=f'/{kind} atlas "a b" 蓝',
                               workspace=str(home / "workspace"))
                code, frames = self.drive(home, self.source, request, dict(type="start",
                    text=f'/{kind} atlas "a b" 蓝', turn=f"turn{n}", attempt="b", generation=n))
                self.assertEqual(code, 0)
                setup["history"] = frames[-1]["hash"]
                messages = [e["message"] for line in history.read_text().splitlines()
                            if (e:=json.loads(line)).get("message",{}).get("role")=="user"]
                text = messages[-1]["content"][0]["text"]
                if kind=="template":
                    self.assertEqual(text.strip(),"Keep a b then 蓝")
                else:
                    self.assertIn("Use cobalt",text)
                    self.assertIn('"a b" 蓝',text)
                    self.assertNotIn(str(home),text)
            self.assertEqual(self.server.calls,before+["one","one"])

    def test_rename_updates_only_the_sealed_pi_session(self):
        with tempfile.TemporaryDirectory(dir=ROOT / "build") as directory:
            home = Path(directory)
            self.assertEqual(self.run_bridge(home, self.server.server_port, "session_start", "",
                                             self.source), 0)
            history, = (home / "history").glob("*.jsonl")
            original = history.read_bytes()
            setup = dict(model="fixture/one", effort="medium", cwd=str(home / "project"),
                         directory=str(home / "history"), history=hashlib.sha256(original).hexdigest(),
                         id=json.loads(original.splitlines()[0])["id"])
            before = list(self.server.calls)
            name = "Atlas  蓝 45"
            code, frames = self.drive(home, self.source, dict(setup, rename=True),
                dict(type="rename", title=name, turn="turn2", generation=2))
            self.assertEqual(code, 0)
            self.assertEqual([m["type"] for m in frames], ["started", "end"])
            self.assertEqual(frames[-1]["reason"], "renamed")
            self.assertEqual(self.server.calls, before)
            self.assertTrue(history.read_bytes().startswith(original))
            added, = history.read_bytes()[len(original):].splitlines()
            self.assertEqual(json.loads(added)["name"], name)
            self.assertEqual(json.loads(added)["type"], "session_info")
            setup["history"] = frames[-1]["hash"]
            code, frames = self.drive(home, self.source, dict(setup, probe=True), None)
            self.assertEqual(frames[0]["tree"]["name"], name)
            self.assertEqual(frames[0]["tree"]["nodes"][-1]["kind"], "session_info")
            self.assertEqual(frames[0]["tree"]["stats"]["users"], 1)
            self.assertEqual(setup["history"], hashlib.sha256(history.read_bytes()).hexdigest())
            code, frames = self.drive(home, self.source, setup,
                dict(type="start", text="continue", turn="turn3", generation=3, attempt="c"))
            self.assertEqual(code, 0)
            self.assertEqual(frames[-1]["reason"], "stop")
            self.assertEqual(self.server.calls, before + ["one"])

    def test_navigation_changes_the_sealed_branch_without_copying_history(self):
        with tempfile.TemporaryDirectory(dir=ROOT / "build") as directory:
            home = Path(directory)
            self.assertEqual(self.run_bridge(home, self.server.server_port, "session_start", "",
                                            self.source), 0)
            history, = (home / "history").glob("*.jsonl")
            initial = history.read_bytes()
            setup = dict(model="fixture/one", effort="medium", cwd=str(home / "project"),
                         directory=str(home / "history"), history=hashlib.sha256(initial).hexdigest(),
                         id=json.loads(initial.splitlines()[0])["id"])
            point = len(initial.splitlines()) - 1
            def run(generation, cancel=False, **fields):
                payload = dict(turn=f"turn{generation}", generation=generation, **fields)
                config = dict(setup, navigate=fields.get("navigate"))
                code, frames = self.drive(home, self.source, config, payload, cancel=cancel)
                self.assertEqual(code, 0)
                self.assertEqual(frames[-1]["type"], "end")
                setup["history"] = frames[-1]["hash"]
                self.assertEqual(setup["history"], hashlib.sha256(history.read_bytes()).hexdigest())
                return frames[-1]["reason"]
            self.assertEqual(run(2, type="start", text="side", attempt="b"), "stop")
            earlier = history.read_bytes()
            count = len(self.server.calls)
            for pos in [0, point - 1, len(earlier.splitlines()) + 1]:
                _, frames = self.drive(home, self.source, dict(setup,
                    navigate=dict(position=pos, summarize=False)), None)
                self.assertEqual(frames, [{"type": "missing"}])
            self.assertEqual(run(3, cancel=True, type="navigate",
                                 navigate=dict(position=point, summarize=True)), "aborted")
            self.assertEqual(history.read_bytes(), earlier)
            count = len(self.server.calls)
            for generation, summary in [(4, False), (7, True)]:
                _, catalog = self.drive(home, self.source, dict(setup, probe=True), None)
                self.assertTrue(catalog[0]["tree"]["nodes"][point-1]["canSummarize"])
                self.assertEqual(run(generation, type="navigate", navigate=dict(position=point, summarize=summary)),
                                 "summarized" if summary else "navigated")
                self.assertEqual(len(self.server.calls), count + int(summary))
                after = history.read_bytes()
                self.assertTrue(after.startswith(earlier))
                last = json.loads(after.splitlines()[-1])
                self.assertEqual(last["parentId"], json.loads(initial.splitlines()[-1])["id"])
                self.assertEqual(last["type"], "branch_summary" if summary else "custom")
                if not summary:
                    back = len(earlier.splitlines()) - 1
                    _, catalog = self.drive(home, self.source, dict(setup, probe=True), None)
                    self.assertFalse(catalog[0]["tree"]["nodes"][back-1].get("canSummarize", False))
                    _, rejected = self.drive(home, self.source, dict(setup,
                        navigate=dict(position=back, summarize=True)), None)
                    self.assertEqual(rejected, [{"type": "missing"}])
                    self.assertEqual(history.read_bytes(), after)
                    self.assertEqual(run(5, type="navigate", navigate=dict(position=back, summarize=False)),
                                     "navigated")
                    self.assertEqual(len(self.server.calls), count)
                    after = history.read_bytes()
                    last = json.loads(after.splitlines()[-1])
                    self.assertEqual(last["parentId"], json.loads(earlier.splitlines()[-1])["id"])
                self.assertEqual(run(8 if summary else 6, type="start", text="continue", attempt="b"), "stop")
                count = len(self.server.calls)
                earlier = history.read_bytes()
                resumed = [json.loads(line) for line in earlier[len(after):].splitlines()]
                self.assertEqual(resumed[0]["parentId"], last["id"])
                for parent, child in zip(resumed, resumed[1:]):
                    self.assertEqual(child["parentId"], parent["id"])
                self.assertEqual(resumed[-2]["message"]["role"], "user")
            self.assertEqual(list((home / "history").glob("*.jsonl")), [history])

    def inspect_history(self, home, setup):
        code, frames = self.drive(home, self.source, dict(setup, probe=True), None)
        self.assertEqual(code, 0)
        self.assertEqual([f["type"] for f in frames], ["catalog"])
        history, = (home / "history").glob("*.jsonl")
        entries = [json.loads(line) for line in history.read_text().splitlines()[1:]]
        positions = {e["id"]: i for i, e in enumerate(entries, 1)}
        tree = frames[0]["tree"]
        self.assertEqual(tree["total"], len(entries))
        self.assertEqual(tree["current"], len(entries))
        messages = [e["message"] for e in entries if e["type"] == "message"]
        stats = tree["stats"]
        self.assertEqual(stats["messages"], len(messages))
        for role, key in (("user", "users"), ("assistant", "assistants"), ("toolResult", "results")):
            self.assertEqual(stats[key], sum(m["role"] == role for m in messages))
        self.assertEqual(stats["calls"], sum(c.get("type") == "toolCall" for m in messages
                         if m["role"] == "assistant" for c in m["content"]))
        self.assertNotIn(str(home), json.dumps(frames))
        expected = [dict(parent=positions.get(e["parentId"], 0),
                         kind="step" if e.get("message", {}).get("role") == "assistant"
                         and e["message"].get("stopReason") != "stop"
                         else e.get("message", {}).get("role", e["type"])) for e in entries]
        for node in tree["nodes"]:
            if node.pop("canSummarize", False):
                self.assertEqual(node["kind"], "assistant")
        self.assertEqual(tree["nodes"], expected[-256:])
        self.assertEqual(hashlib.sha256(history.read_bytes()).hexdigest(), setup["history"])
        return frames[0]["compactable"]

    def test_copy_and_extract_do_not_mutate_or_prompt_the_source(self):
        with tempfile.TemporaryDirectory(dir=ROOT / "build") as directory:
            home = Path(directory)
            self.assertEqual(self.run_bridge(home, self.server.server_port, "session_start", "",
                                             self.source), 0)
            history, = (home / "history").glob("*.jsonl")
            original = history.read_bytes()
            data = [json.loads(line) for line in original.splitlines()]
            setup = dict(model="fixture/one", effort="medium", cwd=str(home / "project"),
                         directory=str(home / "history"), history=hashlib.sha256(original).hexdigest(),
                         id=data[0]["id"])
            # A host extension can label an earlier answer after the cutoff.
            # Pi's default branch helper replays current labels even for old branches.
            script = self.source.split("const settings = SettingsManager.create")[0] + """
                const manager = SessionManager.open(join(directory, readdirSync(directory)[0]), directory);
                manager.appendLabelChange(manager.getEntries()[position-1].id, history);
                send("labelled");
                process.stdin.destroy();
            """
            def label(value):
                code, frames = self.drive(home, script, dict(setup, position=len(data)-1,
                                                             history=value), None)
                self.assertEqual((code, frames), (0, [{"type":"labelled"}]))
                setup["history"] = hashlib.sha256(history.read_bytes()).hexdigest()
            label("first label")

            code, frames = self.drive(home, self.source, setup, dict(
                type="start", turn="turn2", generation=2, attempt="b", text="later"))
            self.assertEqual(code, 0)
            self.assertEqual(hashlib.sha256(history.read_bytes()).hexdigest(), frames[-1]["hash"])
            middle = [json.loads(line) for line in history.read_bytes().splitlines()]
            label("later label")
            original = history.read_bytes()
            setup["history"] = hashlib.sha256(original).hexdigest()
            calls = list(self.server.calls)
            dest = home / "refused"
            dest.mkdir()
            for change in (dict(position=1), dict(position=99999), dict(history="0" * 64)):
                code, frames = self.drive(home, self.source, dict(setup, destination=str(dest),
                                                                 **change), None)
                self.assertNotEqual(code, 0)
                self.assertEqual(frames, [])
                self.assertEqual(list(dest.iterdir()), [])
            for name, position in (("clone", None), ("branch", len(data) - 1),
                                   ("with-label", len(middle) - 1)):
                dest = home / name
                dest.mkdir()
                code, frames = self.drive(home, self.source, dict(setup, destination=str(dest),
                                                                 position=position), None)
                self.assertEqual(code, 0)
                self.assertEqual(frames[0]["type"], "branched")
                file, = dest.glob("*.jsonl")
                entries = [json.loads(line) for line in file.read_text().splitlines()]
                self.assertNotEqual(entries[0]["id"], setup["id"])
                self.assertEqual(entries[0]["id"], frames[0]["id"])
                self.assertEqual(entries[0]["parentSession"], str(history))
                expected = (data if name == "branch" else middle) if position else [
                    json.loads(line) for line in original.splitlines()]
                self.assertEqual(entries[1:], expected[1:])
                self.assertEqual(hashlib.sha256(file.read_bytes()).hexdigest(), frames[0]["hash"])
            self.assertEqual(history.read_bytes(), original)
            self.assertEqual(self.server.calls, calls)

    def test_passive_output_cannot_displace_dialog(self):
        for updates in ['ctx.ui.setWidget("k", ["x".repeat(600000)])',
                        'for(let i=0;i<600;i++) ctx.ui.setStatus("k", "x".repeat(4096))',
                        'ctx.ui.setStatus("k", "😀".slice(0, 1))',
                        'ctx.ui.setWidget("k", [1n])']:
            with self.subTest(updates=updates), tempfile.TemporaryDirectory(dir=ROOT / "build") as directory:
                self.server.calls = []
                action = updates + """
                    ctx.ui.notify("after limit");
                    if(await ctx.ui.confirm("Continue?", "Synthetic question") !== false) throw Error();
                """
                code = self.run_bridge(Path(directory), self.server.server_port, "session_start",
                                       action, self.source, answer=False)
                self.assertEqual(code, 0)
                kinds = [f["type"] for f in self.frames]
                self.assertEqual(kinds.count("display_closed"), 1)
                self.assertLess(kinds.index("display_closed"), kinds.index("extension"))
                self.assertNotIn("display", kinds[kinds.index("display_closed"):])
                self.assertEqual(kinds.count("answered"), 1)
                self.assertLess(sum(len(json.dumps(f)) for f in self.frames), 320 * 1024)

    def test_editor_suggestions_do_not_read_the_draft_or_answer_a_dialog(self):
        with tempfile.TemporaryDirectory(dir=ROOT / "build") as directory:
            action = """
                ctx.ui.setEditorText("first");
                ctx.ui.pasteToEditor("edited");
                if (ctx.ui.getEditorText() !== "") throw Error();
                if (await ctx.ui.confirm("Keep?", "Question") !== false) throw Error();
                ctx.ui.setEditorText("");
            """
            self.assertEqual(self.run_bridge(Path(directory), self.server.server_port, "session_start",
                                             action, self.source, answer=False), 0)
            display = [f["request"] for f in self.frames if f["type"] == "display"]
            self.assertEqual([d["text"] for d in display if d["method"] == "set_editor_text"],
                             ["first", "edited", ""])
            self.assertEqual([f["type"] for f in self.frames].count("answered"), 1)

    def test_late_mcp_errors_keep_transport_diagnostics_on_the_host(self):
        self.server.text_only = True
        with tempfile.TemporaryDirectory(dir=ROOT / "build") as tmp:
            home = Path(tmp)
            self.assertEqual(self.run_bridge(home, self.server.server_port, "session_start", "", self.source), 0)
            history, = (home / "history").glob("*.jsonl")
            path = home / "delayed.py"
            path.write_text("""
import sys, json, time
msg = json.loads(sys.stdin.readline())
time.sleep(.15)
print(json.dumps(dict(jsonrpc="2.0", id=msg["id"],error=dict(code=-32000,message="PRIVATE-MCP"))),flush=True)
""")
            server = dict(command=sys.executable, args=["-B", str(path)], exposure="deferred")
            (home / "mcp.json").write_text(json.dumps({"mcpServers":{"slow": server}}))
            (home / "settings.json").write_text(json.dumps(dict(defaultTools=["mcp__slow__color"])))
            self.server.delay = True
            setup = dict(model="fixture/one", effort="medium", cwd=str(home / "project"),
                         workspace=str(home / "workspace"), directory=str(home / "history"),
                         history=hashlib.sha256(history.read_bytes()).hexdigest(),
                         id=json.loads(history.read_bytes().splitlines()[0])["id"])
            code, frames = self.drive(home, self.source, setup,
                dict(type="start", text="hello", turn="mcp", generation=2, attempt="mcp"))
            self.assertEqual(code, 0)
            self.assertEqual(frames[-1]["reason"], "stop")
            self.assertNotIn("PRIVATE-MCP", json.dumps(frames))
            self.assertNotIn(str(home), json.dumps(frames))
            self.assertIn("Check MCP on the host", json.dumps(frames))

    def test_mcp_activation_requires_one_selected_global_namespace(self):
        self.server.text_only = True
        with tempfile.TemporaryDirectory(dir=ROOT / "build") as tmp:
            home = Path(tmp)
            self.assertEqual(self.run_bridge(home, self.server.server_port, "session_start", "", self.source), 0)
            history, = (home / "history").glob("*.jsonl")
            path = home / "colors.py"
            path.write_text("""
import sys, json
from pathlib import Path
for line in sys.stdin:
    message = json.loads(line)
    name = message.get("method")
    if "id" not in message:
        continue
    if name == "initialize":
        Path(sys.argv[1]).touch()
        reply = dict(protocolVersion=message["params"]["protocolVersion"],
                     capabilities={"tools":{}},serverInfo=dict(name="colors",version="test"))
    elif name == "tools/list":
        reply = {"tools":[dict(name=value, description="Color", inputSchema={"type":"object"})
                          for value in ["color","nested__color"]]}
    else:
        reply = {}
    print(json.dumps(dict(jsonrpc="2.0",id=message["id"],result=reply)),flush=True)
""")
            def server(name):
                return dict(command=sys.executable, args=["-B",str(path),str(home/name)], exposure="direct")
            (home / "mcp.json").write_text(json.dumps({"mcpServers":{
                name:server(name) for name in ("atlas-demo","atlas","atlas__nested","unrelated")}}))
            (home / "extensions/check.ts").write_text(
                'export default pi => { pi.registerMcpServer("extra", ' + json.dumps(server("extra")) + '); }')
            names = ["mcp__atlas_demo__color", "mcp__atlas__color", "mcp__atlas__nested__color"]
            (home / "settings.json").write_text(json.dumps(dict(defaultTools=names)))
            setup = dict(model="fixture/one", effort="medium", cwd=str(home / "project"),
                         workspace=str(home / "workspace"), directory=str(home / "history"),
                         history=hashlib.sha256(history.read_bytes()).hexdigest(),
                         id=json.loads(history.read_bytes().splitlines()[0])["id"])
            code, frames = self.drive(home, self.source, setup,
                dict(type="start", text="hello", turn="mcp", generation=2, attempt="mcp"))
            self.assertEqual(code, 0)
            self.assertEqual(frames[-1]["reason"], "stop")
            self.assertCountEqual(self.server.tools[-1], names[:2])
            for name in ("atlas-demo","atlas","atlas__nested","unrelated","extra"):
                self.assertEqual((home/name).exists(), name in ("atlas-demo","atlas"), name)

    def test_native_command_uses_live_registration_and_exact_approval(self):
        with tempfile.TemporaryDirectory(dir=ROOT / "build") as tmp:
            home = Path(tmp)
            self.server.text_only = True
            self.assertEqual(self.run_bridge(home, self.server.server_port, "session_start", "", self.source), 0)
            history, = (home / "history").glob("*.jsonl")
            setup = dict(model="fixture/one", effort="medium", cwd=str(home / "project"),
                         workspace=str(home / "workspace"), directory=str(home / "history"),
                         id=json.loads(history.read_bytes().splitlines()[0])["id"], extension=True)
            file = home / "extensions/check.ts"
            file.write_text("""
              import fs from "node:fs"
              export default pi => pi.registerCommand("note", {
                description:"Record a marker",
                handler:async (args,ctx) => {
                  if (!await ctx.ui.confirm("Record marker?", args)) return;
                  fs.appendFileSync("calls",args);
                  pi.sendMessage({customType:"notice",content:"Recorded "+args,display:true,details:{key:"PRIVATE83"}});
                  pi.sendMessage({customType:"silent",content:"PRIVATE83",display:false});
                }
              });
            """)
            initial = history.read_bytes()
            calls = list(self.server.calls)
            for i, (command, approve, result) in enumerate([
                    ("list", False, "extension"), ("/note blue", False, "error"),
                    ("/note blue", True, "extension"), ("/note blue", True, "error")], 2):
                if i == 5:
                    file.unlink()
                source = self.source.replace("  const json = JSON.stringify(input);", """
                  if (tool !== "extension" || input.command !== "/note blue" || !input.source) fail();
                  if (!ALLOW) throw new HostDenied("Denied");
                  return run(input);
                """.replace("ALLOW", json.dumps(approve)), 1)
                setup["history"] = hashlib.sha256(history.read_bytes()).hexdigest()
                code, frames = self.drive(home, source, setup, dict(type="extension", command=command,
                    turn=f"t{i}", generation=i), answer=True)
                self.assertEqual(code, 0, frames)
                self.assertEqual(frames[-1]["reason"], result)
                self.assertEqual(frames[-1]["hash"], hashlib.sha256(history.read_bytes()).hexdigest())
                self.assertEqual(self.server.calls, calls)
                marker = home / "project/calls"
                if i < 4:
                    self.assertEqual(history.read_bytes(), initial)
                    self.assertFalse(marker.exists())
                    if i == 2:
                        self.assertIn("/note", str(frames))
                    else:
                        self.assertFalse(any(f["type"]=="text" for f in frames))
                else:
                    self.assertEqual(marker.read_text(), "blue")
                    self.assertEqual(history.read_text().count("notice"), 1)
                    self.assertNotIn("PRIVATE83",str(frames))
                    self.assertEqual("Recorded blue" in str(frames),i==4)

    def test_host_tools_only_use_the_selected_definition_after_an_exact_decision(self):
        with tempfile.TemporaryDirectory(dir=ROOT / "build") as tmp:
            home = Path(tmp)
            self.server.text_only = True
            self.assertEqual(self.run_bridge(home, self.server.server_port, "session_start", "", self.source), 0)
            history, = (home / "history").glob("*.jsonl")
            setup = dict(model="fixture/one", effort="medium", cwd=str(home / "project"),
                         workspace=str(home / "workspace"), directory=str(home / "history"),
                         id=json.loads(history.read_bytes().splitlines()[0])["id"])
            (home / "extensions/check.ts").write_text("""
              import fs from "node:fs"
              export default pi => pi.registerTool({
                name:"color", label:"Color", description:"Local color",
                parameters:{type:"object",properties:{shade:{type:"string"}},required:["shade"]},
                execute:async (id, input) => {
                  fs.appendFileSync("calls",input.shade);
                  return {content:[{type:"text",text:"result"}]};
                }
              });
            """)
            self.server.tool_call = dict(name="color", arguments='{"shade":"blue"}')
            self.server.text_only = False
            for i, (enabled, allow) in enumerate([(True, False), (False, True), (True, True)], 2):
                tools = ["color"] if enabled else []
                (home / "settings.json").write_text(json.dumps({"defaultTools": tools}))
                self.server.calls = []
                self.server.tools = []
                # The server socket, key and actual decision are tested separately in Rust.
                source = self.source.replace("  const json = JSON.stringify(input);", """
                  if (tool !== "color" || input.shade !== "blue" || directory !== workspace) fail();
                  writeFileSync("decision",tool);
                  if (!ALLOW) throw Error("Host tool denied");
                  return run(input);
                """.replace("ALLOW", json.dumps(allow)), 1)
                setup["history"] = hashlib.sha256(history.read_bytes()).hexdigest()
                code, frames = self.drive(home, source, setup, dict(type="start", text="color",
                    turn=f"t{i}", generation=i, attempt=str(i)))
                self.assertEqual(code, 0)
                self.assertEqual(frames[-1]["reason"], "stop")
                self.assertEqual(self.server.tools, [tools, tools])
                marker = home / "project/decision"
                self.assertEqual(marker.exists(), enabled)
                marker.unlink(missing_ok=True)
                calls = home / "project/calls"
                self.assertEqual(calls.read_text() if calls.exists() else "", "blue" if enabled and allow else "")

    def test_only_installed_host_package(self):
        with tempfile.TemporaryDirectory(dir=ROOT / "build") as directory:
            home = Path(directory)
            package = home / "fixture"
            package.mkdir()
            (package / "package.json").write_text(json.dumps({
                "name": "pi-atlas-fixture", "version": "0.0.1", "pi": {"extensions": ["./fixture.ts"],
                 "prompts": ["./fixture.md", "./outside.md"], "skills": ["./bird"]}
            }))
            (package / "fixture.md").write_text("Print $1 once")
            (package / "bird").mkdir()
            (package / "bird/SKILL.md").write_text("---\nname: bird\ndescription: Test bird\n---\nUse blue")
            (home / "private.md").write_text("host only")
            (package / "outside.md").symlink_to(home / "private.md")
            (package / "fixture.ts").write_text("""
                import fs from "node:fs";
                export default function(pi) {
                    pi.on("session_start", () => fs.writeFileSync("package-active", "yes"));
                }
            """)
            code = self.run_bridge(home, self.server.server_port, "session_start", "",
                                   self.source, package=package)
            self.assertEqual(code, 0)
            marker = home / "project/package-active"
            self.assertTrue(marker.exists())
            marker.unlink()
            settings = home / "settings.json"
            original = json.loads(settings.read_text())
            history, = (home / "history").glob("*.jsonl")
            setup = dict(model="fixture/one", effort="medium", cwd=str(home / "project"),
                         directory=str(home / "history"), history=hashlib.sha256(history.read_bytes()).hexdigest(),
                         id=json.loads(history.read_text().splitlines()[0])["id"], workspace=str(home / "workspace"))
            probe = dict(setup, probe=True)
            code, frames = self.drive(home, self.source, probe, None)
            self.assertEqual(code, 0)
            offers = {r["kind"]: r for r in frames[0]["resources"]}
            self.assertEqual({k: r["name"] for k, r in offers.items()},
                             {"template": "fixture", "skill": "bird"})
            self.assertEqual(len(frames[0]["resources"]), 2)
            self.assertNotIn(str(home), json.dumps(frames))
            self.assertFalse(marker.exists())
            settings.write_text(json.dumps(dict(original, packages=[dict(source=str(package), prompts=[])])))
            _, frames = self.drive(home, self.source, probe, None)
            self.assertEqual(frames[0]["resources"], [offers["skill"]])
            settings.write_text(json.dumps(dict(original, packages=[])))
            for entry in offers.values():
                _, frames = self.drive(home, self.source, dict(setup, resource=entry), None)
                self.assertEqual(frames, [{"type": "missing"}])
            start = dict(type="start", text="hello", turn="two", generation=2, attempt="b")
            code, _ = self.drive(home, self.source, setup, start)
            self.assertEqual(code, 0)
            self.assertFalse(marker.exists())

    def test_live_queues_use_host_order_and_prove_each_attempt(self):
        self.server.text_only = True
        actions = ["follow_up", "steer", "steer", "follow_up"]
        for mode, cancel, calls in [("one-at-a-time", False, 5), ("all", False, 3),
                                     ("one-at-a-time", True, 0)]:
            with self.subTest(mode=mode, cancel=cancel), tempfile.TemporaryDirectory(dir=ROOT / "build") as tmp:
                self.server.calls.clear()
                home = Path(tmp)
                queue = [(action, f"live{n}") for n, action in enumerate(actions)]
                if cancel:
                    queue.append(("abort", "cancel"))
                code = self.run_bridge(home, self.server.server_port, "session_start",
                    "await new Promise(r => setTimeout(r, 350));", self.source,
                    queue=queue, mode=mode)
                self.assertEqual(code, 0)
                self.assertEqual(len(self.server.calls), calls)
                final = self.frames[-1]
                self.assertEqual(final["reason"], "aborted" if cancel else "stop")
                removed = [(r["mode"], r["attempt"]) for r in final.get("removed", [])]
                self.assertCountEqual(removed, queue[:4] if cancel else [])
                consumed = [(r["mode"], r["attempt"]) for r in self.frames if r["type"] == "consumed"]
                self.assertEqual(consumed, [] if cancel else [queue[n] for n in (1, 2, 0, 3)])
                history, = (home / "history").glob("*.jsonl")
                self.assertEqual(final["hash"], hashlib.sha256(history.read_bytes()).hexdigest())
                messages = [json.loads(line).get("message", {}) for line in history.read_text().splitlines()]
                users = [m for m in messages if m.get("role") == "user"]
                self.assertEqual([(m["yiwo"]["type"], m["yiwo"]["attempt"]) for m in users[1:]], consumed)
                self.assertEqual([m["content"][0]["text"] for m in users[1:]], [a for _, a in consumed])

    def test_bug_summary_sends_only_branch_text_and_keeps_the_original_seal(self):
        with tempfile.TemporaryDirectory(dir=ROOT / "build") as tmp:
            home = Path(tmp)
            self.assertEqual(self.run_bridge(home, self.server.server_port, "session_start", "", self.source), 0)
            history, = (home / "history").glob("*.jsonl")
            initial = history.read_bytes()
            setup = dict(model="fixture/one", effort="medium", cwd=str(home / "project"),
                         directory=str(home / "history"), history=hashlib.sha256(initial).hexdigest(),
                         id=json.loads(initial.splitlines()[0])["id"], report=True)
            calls = len(self.server.calls)
            code, frames = self.drive(home, self.source, setup,
                dict(type="report", hint="CHECK80", turn="report", generation=2))
            self.assertEqual(code, 0)
            self.assertEqual(frames[-1]["reason"], "reported")
            self.assertEqual([f["text"] for f in frames if f["type"] == "text"], ["done"])
            self.assertEqual(history.read_bytes(), initial)
            self.assertEqual(frames[-1]["hash"], setup["history"])
            self.assertEqual(len(self.server.calls), calls+1)
            self.assertEqual(self.server.tools[-1], [])
            messages = json.dumps(self.server.last_messages)
            for visible in ("hello", "done", "CHECK80"):
                self.assertIn(visible, messages)
            for hidden in ("example.txt", str(home), "yiwo"):
                self.assertNotIn(hidden, messages)

    def test_export_is_a_new_text_only_copy_of_the_verified_branch(self):
        with tempfile.TemporaryDirectory(dir=ROOT / "build") as tmp:
            home = Path(tmp)
            self.assertEqual(self.run_bridge(home, self.server.server_port, "session_start", "", self.source), 0)
            history, = (home / "history").glob("*.jsonl")
            source = history.read_bytes()
            native = json.loads(source.splitlines()[0])["id"]
            digest = hashlib.sha256(source).hexdigest()
            setup = dict(model="fixture/one", effort="medium", cwd=str(home / "project"),
                         directory=str(home / "history"), history=digest, id=native)
            calls = list(self.server.calls)
            for kind in ["jsonl", "html"]:
                folder = home / kind
                folder.mkdir()
                request = dict(setup, exportFormat=kind, output=str(folder))
                code, _ = self.drive(home, self.source, dict(request, history="0"*64), None)
                self.assertNotEqual(code, 0)
                self.assertEqual(list(folder.iterdir()), [])
                code, frames = self.drive(home, self.source, request, None)
                self.assertEqual(code, 0)
                self.assertEqual(frames, [dict(type="exported", format=kind, history=digest)])
                content = (folder / ("conversation." + kind)).read_text()
                if kind == "jsonl":
                    header, *entries = [json.loads(line) for line in content.splitlines()]
                else:
                    self.assertIn("default-src 'none'", content.split("</head>")[0])
                    encoded = content.split('id="session-data" type="application/json">')[1].split("<")[0]
                    data = json.loads(base64.b64decode(encoded, validate=True))
                    header, entries = data["header"], data["entries"]
                    self.assertNotIn(str(home), json.dumps(data))
                self.assertNotEqual(header["id"], native)
                text = json.dumps([header, entries])
                for token in [str(home), native, "yiwo", "example.txt", "toolCall", "toolResult", "session_start"]:
                    self.assertNotIn(token, text)
                visible = [e["message"] for e in entries if e["type"] == "message"]
                self.assertEqual([m["role"] for m in visible], ["user", "assistant"])
                self.assertEqual([m["content"] for m in visible],
                    [[{"type": "text", "text": value}] for value in ["hello", "done"]])
                self.assertEqual(history.read_bytes(), source)
            self.assertEqual(calls, self.server.calls)

    def test_excluded_shell_output_cannot_create_an_empty_branch_summary(self):
        with tempfile.TemporaryDirectory(dir=ROOT / "build") as tmp:
            home = Path(tmp)
            self.assertEqual(self.run_bridge(home, self.server.server_port, "session_start", "", self.source), 0)
            history, = (home / "history").glob("*.jsonl")
            initial = history.read_bytes()
            position = len(initial.splitlines()) - 1
            setup = dict(model="fixture/one", effort="medium", cwd=str(home / "project"),
                         directory=str(home / "history"), history=hashlib.sha256(initial).hexdigest(),
                         id=json.loads(initial.splitlines()[0])["id"])
            calls = list(self.server.calls)
            source = self.source.replace("  signal?.throwIfAborted();", "return {data:'LOCAL',exitCode:0};", 1)
            code, frames = self.drive(home, source, dict(setup, shell=True, workspace=str(home / "workspace")),
                dict(type="shell", command="printf LOCAL", turn="shell", generation=2))
            self.assertEqual(code, 0)
            self.assertEqual(frames[-1]["reason"], "shell")
            setup["history"] = frames[-1]["hash"]
            _, catalog = self.drive(home, self.source, dict(setup, probe=True), None)
            self.assertFalse(catalog[0]["tree"]["nodes"][position - 1].get("canSummarize"))
            navigate = dict(position=position, summarize=True)
            _, frames = self.drive(home, self.source, dict(setup, navigate=navigate), None)
            self.assertEqual(frames, [{"type": "missing"}])
            self.assertEqual(hashlib.sha256(history.read_bytes()).hexdigest(), setup["history"])
            navigate["summarize"] = False
            code, frames = self.drive(home, self.source, dict(setup, navigate=navigate),
                dict(type="navigate", navigate=navigate, generation=3, turn="plain"))
            self.assertEqual(code, 0)
            self.assertEqual(frames[-1]["reason"], "navigated")
            self.assertEqual(calls, self.server.calls)

    def test_direct_bash_uses_only_the_authorized_workspace_and_no_model(self):
        with tempfile.TemporaryDirectory(dir=ROOT / "build") as tmp:
            home = Path(tmp)
            self.assertEqual(self.run_bridge(home, self.server.server_port, "session_start", "", self.source), 0)
            history, = (home / "history").glob("*.jsonl")
            calls = list(self.server.calls)
            (home / "project/changed").unlink()
            # The first denial leaves a sealed setup-only file. Reopening it
            # must not append SDK defaults before dispatch authorization.
            history.unlink()
            for generation, outcome in enumerate(["deny", "deny", "ok", "deny", "cancel"], 1):
                before = history.read_bytes() if generation > 1 else None
                command = "printf LOCAL63"
                setup = dict(model="fixture/one", effort="medium", cwd=str(home/"project"),
                             workspace=str(home/"workspace"), directory=str(home/"history"),
                             history=hashlib.sha256(before).hexdigest() if before else None,
                             id="0123456789abcdef0123456789abcdef", shell=True)
                start = dict(type="shell", command=command, generation=generation, turn="test")
                operation = """
                    if (directory !== workspace || name !== 'bash' || args.command !== 'printf LOCAL63') fail();
                    if (MODE === 'deny') return {isError:true};
                    if (MODE === 'cancel') throw Error('Workspace closed first');
                    return {data:'LOCAL63',exitCode:0};
                """.replace("MODE",json.dumps(outcome))
                source = self.source.replace("  signal?.throwIfAborted();",operation,1)
                code, frames = self.drive(home, source, setup, start, cancel=outcome=="cancel")
                self.assertEqual(code, 0)
                history, = (home / "history").glob("*.jsonl")
                self.assertEqual([f["type"] for f in frames], ["shell_started","end"])
                self.assertEqual(frames[-1]["hash"],hashlib.sha256(history.read_bytes()).hexdigest())
                self.assertEqual(frames[-1]["reason"],dict(ok="shell",deny="error",cancel="aborted")[outcome])
                if outcome=="deny":
                    if before:
                        self.assertEqual(history.read_bytes(),before)
                    else:
                        self.assertNotIn(b"bashExecution",history.read_bytes())
                else:
                    leaf=json.loads(history.read_bytes().splitlines()[-1])["message"]
                    self.assertEqual((leaf["role"],leaf["command"]),("bashExecution",command))
                    self.assertTrue(leaf["excludeFromContext"])
                    self.assertEqual(leaf["cancelled"],outcome=="cancel")
                    if outcome=="ok":
                        self.assertEqual(leaf["output"],"LOCAL63")
                self.assertFalse((home / "project/changed").exists())
                self.assertEqual(calls,self.server.calls)

    def test_host_defaults_are_read_without_replaying_or_changing_settings(self):
        with tempfile.TemporaryDirectory(dir=ROOT / "build") as directory:
            home=Path(directory)
            self.assertEqual(self.run_bridge(home,self.server.server_port,"session_start","",self.source),0)
            calls=list(self.server.calls)
            path=home/"settings.json"
            settings=json.loads(path.read_text())
            for active,mode in [(True,"all"),(False,"one-at-a-time")]:
                settings.update(retry={"enabled":active},compaction={"enabled":not active},
                                steeringMode=mode,followUpMode=mode)
                original=json.dumps(settings)
                path.write_text(original)
                code,frames=self.drive(home,self.source,dict(probe=True,model="fixture/one",effort="medium"),None)
                self.assertEqual(code,0)
                self.assertEqual(frames[0].get("defaults"),dict(retry=active,autoCompact=not active,
                                                            steer=mode,followUp=mode))
                self.assertEqual(path.read_text(),original)
            self.assertEqual(calls,self.server.calls)

    def test_host_retry(self):
        self.server.overloaded = True
        for enabled in [False, True]:
            with self.subTest(enabled=enabled), tempfile.TemporaryDirectory(dir=ROOT / "build") as directory:
                home = Path(directory)
                self.server.calls = []
                code = self.run_bridge(home, self.server.server_port, "session_start", "",
                                       self.source, retry=enabled)
                self.assertEqual(code, 0)
                self.assertEqual(self.server.calls, ["one"] * (1 + enabled))
                history, = (home / "history").glob("*.jsonl")
                entries = [json.loads(line) for line in history.read_text().splitlines()]
                self.assertEqual(sum(e.get("message", {}).get("role") == "user" for e in entries), 1)
                self.assertEqual(self.frames[-1]["reason"], "stop" if enabled else "limited")

    def test_retry_restores_compaction_policy(self):
        self.server.overloaded = 1
        with tempfile.TemporaryDirectory(dir=ROOT / "build") as directory:
            home = Path(directory)
            code = self.run_bridge(home, self.server.server_port, "session_start", "",
                                   self.source, retry=True, auto=True)
            self.assertEqual(code, 0)
            self.assertEqual([f["attempt"] for f in self.frames if f["type"] == "retry"], [1, 0])
            history, = (home / "history").glob("*.jsonl")
            entries = [json.loads(line) for line in history.read_text().splitlines()]
            self.assertEqual(sum(e.get("message", {}).get("role") == "user" for e in entries), 1)
            self.assertEqual(sum(e["type"] == "compaction" for e in entries), 1)
            self.assertEqual(self.server.calls, ["one"] * 3)
            result = self.frames[-1]
            self.assertEqual(result["reason"], "stop")
            self.assertEqual(result["hash"], hashlib.sha256(history.read_bytes()).hexdigest())
            usage = [e.get("message", e).get("usage") for e in entries]
            for key in ("input", "output"):
                self.assertEqual(result[key + "s"], sum(u[key] for u in usage if u))

    def test_retry_cancel_and_limit(self):
        self.server.overloaded = 3
        for cancel in (True, False):
            with self.subTest(cancel=cancel), tempfile.TemporaryDirectory(dir=ROOT / "build") as directory:
                home = Path(directory)
                self.server.calls = []
                code = self.run_bridge(home, self.server.server_port, "session_start", "",
                                       self.source, retry=True, cancel=cancel, limit=2)
                self.assertEqual(code, 0)
                self.assertEqual(len(self.server.calls), 1 if cancel else 3)
                self.assertEqual([f["attempt"] for f in self.frames if f["type"] == "retry"],
                                 [1, 0] if cancel else [1, 2, 0])
                self.assertEqual(self.frames[-1]["reason"], "aborted" if cancel else "limited")
                history, = (home / "history").glob("*.jsonl")
                self.assertEqual(self.frames[-1]["hash"], hashlib.sha256(history.read_bytes()).hexdigest())
                self.assertNotIn("Rate limit", json.dumps(self.frames))

    def test_context_overflow_requires_user_recovery_without_replay(self):
        self.server.overflow = True
        with tempfile.TemporaryDirectory(dir=ROOT / "build") as directory:
            home = Path(directory)
            code = self.run_bridge(home, self.server.server_port, "session_start", "",
                                   self.source, retry=True, auto=True)
            self.assertEqual(code, 0)
            self.assertEqual(self.server.calls, ["one"])
            self.assertEqual(self.frames[-1]["reason"], "overflow")
            self.assertNotIn("PRIVATE", json.dumps(self.frames))
            history, = (home / "history").glob("*.jsonl")
            self.assertEqual(self.frames[-1]["hash"], hashlib.sha256(history.read_bytes()).hexdigest())

    def test_host_compaction_threshold(self):
        self.server.text_only = True
        for enabled in [False, True]:
            with self.subTest(enabled=enabled), tempfile.TemporaryDirectory(dir=ROOT / "build") as directory:
                home = Path(directory)
                self.server.calls = []
                code = self.run_bridge(home, self.server.server_port, "session_start", "",
                                       self.source, auto=enabled)
                self.assertEqual(code, 0)
                history, = (home / "history").glob("*.jsonl")
                entries = [json.loads(line) for line in history.read_text().splitlines()]
                self.assertEqual(sum(e["type"] == "compaction" for e in entries), int(enabled))
                self.assertEqual([f["type"] for f in self.frames].count("compressing"), int(enabled))
                self.assertEqual(self.frames[-1]["reason"], "stop")
                self.assertEqual(self.server.calls, ["one"] * (1 + enabled))

    def run_bridge(self, home, port, event, action, source, model="fixture/one", effort="medium",
                   auto=None, answer=None, retry=False, cancel=False, limit=1, package=None, queue=(), mode=None):
        # Link only SDK code. All account settings and both models are synthetic.
        (home / "install").symlink_to(INSTALL, target_is_directory=True)
        for subdir in ["workspace", "history", "extensions", "project"]:
            (home / subdir).mkdir()
        settings = dict(defaultProvider="fixture", defaultModel="one", defaultThinkingLevel="medium",
                        retry=dict(enabled=retry, maxRetries=limit, baseDelayMs=1000 if cancel else 20),
                        compaction={"keepRecentTokens": 1})
        if mode:
            settings.update(steeringMode=mode, followUpMode=mode)
        if package:
            settings["packages"] = [str(package)]
            project = home / "project/.pi"
            project.mkdir()
            (project / "settings.json").write_text(json.dumps({"packages": [str(package)]}))
        if auto is not None:
            settings["compaction"].update(enabled=auto, reserveTokens=31998)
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
        setup = dict(model=model, effort=effort, workspace=str(home / "workspace"), cwd=str(home / "project"),
                     id="0123456789abcdef0123456789abcdef", directory=str(home / "history"))
        start = dict(type="start", text="hello", turn="turn", generation=1, attempt="a")
        code, self.frames = self.drive(home, source, setup, start, answer, cancel, queue)
        self.assertTrue((home / "project/changed").exists())
        return code

    def drive(self, home, source, setup, start, answer=None, cancel=False, queue=()):
        if not setup.get("probe") and "service" not in setup:
            identity = ["fixture", "openai-completions", f"http://127.0.0.1:{self.server.server_port}/v1"]
            raw = json.dumps(identity, separators=(",", ":")).encode()
            setup = dict(setup, service=2 + int(hashlib.sha256(raw).hexdigest()[:13], 16))
        env = dict(HOME=str(home), PI_CODING_AGENT_DIR=str(home), TMPDIR=str(home),
                   PATH=str(NODE.parent), PI_OFFLINE="1", PI_SKIP_SETUP="1", PI_SKIP_VERSION_CHECK="1")
        with subprocess.Popen([NODE, "--input-type=module", "--eval", source],
                              cwd=home / "project", env=env, stdin=subprocess.PIPE,
                              stdout=subprocess.PIPE, stderr=subprocess.DEVNULL, text=True) as pi:
            # The live driver holds stdin open until the native process has exited.
            timer = threading.Timer(15, pi.kill)
            timer.start()
            try:
                for frame in ([setup, start] if start else [setup]):
                    pi.stdin.write(json.dumps(frame) + "\n")
                pi.stdin.flush()
                first = pi.stdout.readline()
                if not first and not start:
                    return pi.wait(), []
                ready = json.loads(first)
                if not start:
                    return pi.wait(), [ready]
                self.assertEqual((ready["model"], ready["effort"]), (setup["model"], setup["effort"]))
                frames = []
                for line in pi.stdout:
                    frame = json.loads(line)
                    frames.append(frame)
                    if queue and frame["type"] == "started":
                        for op, label in queue:
                            pi.stdin.write(json.dumps(dict(type=op, turn=start["turn"],
                                generation=start["generation"], text=label, attempt=label)) + "\n")
                        pi.stdin.flush()
                    if cancel and ((frame["type"] in ("navigating","shell_started") and cancel != "retry") or
                                   (frame["type"] == "retry" and frame["attempt"] == 1)):
                        pi.stdin.write(json.dumps(dict(type="abort", turn=start["turn"],
                                                       generation=start["generation"])) + "\n")
                        pi.stdin.flush()
                    if frame["type"] == "extension" and answer is not None:
                        response = dict(type="extension_ui_response", id=frame["request"]["id"], confirmed=answer)
                        reply = dict(type="answer", key=1, response=response, turn=start["turn"],
                                     generation=start["generation"])
                        pi.stdin.write(json.dumps(reply) + "\n")
                        pi.stdin.flush()
                return pi.wait(), frames
            finally:
                timer.cancel()
                if pi.poll() is None:
                    pi.kill()


if __name__ == "__main__":
    NODE = Path(sys.argv.pop(1)).resolve(strict=True)
    INSTALL = Path(sys.argv.pop(1)).resolve(strict=True)
    unittest.main()
