"""Run only inside the isolated workspace mount with a bounded request on stdin."""
import difflib
import json
import os
import stat
import sys


def report(path, old, new):
    """Report only changed lines. Never pass file context to the model."""
    patch = [f"diff --git a/{path} b/{path}\n"]
    size = len(patch[0].encode())
    for line in difflib.unified_diff(
        (old or "").splitlines(True), new.splitlines(True),
        fromfile="/dev/null" if old is None else "a/" + path,
        tofile="b/" + path, n=0,
    ):
        if not line.endswith("\n"):
            line += "\n\\ No newline at end of file\n"
        size += len(line.encode())
        if size > 8192:
            return
        patch.append(line)
    if len(patch) > 1:
        sys.stdout.buffer.write("".join(patch).encode())


def apply(action):
    path = action["path"]
    parent = os.open(".", os.O_DIRECTORY)
    *ancestors, leaf = path.split("/")
    for component in ancestors:
        current = os.open(component, os.O_DIRECTORY | os.O_NOFOLLOW, dir_fd=parent)
        os.close(parent)
        parent = current
    if "content" in action and action.get("before") is None:
        fd = os.open(leaf, os.O_CREAT | os.O_EXCL | os.O_WRONLY, 0o644, dir_fd=parent)
        with os.fdopen(fd, "wb") as file:
            file.write(action["content"].encode())
        if "before" not in action:
            report(path, None, action["content"])
        return

    flags = os.O_RDWR if "oldText" in action or "before" in action else os.O_RDONLY
    fd = os.open(leaf, flags | os.O_NOFOLLOW | os.O_NONBLOCK, dir_fd=parent)
    info = os.fstat(fd)
    if not stat.S_ISREG(info.st_mode) or info.st_nlink != 1:
        raise ValueError()
    with os.fdopen(fd, "r+b" if flags == os.O_RDWR else "rb") as file:
        data = file.read(524289)
        if len(data) > 524288 or b"\0" in data:
            raise ValueError()
        text = data.decode()
        if "before" in action:
            if text != action["before"]:
                print("File changed. Read it again before proposing another edit.")
                sys.exit(1)
            file.seek(0)
            file.write(action["content"].encode())
            file.truncate()
            return
        if "oldText" not in action:
            sys.stdout.buffer.write(data)
            return
        if text.count(action["oldText"]) != 1:
            print("Expected exactly one matching text range")
            sys.exit(1)
        changed = text.replace(action["oldText"], action["newText"]).encode()
        file.seek(0)
        file.write(changed)
        file.truncate()
    report(path, text, changed.decode())


try:
    apply(json.load(sys.stdin))
except (ValueError, OSError, KeyError):
    print("File operation failed. Check the workspace before retrying.")
    sys.exit(1)
