"""Acquire a controlling terminal in a fresh interpreter for POSIX client tests."""

import os
from pathlib import Path
import subprocess
import sys


def spawn(command, *, env, stdin, stdout, stderr):
    if not Path(command[0]).is_absolute():
        raise ValueError("Expected an absolute fixture executable")
    return subprocess.Popen([sys.executable, "-I", "-B", Path(__file__).resolve(), *command],
                            env=env, stdin=stdin, stdout=stdout, stderr=stderr)


def attach():
    if hasattr(os, "login_tty"):
        # login_tty also redirects stdout and stderr. Preserve separate pipes
        # for the machine-readable commands and the original PTY for the TUI.
        out, err = os.dup(1), os.dup(2)
        os.login_tty(os.dup(0))
        os.dup2(out, 1)
        os.dup2(err, 2)
        os.close(out)
        os.close(err)
    else:
        import fcntl
        import termios

        os.setsid()
        fcntl.ioctl(0, termios.TIOCSCTTY, 0)


if __name__ == "__main__":
    try:
        attach()
        os.execv(sys.argv[1], sys.argv[1:])
    except (OSError, AttributeError):
        sys.exit("Terminal fixture startup failed")
