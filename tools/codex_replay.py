"""Synthetic stdio peer for local service tests. Never runs a requested command."""

import json
from pathlib import Path
import sys
import time


def emit(**frame):
    print(json.dumps(frame), flush=True)


def record(event):
    with (root / "received").open("a") as out:
        print(event, file=out)


def gate(name):
    deadline = time.monotonic() + 10
    while (root / name).exists():
        if time.monotonic() >= deadline:
            raise TimeoutError(name)
        time.sleep(.01)


def ask(target, item, cwd):
    emit(method="item/started", params=dict(target, startedAtMs=1, item=dict(item, status="inProgress")))
    emit(id=9, method="item/commandExecution/requestApproval", params=dict(
        target, itemId="tool", command="check", cwd=cwd, startedAtMs=1,
        availableDecisions=["accept", "acceptForSession", "decline"]))


def serve():
    version = (root / "version").read_text() if (root / "version").exists() else "0.179.0"
    if sys.argv[2:] == ["--version"]:
        print("codex-cli " + version)
        return
    assert sys.argv[2:4] == ["app-server", "--stdio"]
    expected = root / "expected-workspace"
    cwd = str((root / "allowed" / (expected.read_text() if expected.exists() else "repo")).resolve())
    sandbox = dict(type="workspaceWrite", writableRoots=[], networkAccess=False,
                   excludeSlashTmp=True, excludeTmpdirEnvVar=True)
    for line in sys.stdin:
        frame = json.loads(line)
        method = frame.get("method")
        params = frame.get("params")
        if method == "initialize":
            if (root / "wrong-peer").exists() or ("--disable" in sys.argv and (root / "wrong-live").exists()):
                version = "0.180.0" if version == "0.179.0" else "0.179.0"
            emit(id=frame["id"], result=dict(userAgent="yiwocode/" + version))
        elif method == "initialized":
            continue
        elif method == "account/read":
            login = "unknown" if (root / "unsupported").exists() else "chatgpt"
            emit(id=frame["id"], result=dict(account=dict(type=login), requiresOpenaiAuth=True))
        elif method == "config/read":
            emit(id=frame["id"], result=dict(config={}))
        elif method == "model/list":
            if (root / "unsupported").exists():
                # Account refusal can reach the client before this pending reply.
                time.sleep(.1)
            if (root / "change-after-probe").exists():
                (root / "version").write_text("0.179.0")
            model = dict(id="sample", model="sample", isDefault=True, hidden=False, inputModalities=["text"],
                         defaultReasoningEffort="low", supportedReasoningEfforts=[dict(reasoningEffort="low")])
            if (root / "missing-effort").exists():
                model.update(defaultReasoningEffort="high", supportedReasoningEfforts=[dict(reasoningEffort="high")])
            if (root / "missing-model").exists():
                model.update(id="other", model="other")
            emit(id=frame["id"], result=dict(data=[model]))
            return
        elif method in ("thread/start", "thread/resume"):
            record(method)
            assert params["cwd"] == cwd and params["model"] == "sample" and "input" not in params
            assert params["sandbox"] == "workspace-write" and params["approvalsReviewer"] == "user"
            if method == "thread/resume":
                assert params["threadId"] == "thread"
                gate("hold-resume")
            thread = dict(id="thread", cwd=cwd, status=dict(type="idle"), ephemeral=False,
                          modelProvider="openai", turns=[])
            emit(id=frame["id"], result=dict(thread=thread, cwd=cwd, model="sample", modelProvider="openai",
                 approvalPolicy=params["approvalPolicy"], approvalsReviewer="user", sandbox=sandbox))
        elif method == "thread/name/set":
            assert params == dict(threadId="thread", name="YiwoCode")
            emit(id=frame["id"], result={})
        elif method == "turn/start":
            turn = params["input"][0]["text"]
            record("start " + turn)
            assert params["threadId"] == "thread" and params["cwd"] == cwd
            assert params["sandboxPolicy"] == sandbox and params["effort"] == "low"
            if turn == "/compact":
                turn = "literal"
            started = dict(id=turn, status="inProgress", items=[])
            emit(id=frame["id"], result=dict(turn=started))
            emit(method="turn/started", params=dict(threadId="thread", turn=started))
            target = dict(threadId="thread", turnId=turn)
            if turn == "boundary":
                for item_id in ("comment", "final"):
                    message = dict(id=item_id, type="agentMessage", text="")
                    emit(method="item/started", params=dict(target, startedAtMs=1, item=message))
                    message["text"] = "x" * 32768
                    emit(method="item/agentMessage/delta", params=dict(
                        target, itemId=item_id, delta=message["text"]))
                    emit(method="item/completed", params=dict(target, completedAtMs=2, item=message))
                return
            item = dict(id="tool", type="commandExecution", cwd=cwd, command="check", commandActions=[])
            if turn != "race":
                ask(target, item, cwd)
                if turn in ("native-failed", "native-interrupted"):
                    gate("hold-terminal")
                    emit(method="turn/completed", params=dict(threadId="thread", turn=dict(
                        id=turn, status=turn.split("-")[1], itemsView="notLoaded", items=[])))
        elif method == "turn/interrupt":
            record("interrupt " + params["turnId"])
            assert params == target
            emit(id=frame["id"], result={})
            if turn == "race":
                ask(target, item, cwd)
                emit(method="serverRequest/resolved", params=dict(threadId="thread", requestId=9))
            gate("hold-stop")
            emit(method="turn/completed", params=dict(threadId="thread", turn=dict(
                id=turn, status="interrupted", items=[])))
        else:
            assert frame["id"] == 9
            decision = frame["result"]["decision"]
            record(decision + " " + turn)
            gate("hold-resolution")
            emit(method="serverRequest/resolved", params=dict(threadId="thread", requestId=9))
            result = dict(item, status="completed" if decision == "accept" else "declined")
            emit(method="item/completed", params=dict(target, completedAtMs=2, item=result))
            emit(method="turn/completed", params=dict(threadId="thread", turn=dict(
                id=turn, status="completed", items=[])))


if __name__ == "__main__":
    root = Path(sys.argv[1])
    serve()
