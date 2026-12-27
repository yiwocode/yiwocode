"""Synthetic RPi 0.1.11 text RPC peer for disposable service tests only."""

import json
from pathlib import Path
import sys
import time


SESSION = "12345678-1234-7654-8765-123456789012"
ASSISTANT = dict(role="assistant", provider="local", model="sample")


def emit(kind, **fields):
    print(json.dumps(dict(type=kind, **fields)), flush=True)


def reply(request, **data):
    emit("response", id=request["id"], command=request["type"], success=True, data=data)


def record(event):
    with (root / "received").open("a") as out:
        print(event, file=out)


def gate(name):
    marker = root / name
    if not marker.exists():
        return
    record(name)
    deadline = time.monotonic() + 10
    while marker.exists():
        if time.monotonic() >= deadline:
            raise TimeoutError(name)
        time.sleep(.01)


def state(request, path=None, count=0):
    model = dict(provider="local", id="sample", input=["text", "image"])
    if (root / "changed-model").exists() or (path and (root / "changed-after-probe").exists()):
        model["id"] = "other"
    reply(request, model=model, thinkingLevel="low", sessionId=SESSION, messageCount=count,
          sessionFile=str(path) if path else None, isStreaming=False, isCompacting=False,
          pendingMessageCount=0)


def persist(path, messages, prompt, answer):
    added = [dict(role="user", content=prompt), answer]
    with path.open("a") as out:
        if not messages:
            print(json.dumps(dict(type="session", version=3, id=SESSION, cwd=str(Path.cwd()))), file=out)
            added.insert(0, dict(role="system", content="", sections=dict(
                preamble="Respond to the user in plain text. Tools and workspace access are disabled.")))
        for item in added:
            print(json.dumps(dict(type="message", message=item)), file=out)
    messages.extend(added)


def serve(args):
    if args == ["--version"]:
        if (root / "no-version").exists():
            sys.exit("Version unavailable")
        print("0.1.11")
        return
    assert args[:3] == ["--offline", "--mode", "rpc"]
    assert {"--no-tools", "--no-extensions", "--no-mcp", "--no-context-files"} <= set(args)
    if "--no-session" in args:
        record("probe")
        if (root / "missing-model").exists():
            sys.exit("No models available. Use /login to log into a provider via OAuth or API key. See:")
        state(json.loads(sys.stdin.readline()))
        return

    expected = root / "expected-workspace"
    assert Path.cwd() == root / "allowed" / (expected.read_text() if expected.exists() else "repo")
    assert args[args.index("--model") + 1] == "local/sample"
    assert args[args.index("--thinking") + 1] == "low"
    index = args.index("--session-dir") + 1
    directory = Path(args[index])
    data = Path.home().resolve() / "private data"
    if directory.name == "history":
        assert directory.parent.name == SESSION
        assert directory.resolve().parents[2] == data / "rpi-history"
    else:
        assert directory.resolve().parent == data
    assert directory.stat().st_mode & 0o077 == 0
    path = directory / f"fixture_{SESSION}.jsonl"
    messages = []
    if "--session" in args:
        assert args[index + 1:] == ["--session", str(path)]
        messages = [row["message"] for row in map(json.loads, path.read_text().splitlines()[1:])
                    if row["type"] == "message"]
        record("resume")
    elif "--session-id" in args:
        assert args[index + 1:] == ["--session-id", SESSION] and not path.exists()
        record("empty")
    else:
        assert not args[index + 1:] and not path.exists()
        record("open")

    for line in sys.stdin:
        request = json.loads(line)
        kind = request["type"]
        if kind == "get_state":
            state(request, path, len(messages))
        elif kind == "get_messages":
            gate("hold-history")
            reply(request, messages=messages)
        elif kind == "prompt":
            record("prompt " + request["message"])
            reply(request, disposition="started")
            emit("agent_start")
            emit("turn_start")
            emit("message_start", message=ASSISTANT)
            emit("message_update", assistantMessageEvent=dict(type="thinking_delta", delta="hidden"))
            emit("message_update", assistantMessageEvent=dict(type="text_delta", delta="reply"))
            aborted = request["message"] == "stream"
            if aborted:
                abort = json.loads(sys.stdin.readline())
                assert abort["type"] == "abort"
                record("abort")
            reason = "error" if request["message"] == "native-error" else "stop"
            message = dict(ASSISTANT, stopReason="aborted" if aborted else reason,
                           content=[dict(type="text", text="reply")])
            persist(path, messages, request["message"], message)
            emit("message_end", message=message)
            emit("turn_end", message=message, toolResults=[])
            emit("agent_end", messages=[message], willRetry=False)
            emit("agent_settled", aborted=aborted)
            if aborted:
                gate("hold-ack")
                reply(abort)
        else:
            raise AssertionError(kind)


if __name__ == "__main__":
    root = Path(sys.argv[1])
    serve(sys.argv[2:])
