"""Disposable text peer for archive restoration tests."""

import json
from pathlib import Path
import sys
import time


root = Path(sys.argv[1])
native = "test-native-id"


def emit(**fields):
    print(json.dumps(dict(jsonrpc="2.0", **fields)), flush=True)


def record(event):
    with (root / "received").open("a") as out:
        print(event, file=out)


def update(user, text):
    role = "user" if user else "agent"
    message = dict(sessionUpdate=role + "_message_chunk", content=dict(type="text", text=text))
    emit(method="session/update", params=dict(sessionId=native, update=message))


for line in sys.stdin:
    request = json.loads(line)
    method = request["method"]
    params = request["params"]
    record(method)
    result = dict(models=dict(currentModelId="local/model"))
    if method == "initialize":
        result = dict(protocolVersion=1, agentCapabilities=dict(loadSession=not (root / "disabled").exists()),
                      agentInfo=dict(name="fixture", version="1"))
    elif method == "session/new":
        result["sessionId"] = native
    elif method == "session/prompt":
        assert params["sessionId"] == native
        record(params["prompt"][0]["text"])
        while (root / "hold-prompt").exists():
            time.sleep(.02)
        if params["prompt"][0]["text"] == "large":
            for _ in range(16):
                update(False, "a" * 4096)
        else:
            update(False, "reply")
        result = dict(stopReason="end_turn")
    elif method == "session/load":
        assert params == dict(cwd=str(root / "allowed/repo"), sessionId=native, mcpServers=[])
        while (root / "pause").exists():
            time.sleep(.02)
        update(True, "first")
        if not (root / "partial").exists():
            update(False, "different" if (root / "changed").exists() else "reply")
        if (root / "duplicate").exists():
            update(True, "first")
            update(False, "reply")
    else:
        raise ValueError("unexpected method")
    idle_update = (root / "idle-update").exists()
    if idle_update:
        emit(id=request["id"], result=result)
    if method == "session/prompt" and (root / "new-selection").is_file():
        choice = (root / "new-selection").read_text()
        option = dict(id="engine", category="model", currentValue=choice)
        other = dict(id="mode", currentValue="plan")
        message = dict(sessionUpdate="config_option_update", configOptions=[other, option])
        emit(method="session/update", params=dict(sessionId=native, update=message))
        record("selection-update")
    if not idle_update:
        emit(id=request["id"], result=result)
