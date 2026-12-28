"""Synthetic print-mode receiver for isolated handoff tests. Never runs a tool."""

import json
from pathlib import Path
import sys
import time


def unsupported_question(root, emit, event, message):
    question = dict(questions=[dict(question="PRIVATE-FIXTURE", isSecret=True)])
    block = dict(type="tool_use", id="call", name="AskUserQuestion", input={})
    event("message_start", message=dict(message, content=[]))
    event("content_block_start", index=0, content_block=block)
    event("content_block_delta", index=0, delta=dict(type="input_json_delta", partial_json=json.dumps(question)))
    emit("assistant", message=dict(message, content=[dict(block, input=question)]))
    event("content_block_stop", index=0)
    event("message_delta", delta=dict(stop_reason="tool_use"))
    event("message_stop")
    emit("control_request", request_id="ticket", request=dict(subtype="can_use_tool", tool_name=block["name"],
                                                             input=question, tool_use_id=block["id"]))
    if sys.stdin.readline():
        (root / "unexpected-answer").touch()


def serve(root, args):
    if args == ["--version"]:
        print("2.1.353 (Claude Code)")
        return
    if args == ["auth", "status", "--json"]:
        print(json.dumps(dict(loggedIn=True, authMethod="api_key", apiProvider="firstParty",
                              apiKeySource="ANTHROPIC_API_KEY")))
        return
    model = args[args.index("--model") + 1]
    # A discovery or resumed session verifies control responses before
    # accepting input. No inspection may append a transfer receipt.
    if "--system-prompt" not in args:
        for line in sys.stdin:
            request = json.loads(line)
            if request["type"] != "control_request":
                assert "--resume" in args
                break
            operation = request["request"]["subtype"]
            if operation == "initialize" and (root / "invalidate").exists():
                import uuid
                case = (root / "invalidate").read_text()
                assert "--no-session-persistence" in args
                sid = args[args.index("--session-id") + 1]
                if case == "wrong":
                    sid = str(uuid.uuid4())
                for _ in range(2 if case == "repeat" else 1):
                    print(json.dumps(dict(type="system", subtype="ui_invalidate",
                                          session_id=sid, uuid=str(uuid.uuid4()))), flush=True)
            data = {
                "initialize": dict(current_permission_mode="default", agents=[], commands=[],
                                   available_output_styles=["default"], output_style="default",
                                   models=[dict(value=model, resolvedModel=model)]),
                "get_settings": dict(applied=dict(model=model, effort="medium"), sources=[]),
                "mcp_status": dict(mcpServers=[]),
                "set_has_subscribers": {},
            }[operation]
            response = dict(subtype="success", request_id=request["request_id"], response=data)
            print(json.dumps(dict(type="control_response", response=response)), flush=True)
        else:
            return
    else:
        request = json.loads(sys.stdin.readline())
    resume = "--resume" in args
    session = args[args.index("--resume" if resume else "--session-id") + 1]
    content = request["message"]["content"]
    with (root / "transfers").open("a") as log:
        print(content, file=log)
    if (root / "lose").exists():
        return
    deadline = time.monotonic() + 6
    while (root / "delay").exists():
        if time.monotonic() >= deadline:
            raise TimeoutError("held response")
        time.sleep(.01)

    def emit(kind, **fields):
        print(json.dumps(dict(type=kind, session_id=session, **fields)), flush=True)

    def event(kind, **fields):
        emit("stream_event", parent_tool_use_id=None, event=dict(type=kind, **fields))

    case = (root / "fault").read_text() if (root / "fault").exists() else "normal"
    declared = args[args.index("--tools") + 1]
    tools = declared.split(",") if declared else []
    if resume:
        if sorted(tools) not in (["AskUserQuestion", "Edit", "Read", "Write"],
                                  ["AskUserQuestion", "Bash", "Edit", "Read", "Write"]) or "--system-prompt" in args:
            return
        case = "resume"
    elif tools or "--system-prompt" not in args:
        return
    answer = {"echo": content, "pretty": json.dumps(json.loads(content), indent=2) if case == "pretty" else "", "blank": " ",
              "normal": "New context ready."}.get(case, "RECEIVED")
    emit("system", subtype="init", claude_code_version="2.1.353", model=model, cwd=str(Path.cwd()),
         apiKeySource="ANTHROPIC_API_KEY", permissionMode="default", tools=["Write"] if case == "tools" else tools, mcp_servers=[])
    message = dict(id="msg", role="assistant", model=model)
    if resume and content == "unsupported":
        return unsupported_question(root, emit, event, message)
    event("message_start", message=dict(message, content=[]))
    event("content_block_start", index=0, content_block=dict(type="text", text=""))
    event("content_block_delta", index=0, delta=dict(type="text_delta", text=answer))
    emit("assistant", parent_tool_use_id=None, message=dict(message, content=[dict(type="text", text=answer)]))
    event("content_block_stop", index=0)
    event("message_delta", delta=dict(stop_reason="end_turn"))
    event("message_stop")
    emit("result", subtype="success", is_error=False, terminal_reason="completed", stop_reason="end_turn",
         result=answer, permission_denials=[], modelUsage={model: dict(canonicalModel=model, provider="firstParty")})
    if case == "exit":
        sys.exit(1)


if __name__ == "__main__":
    serve(Path(sys.argv[1]), sys.argv[2:])
