"""Exercise locally built candidate pairs. No publication or production trust."""

import argparse
from contextlib import contextmanager
from dataclasses import replace
import hashlib
import json
import os
from pathlib import Path
import platform
import re
import subprocess
import sys
import tempfile
import time

from tools import bootstrap, install, native_managers as managers, signing, upgrade, verification


def require(condition):
    if not condition:
        raise RuntimeError("Candidate rehearsal invariant failed")


def reject(action):
    try:
        action()
    except ValueError:
        return
    raise RuntimeError("Invalid selection accepted")


def selection():
    def git(*args):
        return managers.run("git", *args).decode("ascii").strip()

    require(Path.cwd() == bootstrap.ROOT and not git("status", "--porcelain"))
    commit = git("rev-parse", "HEAD")
    if os.environ.get("GITHUB_ACTIONS"):
        require(commit == os.environ["GITHUB_SHA"])
    version = json.loads((bootstrap.ROOT / "clients/web/package.json").read_bytes())["version"]
    result = verification.Selection(version, commit, git("rev-parse", "HEAD^{tree}"), bootstrap.host())
    result.names()
    return result


def sign(channel, selected):
    # Only the output of this trusted local build. A computed digest identifies
    # the exercise, never an independent authorization of downloaded artifacts.
    selected.names()
    directory = bootstrap.BUILD / "dist" / selected.target / selected.version / selected.tree
    pin = hashlib.sha256(verification.read(directory / "packages.json", 65536)).hexdigest()
    files = signing.approved(directory, selected, pin)
    print("Candidate", platform.system(), platform.release(), platform.machine(), platform.python_version(),
          selected.commit, selected.tree, selected.version, selected.target, "inventory", pin, flush=True)
    for name, data in files.items():
        print(name, hashlib.sha256(data).hexdigest(), flush=True)
    keys = []
    for name, data in signing.issue(selected, files, keys.append).items():
        (channel / name).write_bytes(data)
    key, = keys
    return key


def controls(home, channel, selected, key):
    path = home / install.DIRECTORY / selected.version
    before = install.inspect(path, selected)
    require(install.manual(home, channel, selected, key) == path)
    foreign = next(target for target in verification.TARGETS if target != selected.target)
    reject(lambda: install.manual(home, channel, replace(selected, target=foreign), key))
    for name in ("manifest.json.sig", selected.names()[0]):
        file = channel / name
        original = file.read_bytes()
        try:
            file.write_bytes(bytes([original[0] ^ 1]) + original[1:])
            reject(lambda: install.manual(home, channel, selected, key))
        finally:
            file.write_bytes(original)
    require(before == install.inspect(path, selected))
    print("Repeat install, foreign selection, signature and archive controls passed", flush=True)


def managed(path, data, key, repeat):
    def status():
        return json.loads(managers.run(path / install.PROGRAMS[0], "server", "status", "--data-dir", data))

    with managers.register(path / install.PROGRAMS[1], data, key) as inspect:
        for _ in range(20):
            time.sleep(0.5)
            if status().get("state") == "ready":
                break
        require(status() == dict(state="ready", initialized=False, transport="http"))
        pid = inspect()
        require(pid > 0)
        repeat()
        require(inspect() == pid and status()["state"] == "ready")
        managers.run(path / install.PROGRAMS[0], "server", "stop", "--data-dir", data)
        for _ in range(20):
            time.sleep(0.5)
            if status() == dict(state="stopped"):
                break
        require(status() == dict(state="stopped"))
    require(status() == dict(state="stopped"))
    print("Managed startup, stable process and removal checked. No interactive login observed.", flush=True)


def browser_counts(transcript):
    # The integration suite and the settings restart run are nested in one unittest.
    output = re.sub(rb"\x1b\[[0-9;]*m", b"", transcript).replace(b"\r", b"\n")
    passed = re.findall(rb"^ *([0-9]+) passed \(", output, re.M)
    skipped = re.findall(rb"^ *([0-9]+) skipped *$", output, re.M)
    if len(passed) == 2:
        return sum(map(int, passed)), sum(map(int, skipped))
    return None


def locations(output):
    """Only report known test module names and bounded source line numbers."""
    matches = re.findall(r'^  File "[^"\r\n]*[/\\](test_(?:cli_auth|scripts|browser|terminal|session_client)'
                         r'\.py)", line ([0-9]{1,5}), in ', output, re.M)
    return list(dict.fromkeys(f"{name}:{line}" for name, line in matches))[:12]


