"""Check the isolated mount before starting an approved search or command."""
import os
import stat
import sys


def inspect():
    remaining = 200000
    pending = ["."]
    device = os.stat(".").st_dev
    while pending:
        parent = pending.pop()
        with os.scandir(parent) as entries:
            for item in entries:
                if parent == "." and item.name == ".git":
                    continue  # Already hidden by a private mount.
                remaining -= 1
                info = item.stat(follow_symlinks=False)
                if remaining < 0 or info.st_dev != device or item.name == ".git":
                    raise ValueError()
                if stat.S_ISDIR(info.st_mode):
                    pending.append(item.path)
                elif not stat.S_ISLNK(info.st_mode):
                    if not stat.S_ISREG(info.st_mode) or info.st_nlink != 1:
                        raise ValueError()


try:
    inspect()
except (ValueError, OSError):
    print("Command blocked. Check for linked files, nested repositories, special files or a large workspace.")
    sys.exit(1)
if len(sys.argv) == 2:
    os.execv("/opt/node", ["node", "--input-type=module", "--eval", sys.argv[1]])
os.execv("/usr/bin/bash", ["bash", "--noprofile", "--norc", "-s"])
