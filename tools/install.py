"""Offline per-user installation of verified RC downloads with startup disabled."""

import argparse
from contextlib import contextmanager
import io
import json
import os
from pathlib import Path
import shutil
import stat
import subprocess
import sys
import tempfile
import zipfile

from tools import bootstrap, packages, verification

DIRECTORY = ".yiwocode-rc"
PROGRAMS = ("yiwo" + bootstrap.EXE, "yiwocoded" + bootstrap.EXE)


def unpack(archives, selection):
    """Only read fixed members of a signed, stored ZIP. Never extract supplied paths."""
    content = {}
    for name, program in zip(selection.names(), PROGRAMS):
        payload = archives[name]
        with zipfile.ZipFile(io.BytesIO(payload)) as package:
            expected = {program, "inventory.json", "LICENSE", "THIRD-PARTY.txt"}
            if (len(package.infolist()) != len(expected) or set(package.namelist()) != expected
                    or any(item.compress_type != zipfile.ZIP_STORED
                           or item.file_size > len(payload) or item.flag_bits
                           for item in package.infolist())):
                raise ValueError("Invalid candidate entries")
            inventory = package.read("inventory.json")
            info = json.loads(inventory)
            if (not isinstance(info, dict) or info.get("version") != selection.version
                    or info.get("target") != selection.target or info.get("tree") != selection.tree):
                raise ValueError("Wrong embedded candidate identity")
            binary = package.read(program)
            license_text, notices = package.read("LICENSE"), package.read("THIRD-PARTY.txt")
            packages.verify(payload, packages.archive(program, binary, license_text, notices, info))
            content[program] = binary
            content[program + ".json"] = inventory
            for label, data in (("LICENSE", license_text), ("THIRD-PARTY.txt", notices)):
                if content.setdefault(label, data) != data:
                    raise ValueError("Inconsistent product notices")
    return content


def receipt(selection, content):
    return packages.encode(dict(product="yiwocode", version=selection.version, startup=False,
                                target=selection.target, commit=selection.commit, tree=selection.tree,
                                files={k: packages.identity(data) for k, data in content.items()}))


def owned_directory(path):
    bootstrap.reject_links(path)
    info = path.stat()
    if not stat.S_ISDIR(info.st_mode) or (os.name == "posix" and (
            info.st_uid != os.geteuid() or info.st_mode & 0o077)):
        raise ValueError("A private current-user directory is required")


def inspect(path, selection):
    owned_directory(path)
    names = {*PROGRAMS, *(p + ".json" for p in PROGRAMS), "LICENSE", "THIRD-PARTY.txt"}
    if {p.name for p in path.iterdir()} != names | {"receipt.json"}:
        raise ValueError("Unmanaged files in installation")
    content = {}
    for name in names | {"receipt.json"}:
        file = path / name
        data = verification.read(file, verification.MAX_PACKAGE)
        info = file.stat()
        if info.st_nlink != 1 or (os.name == "posix" and (
                info.st_uid != os.geteuid() or stat.S_IMODE(info.st_mode) != mode(name))):
            raise ValueError("Unexpected installed file ownership or mode")
        content[name] = data
    stamp = content.pop("receipt.json")
    if stamp != receipt(selection, content):
        raise ValueError("Modified installation or mismatched version")
    return stamp


def mode(name):
    return 0o700 if name in PROGRAMS else 0o600


def write_file(path, data):
    with path.open("xb") as output:
        output.write(data)
        output.flush()
        os.fsync(output.fileno())
    path.chmod(mode(path.name))


@contextmanager
def transaction(home, selection, *, create):
    selection.names()
    if selection.target != bootstrap.host():
        raise ValueError("Foreign installation target")
    bootstrap.reject_links(home)
    if not home.is_absolute() or not home.is_dir() or home.resolve() != home:
        raise ValueError("A trusted absolute user home is required")
    root = home / DIRECTORY
    if create:
        root.mkdir(mode=0o700, exist_ok=True)
    owned_directory(root)
    lock = root / ".install-lock"
    with lock.open("xb"):
        pass
    try:
        if any(p.name not in (selection.version, lock.name) for p in root.iterdir()):
            raise ValueError("Another installation or pending recovery requires inspection")
        with tempfile.TemporaryDirectory(dir=root) as tmp:
            destination = root / selection.version
            bootstrap.reject_links(destination)
            yield destination, Path(tmp) / "release"
    finally:
        lock.unlink()


def manual(home, channel, selection, trust):
    content = unpack(verification.verify(channel, selection, trust), selection)
    stamp = receipt(selection, content)
    with transaction(home, selection, create=True) as (destination, stage):
        if destination.exists():
            if inspect(destination, selection) != stamp:
                raise ValueError("Cannot replace a different installed release")
            return destination
        if shutil.disk_usage(stage.parent).free < sum(map(len, content.values())) + len(stamp):
            raise ValueError("Insufficient space for installation")
        stage.mkdir(mode=0o700)
        for name, data in content.items():
            write_file(stage / name, data)
        write_file(stage / "receipt.json", stamp)
        if inspect(stage, selection) != stamp:
            raise ValueError("Staged installation mismatch")
        trust.validate()
        stage.rename(destination)
        return destination


def remove(home, selection):
    with transaction(home, selection, create=False) as (destination, trash):
        inspect(destination, selection)
        destination.rename(trash)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    for name in ("version", "commit", "tree"):
        parser.add_argument("--" + name, required=True)
    parser.add_argument("--target", choices=verification.TARGETS, default=bootstrap.host())
    actions = parser.add_subparsers(dest="action", required=True)
    add = actions.add_parser("install")
    add.add_argument("--no-startup", action="store_true", required=True)
    add.add_argument("--download", type=Path, required=True)
    add.add_argument("--public-key", type=Path, required=True)
    add.add_argument("--fingerprint", required=True)
    add.add_argument("--valid-from", type=int, required=True)
    add.add_argument("--expires", type=int, required=True)
    add.add_argument("--active-test-key", action="store_true", required=True)
    actions.add_parser("remove")
    args = parser.parse_args()
    selection = verification.Selection(args.version, args.commit, args.tree, args.target)
    home = Path.home()
    if args.action == "install":
        if args.public_key.resolve().is_relative_to(args.download.resolve()):
            raise ValueError("Independent key location required")
        trust = verification.Trust(verification.read(args.public_key, 44), args.fingerprint,
                                   args.valid_from, args.expires, "test", args.active_test_key)
        bootstrap.BUILD.mkdir(exist_ok=True)
        bootstrap.reject_links(bootstrap.BUILD)
        manual(home, args.download, selection, trust)
        print("Verified manual installation", selection.version, selection.target)
    else:
        remove(home, selection)
        print("Removed verified program files and retained user data")


if __name__ == "__main__":
    try:
        main()
    except (OSError, ValueError, subprocess.SubprocessError, zipfile.BadZipFile):
        sys.exit("Installation operation failed. Inspect the selected release and local state before retrying.")
