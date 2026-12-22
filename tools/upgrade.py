"""A fenced upgrade rehearsal for private, disposable, manual release pairs."""

from contextlib import closing, contextmanager
from dataclasses import asdict
import hashlib
import http.client
import json
import os
from pathlib import Path
import shutil
import signal
import stat
import subprocess
import tempfile
import threading

from tools import bootstrap, install, packages, verification


@contextmanager
def exclusive(root):
    install.owned_directory(root)
    path = root / ".upgrade-lock"
    with path.open("xb"):
        pass
    try:
        yield
    finally:
        path.unlink()


@contextmanager
def stopped(data):
    """Keep the original server's own exclusive lock throughout the switch."""
    install.owned_directory(data)
    path = data / "server.lock"
    bootstrap.reject_links(path)
    if not path.is_file() or path.stat().st_nlink != 1:
        raise ValueError("Missing private server lock")
    with path.open("r+b") as handle:
        if os.name == "nt":
            import msvcrt
            msvcrt.locking(handle.fileno(), msvcrt.LK_NBLCK, 1)
        else:
            import fcntl
            fcntl.flock(handle, fcntl.LOCK_EX | fcntl.LOCK_NB)
        yield


def files(data):
    result = {}
    for folder, _, names in os.walk(data, onerror=raise_error):
        base = Path(folder)
        for path in base.iterdir():
            bootstrap.reject_links(path)
            if not path.is_dir() and not stat.S_ISREG(path.stat().st_mode):
                raise ValueError("Unexpected data entry")
        for name in names:
            path = base / name
            if path.stat().st_nlink != 1:
                raise ValueError("Linked data entry")
            if path == data / "server.lock":
                continue
            digest = hashlib.sha256()
            with path.open("rb") as stream:
                while chunk := stream.read(1024 * 1024):
                    digest.update(chunk)
            result[path.relative_to(data).as_posix()] = digest.hexdigest()
    if "yiwocode.sqlite3" not in result:
        raise ValueError("Missing prior database")
    return result


def raise_error(error):
    raise error


def identity(home, selection):
    selection.names()
    if selection.target != bootstrap.host():
        raise ValueError("Wrong host for upgrade")
    install.owned_directory(home)
    install.owned_directory(home / install.DIRECTORY)
    return install.inspect(home / install.DIRECTORY / selection.version, selection)


def frozen(home, selection):
    program = identity(home, selection)
    return hashlib.sha256(program + packages.encode(files(home / ".yiwocode"))).hexdigest()


def record(selection, recovery=None):
    return packages.encode(dict(selection=asdict(selection), startup=False, recovery=recovery))


def initialize(root, selection):
    with exclusive(root):
        selection.names()
        home = root / selection.version
        identity(home, selection)
        with stopped(home / ".yiwocode"):
            files(home / ".yiwocode")
            install.write_file(root / "active.json", record(selection))


def publish(root, body):
    with tempfile.TemporaryDirectory(dir=root) as tmp:
        path = Path(tmp) / "next.json"
        install.write_file(path, body)
        path.replace(root / "active.json")


def check_health(reply):
    body = reply.read(1025)
    if len(body) <= 1024:
        pairs = json.loads(body, object_pairs_hook=tuple)
        if isinstance(pairs, tuple) and len(pairs) == 1:
            key, value = pairs[0]
            if key == "ready" and value is True:
                return
    raise ValueError("Failed upgrade health check")


def probe(home, selection, trust):
    """Start only an authorized staged fixture with a bounded loopback check."""
    identity(home, selection)
    exe = home / install.DIRECTORY / selection.version / install.PROGRAMS[1]
    env = {k: v for k, v in os.environ.items() if k.upper() in ("WINDIR", "SYSTEMROOT")}
    env.update(HOME=str(home), USERPROFILE=str(home), TMP=str(home), TEMP=str(home), TMPDIR=str(home))
    flags = subprocess.CREATE_NEW_PROCESS_GROUP if os.name == "nt" else 0
    args = [exe, "--data-dir", home / ".yiwocode", "--listen", "127.0.0.1:0",
            "--mock-runtime", "paused"]
    trust.validate()
    with subprocess.Popen(args, cwd=home, env=env, stdin=subprocess.DEVNULL, stdout=subprocess.PIPE,
                          stderr=subprocess.DEVNULL, creationflags=flags) as proc:
        timeout = threading.Timer(20, proc.kill)
        timeout.start()
        try:
            ready = json.loads(proc.stdout.readline(8192))
            host, port = ready["listen"].rsplit(":", 1)
            if ready["event"] != "ready" or host != "127.0.0.1":
                raise ValueError("Unexpected service readiness")
            with closing(http.client.HTTPConnection(host, int(port), timeout=5)) as conn:
                conn.request("GET", "/api/v1/health")
                reply = conn.getresponse()
                if reply.status != 200:
                    raise ValueError("Failed upgrade health check")
                check_health(reply)
            proc.send_signal(signal.CTRL_BREAK_EVENT if os.name == "nt" else signal.SIGTERM)
            if proc.wait(timeout=8) or json.loads(proc.stdout.readline(8192)) != {"event": "stopped"}:
                raise ValueError("Unconfirmed staged shutdown")
        finally:
            timeout.cancel()
            timeout.join()
            if proc.poll() is None:
                proc.kill()
            proc.wait(timeout=5)


def order(selection):
    selection.names()
    base, rc = selection.version.split("-rc.")
    return (*map(int, base.split(".")), int(rc))


def promote(root, previous, candidate, download, trust):
    if order(candidate) <= order(previous):
        raise ValueError("Expected a newer RC")
    with exclusive(root):
        old = root / previous.version
        identity(old, previous)
        active = verification.read(root / "active.json", 4096)
        if active != record(previous):
            raise ValueError("Prior version or recovery boundary changed")
        destination = root / candidate.version
        bootstrap.reject_links(destination)
        if destination.exists():
            raise ValueError("Unreconciled candidate")
        with stopped(old / ".yiwocode"), tempfile.TemporaryDirectory(dir=root) as tmp:
            before = frozen(old, previous)
            stage = Path(tmp)
            install.manual(stage, download, candidate, trust)
            source, copy = old / ".yiwocode", stage / ".yiwocode"
            if shutil.disk_usage(stage).free < sum(p.stat().st_size for p in source.rglob("*")):
                raise ValueError("Insufficient snapshot space")
            shutil.copytree(source, copy)
            if files(copy) != files(source):
                raise ValueError("Incomplete offline copy")
            probe(stage, candidate, trust)
            with stopped(copy):
                if frozen(old, previous) != before:
                    raise ValueError("Original state changed")
                recovery = dict(previous=asdict(previous), before=before, after=frozen(stage, candidate))
            trust.validate()
            stage.rename(destination)
            publish(root, record(candidate, recovery))


def rollback(root, candidate, previous):
    """Allow reversal only before either pair has received subsequent writes."""
    with exclusive(root):
        candidate.names()
        previous.names()
        old, new = root / previous.version, root / candidate.version
        identity(old, previous)
        identity(new, candidate)
        with stopped(old / ".yiwocode"), stopped(new / ".yiwocode"):
            evidence = dict(previous=asdict(previous), before=frozen(old, previous),
                            after=frozen(new, candidate))
            if verification.read(root / "active.json", 4096) != record(candidate, evidence):
                raise ValueError("Recovery state changed. Reconcile before any rollback.")
            publish(root, record(previous))
