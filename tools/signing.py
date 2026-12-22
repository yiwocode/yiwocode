"""Local one-use test signing, separate from the verifier and production keys."""

import hashlib
import json
from pathlib import Path
import re
import secrets
import tempfile
import time

from tools import bootstrap
from tools import verification as check


def approved(directory, selection, pin):
    """Accept only the exact independently reviewed package receipt."""
    names = selection.names()
    receipt = check.read(directory / "packages.json", 64 * 1024)
    if hashlib.sha256(receipt).hexdigest() != pin:
        raise ValueError("Unapproved package inventory")
    data = json.loads(receipt)
    if (not isinstance(data, dict) or data.get("target") != selection.target
            or data.get("version") != selection.version or data.get("tree") != selection.tree):
        raise ValueError("Wrong inventory selection")
    files = {name: check.read(directory / name, check.MAX_PACKAGE) for name in names}
    if data.get("packages") != {name: {"bytes": len(value),
                                      "sha256": hashlib.sha256(value).hexdigest()}
                                for name, value in files.items()}:
        raise ValueError("Unapproved package bytes")
    return files


def issue(selection, files, register):
    """Register public trust over the local control path before releasing any files."""
    body = check.manifest(selection, files)
    with tempfile.TemporaryDirectory(dir=bootstrap.BUILD) as tmp:
        path, key = Path(tmp) / "manifest", Path(tmp) / "test.pem"
        path.write_bytes(body)
        password = secrets.token_hex(32).encode() + b"\n"
        try:
            check.openssl("genpkey", "-algorithm", "ED25519", "-aes-256-cbc", "-pass", "stdin",
                          "-out", key, payload=password)
            public = check.openssl("pkey", "-in", key, "-passin", "stdin", "-pubout",
                                   "-outform", "DER", payload=password)
            now = int(time.time())
            register(check.Trust(public, hashlib.sha256(public).hexdigest(), now, now + 600,
                                 channel="test", active=True))
            signature = check.openssl("pkeyutl", "-sign", "-rawin", "-inkey", key,
                                      "-passin", "stdin", "-in", path, payload=password)
        finally:
            del password
    return {**files, "manifest.json": body, "manifest.json.sig": signature}


def rehearse(env, execute, version, commit, pin):
    if not re.fullmatch("[0-9a-f]{40}", commit or "") or not version or not pin:
        raise ValueError("Provide the reviewed version, product commit and inventory SHA-256")
    if execute(env, "git", "cat-file", "-t", commit, capture=True).strip() != b"commit":
        raise ValueError("An exact product commit is required")
    tree = execute(env, "git", "rev-parse", "--verify", commit + "^{tree}", capture=True)
    selection = check.Selection(version, commit, tree.decode("ascii").strip(), bootstrap.host())
    selection.names()
    source = bootstrap.BUILD / "dist" / selection.target / version / selection.tree
    files = approved(source, selection, pin)
    records = []
    bundle = issue(selection, files, records.append)
    trust, = records
    with tempfile.TemporaryDirectory(dir=bootstrap.BUILD) as tmp:
        directory = Path(tmp)
        for name, data in bundle.items():
            (directory / name).write_bytes(data)
        if check.verify(directory, selection, trust) != files:
            raise ValueError("Unexpected verified bytes")
    print("Verified isolated test manifest", hashlib.sha256(bundle["manifest.json"]).hexdigest(),
          selection.target, version, flush=True)
