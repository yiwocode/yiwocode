"""Make newly created CI fixtures belong to the Windows runner user."""

from contextlib import contextmanager
import ctypes
import os
import subprocess
import sys


@contextmanager
def owner_for_build():
    # Hosted Windows administrators can default to group-owned files. Set the
    # default owner for this build process only. Preserve identity and rights.
    from ctypes import wintypes as win

    kernel = ctypes.WinDLL("kernel32", use_last_error=True)
    security = ctypes.WinDLL("advapi32", use_last_error=True)
    kernel.GetCurrentProcess.restype = win.HANDLE
    kernel.CloseHandle.argtypes = [win.HANDLE]
    size_out = ctypes.POINTER(win.DWORD)
    security.OpenProcessToken.argtypes = [win.HANDLE, win.DWORD, ctypes.POINTER(win.HANDLE)]
    security.GetTokenInformation.argtypes = [win.HANDLE, ctypes.c_int, win.LPVOID, win.DWORD, size_out]
    security.SetTokenInformation.argtypes = [win.HANDLE, ctypes.c_int, win.LPVOID, win.DWORD]
    security.EqualSid.argtypes = [win.LPVOID, win.LPVOID]
    query, adjust_default = 0x0008, 0x0080
    user_class, owner_class = 1, 4
    handle = win.HANDLE()

    def check(ok):
        if not ok:
            raise ctypes.WinError(ctypes.get_last_error())

    def read(kind):
        # Both TOKEN_USER and TOKEN_OWNER start with a SID pointer into
        # the returned buffer. Keep the backing buffer alive through restore.
        buf = ctypes.create_string_buffer(512)
        length = win.DWORD()
        check(security.GetTokenInformation(handle, kind, buf, len(buf), ctypes.byref(length)))
        return win.LPVOID.from_buffer(buf)

    def set_owner(sid):
        check(security.SetTokenInformation(handle, owner_class, ctypes.byref(sid), ctypes.sizeof(sid)))
        check(security.EqualSid(read(owner_class), sid))

    check(security.OpenProcessToken(kernel.GetCurrentProcess(), query | adjust_default, ctypes.byref(handle)))
    try:
        user = read(user_class)
        original = read(owner_class)
        if security.EqualSid(original, user):
            yield
        else:
            try:
                set_owner(user)
                print("Windows build file owner set to the runner user", flush=True)
                yield
            finally:
                set_owner(original)
    finally:
        check(kernel.CloseHandle(handle))


def main():
    required = dict(GITHUB_ACTIONS="true", RUNNER_ENVIRONMENT="github-hosted",
                    GITHUB_REPOSITORY="yiwocode/yiwocode", GITHUB_EVENT_NAME="workflow_dispatch",
                    GITHUB_JOB="build")
    if sys.platform != "win32" or any(os.environ.get(k) != v for k, v in required.items()):
        raise ValueError("Expected the hosted Windows workspace build")
    with owner_for_build():
        subprocess.run([sys.executable, "-B", "build.py", "ci", "--provision"], check=True)


if __name__ == "__main__":
    main()
