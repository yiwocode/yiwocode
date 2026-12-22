"""Acquire a controlling terminal in a fresh interpreter for POSIX client tests."""

import os
import signal
import time
from pathlib import Path
import subprocess
import sys


def spawn(command, *, env, stdin, stdout, stderr):
    if not Path(command[0]).is_absolute():
        raise ValueError("Expected an absolute fixture executable")
    if sys.platform == "darwin":
        return Observed(command, env=env, stdin=stdin, stdout=stdout, stderr=stderr)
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


# Darwin revokes a controlling terminal when its session leader exits. Keep
# that leader alive until the test has inspected the real client's terminal.
class Observed:
    def __init__(self, command, *, env, stdin, stdout, stderr):
        from multiprocessing.connection import Pipe

        if not Path(command[0]).is_absolute():
            raise ValueError("Expected an absolute fixture executable")
        self.args = list(command)
        self.returncode = None
        self.output = None
        self.channel, remote = Pipe()
        with remote:
            self.owner = subprocess.Popen(
                [sys.executable, "-I", "-B", Path(__file__).resolve(), "--observe",
                 str(remote.fileno()), *command], pass_fds=(remote.fileno(),),
                env=env, stdin=stdin, stdout=stdout, stderr=stderr)
        try:
            self.pid = self.number(10)
        except BaseException:
            self.close()
            raise

    def number(self, timeout):
        if not self.channel.poll(timeout):
            raise subprocess.TimeoutExpired("terminal fixture", timeout)
        return int(self.channel.recv_bytes(32))

    def poll(self):
        if self.returncode is None and self.channel.poll():
            self.returncode = self.number(0)
        return self.returncode

    def wait(self, timeout):
        if self.returncode is None:
            self.returncode = self.number(timeout)
        return self.returncode

    def communicate(self, timeout):
        import select

        if self.output is None:
            end = time.monotonic() + timeout
            buffers = {}
            streams = []
            for stream in (self.owner.stdout, self.owner.stderr):
                if stream is not None:
                    streams.append(stream)
                    buffers[stream] = bytearray()
            while streams:
                ready = select.select(streams, [], [], max(0, end - time.monotonic()))[0]
                if not ready:
                    raise subprocess.TimeoutExpired("terminal fixture", timeout)
                for stream in ready:
                    chunk = os.read(stream.fileno(), 65536)
                    if not chunk:
                        streams.remove(stream)
                    else:
                        buffers[stream].extend(chunk)
                        if len(buffers[stream]) > 8 * 1024 * 1024:
                            raise ValueError("Oversized fixture output")
            self.output = tuple(bytes(buffers[s]) if s else None for s in (self.owner.stdout, self.owner.stderr))
        self.wait(timeout)
        return self.output

    def send_signal(self, sig):
        if self.poll() is None:
            self.channel.send_bytes(bytes([sig]))

    def terminate(self):
        self.send_signal(signal.SIGTERM)

    def kill(self):
        self.send_signal(signal.SIGKILL)

    def close(self):
        self.channel.close()
        for stream in (self.owner.stdout, self.owner.stderr):
            if stream:
                stream.close()
        try:
            self.owner.wait(timeout=5)
        except subprocess.TimeoutExpired:
            self.owner.kill()
            self.owner.wait(timeout=5)
            raise

    def __enter__(self):
        return self

    def __exit__(self, *exc):
        self.close()


def observe(channel, command):
    with subprocess.Popen(command) as proc:
        try:
            # Only the CLI writes to the test pipes. The control channel carries
            # its PID, completion status and explicit signals, never a transcript.
            os.close(1)
            os.close(2)
            channel.send_bytes(str(proc.pid).encode())
            while proc.poll() is None:
                if channel.poll(0.01):
                    sig, = channel.recv_bytes(1)
                    if sig not in (signal.SIGTERM, signal.SIGKILL, signal.SIGINT, signal.SIGHUP):
                        raise ValueError("Unexpected test signal")
                    proc.send_signal(sig)
            channel.send_bytes(str(proc.returncode).encode())
            while channel.poll(180):
                channel.recv_bytes(1)
        except (EOFError, BrokenPipeError, ConnectionResetError):
            pass
        finally:
            if proc.poll() is None:
                proc.kill()


def release(proc):
    if isinstance(proc, Observed):
        proc.close()


if __name__ == "__main__":
    try:
        attach()
        if sys.argv[1] == "--observe":
            from multiprocessing.connection import Connection
            with Connection(int(sys.argv[2])) as control:
                observe(control, sys.argv[3:])
        else:
            os.execv(sys.argv[1], sys.argv[1:])
    except (OSError, AttributeError):
        sys.exit("Terminal fixture startup failed")
