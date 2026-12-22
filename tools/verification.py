"""Verify a single-target test release before handing immutable bytes to a caller."""

from dataclasses import dataclass
import hashlib
import json
import os
from pathlib import Path
import re
import shutil
import subprocess
import tempfile
import time

from tools import bootstrap

TARGETS = ("x86_64-unknown-linux-gnu", "aarch64-unknown-linux-gnu",
           "aarch64-apple-darwin", "x86_64-pc-windows-msvc")
MAX_PACKAGE = 128 * 1024 * 1024


@dataclass(frozen=True)
class Selection:
    version: str
    commit: str
    tree: str
    target: str

    def names(self):
        if (self.target not in TARGETS or not re.fullmatch(
                r"(?:0|[1-9][0-9]{0,8})(?:\.(?:0|[1-9][0-9]{0,8})){2}-rc\.[1-9][0-9]{0,8}",
                self.version) or not all(re.fullmatch("[0-9a-f]{40}", x)
                                         for x in (self.commit, self.tree))):
            raise ValueError("Invalid release selection")
        return tuple(f"{p}-{self.version}-{self.target}.zip" for p in ("yiwo", "yiwocoded"))


@dataclass(frozen=True)
class Trust:
    """From the test custodian only. Never construct from a release or homepage."""

    public_key: bytes
    fingerprint: str
    valid_from: int
    expires: int
    channel: str
    active: bool

    def validate(self):
        now = time.time()
        if (self.active is not True or self.channel != "test"
                or len(self.public_key) != 44
                or not self.public_key.startswith(bytes.fromhex("302a300506032b6570032100"))
                or not self.valid_from <= now < self.expires
                or self.expires - self.valid_from > 3600
                or hashlib.sha256(self.public_key).hexdigest() != self.fingerprint):
            raise ValueError("Independent test trust required")


def read(path, limit):
    bootstrap.reject_links(path)
    if not path.is_file():
        raise ValueError("Regular release file required")
    with path.open("rb") as source:
        data = source.read(limit + 1)
    if not 0 < len(data) <= limit:
        raise ValueError("Invalid release file size")
    return data


class Unavailable(ValueError):
    """An optional local signing prerequisite is missing or incompatible."""


def require_openssl():
    reason = "A trusted OpenSSL 3 or newer with Ed25519 support is required"
    executable = shutil.which("openssl")
    if not executable:
        raise Unavailable(reason)
    try:
        version = _invoke(executable, "version")
        if not re.match(rb"OpenSSL (?:[3-9]|[1-9][0-9]+)\.", version):
            raise Unavailable(reason)
        algorithms = _invoke(executable, "list", "-signature-algorithms")
        if not re.search(rb"\bED25519\b", algorithms, re.I):
            raise Unavailable(reason)
    except (OSError, subprocess.SubprocessError, ValueError) as error:
        raise Unavailable(reason) from error
    return executable


def openssl(*args, payload=b""):
    return _invoke(require_openssl(), *args, payload=payload)


def _invoke(executable, *args, payload=b""):
    env = {k: v for k, v in os.environ.items() if k.upper() in ("SYSTEMROOT", "WINDIR")}
    with tempfile.TemporaryDirectory(dir=bootstrap.BUILD) as tmp:
        env.update(HOME=tmp, USERPROFILE=tmp, TMP=tmp, TEMP=tmp, TMPDIR=tmp, OPENSSL_CONF=os.devnull)
        # Every file argument is an internal scratch path. Keep the Unicode
        # checkout prefix in the native working directory, outside OpenSSL argv.
        command = [str(Path(executable).resolve())]
        for arg in args:
            if isinstance(arg, Path):
                if arg.parent.parent != bootstrap.BUILD or not arg.is_absolute():
                    raise ValueError("Unexpected signing workspace")
                arg = os.path.relpath(arg, tmp)
                if not arg.isascii():
                    raise ValueError("Unexpected signing filename")
            command.append(arg)
        result = subprocess.run(command, env=env, cwd=tmp,
                                input=payload, capture_output=True, timeout=10)
    if result.returncode != 0:
        raise ValueError("Signature operation rejected")
    return result.stdout


def manifest(selection, files):
    names = selection.names()
    if set(files) != set(names):
        raise ValueError("Unexpected package set")
    entries = []
    for name in names:
        data = files[name]
        if not 0 < len(data) <= MAX_PACKAGE:
            raise ValueError("Invalid package size")
        entries.append(dict(name=name, target=selection.target, version=selection.version,
                            path=selection.version + "/" + name, bytes=len(data),
                            sha256=hashlib.sha256(data).hexdigest()))
    release = dict(schema=1, channel="test", tag="v" + selection.version,
                   version=selection.version, commit=selection.commit, tree=selection.tree,
                   target=selection.target, files=entries)
    return (json.dumps(release, sort_keys=True, separators=(",", ":")) + "\n").encode()


def verify(directory, selection, trust):
    """The caller supplies an independent pin and selection, never a download URL."""
    names = selection.names()
    if selection.target != bootstrap.host():
        raise ValueError("Wrong host target")
    trust.validate()
    bootstrap.reject_links(directory)
    body = read(directory / "manifest.json", 16 * 1024)
    signature = read(directory / "manifest.json.sig", 64)
    if len(signature) != 64:
        raise ValueError("Missing Ed25519 signature")
    with tempfile.TemporaryDirectory(dir=bootstrap.BUILD) as tmp:
        message, detached = Path(tmp) / "manifest", Path(tmp) / "signature"
        public = Path(tmp) / "public.der"
        public.write_bytes(trust.public_key)
        message.write_bytes(body)
        detached.write_bytes(signature)
        openssl("pkeyutl", "-verify", "-rawin", "-pubin", "-keyform", "DER",
                "-inkey", public, "-in", message, "-sigfile", detached)
    # Reconstruct every field from the trusted selection and the exact bytes we return.
    # No path, key, size or redirect is taken from the supplied manifest.
    files = {name: read(directory / name, MAX_PACKAGE) for name in names}
    if body != manifest(selection, files):
        raise ValueError("Release identity or package mismatch")
    trust.validate()
    return files