@contextmanager
def client_workspace(isolate):
    if not isolate:
        yield bootstrap.environment(bootstrap.BUILD)
        return
    # Windows can create compatibility junctions under a previous build's
    # profile. Start in an empty tree and keep all link checks enabled.
    bootstrap.reject_links(bootstrap.BUILD)
    with tempfile.TemporaryDirectory(dir=bootstrap.BUILD) as tmp:
        yield bootstrap.environment(Path(tmp))


def clients(server, key, env):
    env.update(YIWO_LOCALE="en", YIWO_THEME="system")
    failures = []
    for suite in ("test_cli_auth", "test_scripts", "test_terminal", "test_browser"):
        args = ["-m", "tools.test_browser"] if suite == "test_browser" else [f"tools/{suite}.py"]
        if suite == "test_browser" and os.name == "nt":
            args.append("--fresh-workspace")
        key.validate()
        result = subprocess.run([sys.executable, "-B", *args, server, "-v"], capture_output=True,
                                env=env, timeout=420)
        # Never upload or print fixture transcripts, HTTP bodies or traceback locals.
        output = result.stderr.decode("utf-8", errors="replace")
        count = re.search(r"^Ran (\d+) tests? ", output, re.M)
        skipped = len(re.findall(r"\.\.\. skipped ", output))
        print(suite, "exit", result.returncode, "unittest cases", count[1] if count else "unknown",
              "unittest skipped", skipped, flush=True)
        if suite == "test_browser":
            counts = browser_counts(result.stdout + b"\n" + result.stderr)
            if not counts or (os.name == "nt" and not counts[1]):
                print("Nested Playwright counts unverified", flush=True)
                failures.append(suite)
            else:
                print("Playwright passed", counts[0], "skipped", counts[1], flush=True)
            if os.name == "nt":
                print("Windows lacks the Unix PTY contention case", flush=True)
        if result.returncode or not count or not int(count[1]):
            failures.append(suite)
            print("Test locations", *locations(output), flush=True)
            for name in re.findall(r"^(?:FAIL|ERROR): (test_[a-z0-9_]+) ", output, re.M):
                print("Failed case", name, flush=True)
    require(not failures)


def exercise(root, selected, mode):
    channel, home = root / "downloads", root / "Test 用户"
    # Inherit only the protected disposable root's current-SID ACL on Windows.
    permissions = 0o777 if os.name == "nt" else 0o700
    channel.mkdir(mode=permissions)
    home.mkdir(mode=permissions)
    data = home / ".yiwocode"
    data.mkdir(mode=permissions)
    if os.name == "nt":
        managers.private_windows(home)
        managers.private_windows(data)
    sentinel = data / "sentinel"
    sentinel.write_bytes(b"retained")
    key = sign(channel, selected)
    path = install.manual(home, channel, selected, key)
    server = path / install.PROGRAMS[1]
    key.validate()
    require(managers.run(server, "--version").decode().strip() == selected.version)

    def repeat():
        controls(home, channel, selected, key)
        require(sentinel.read_bytes() == b"retained")

    if mode == "managed":
        managed(path, data, key, repeat)
    elif mode == "clients" and os.name == "nt":
        from tools import windows_clients
        windows_clients.run(home, selected, key)
    elif mode == "clients":
        with client_workspace(False) as env:
            clients(server, key, env)
    else:
        require(mode == "offline")
        repeat()
        upgrade.probe(home, selected, key)
        print("Opt-out loopback health and shutdown passed", flush=True)
    if os.name == "nt":
        managers.check_windows(data)
        managers.check_windows(sentinel)
        if mode != "clients":
            managers.check_windows(data / "yiwocode.sqlite3")
        print("Current-user data ACL verified", flush=True)
    install.remove(home, selected)
    require(not path.exists() and sentinel.read_bytes() == b"retained")
    print("Removed pair and retained user data", flush=True)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("mode", choices=("offline", "managed", "clients"))
    mode = parser.parse_args().mode
    if mode == "managed":
        managers.hosted()
    chosen = selection()
    verification.require_openssl()
    with tempfile.TemporaryDirectory(dir=bootstrap.BUILD) as tmp:
        root = Path(tmp)
        if os.name == "nt":
            managers.private_windows(root)
        exercise(root, chosen, mode)
    require(selection() == chosen)


if __name__ == "__main__":
    main()
