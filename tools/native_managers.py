"""Short-lived test registrations for disposable GitHub-hosted jobs only."""

from contextlib import contextmanager
import os
from pathlib import Path
import plistlib
import re
import secrets
import subprocess
import sys


def run(*args, env=None):
    return subprocess.run(args, capture_output=True, timeout=30, check=True, env=env).stdout


def hosted():
    required = dict(GITHUB_ACTIONS="true", RUNNER_ENVIRONMENT="github-hosted",
                    GITHUB_REPOSITORY="yiwocode/yiwocode", GITHUB_REF="refs/heads/main",
                    GITHUB_EVENT_NAME="workflow_dispatch", NATIVE_REHEARSAL="enabled")
    if any(os.environ.get(k) != value for k, value in required.items()):
        raise ValueError("Only enabled on the disposable manual matrix")


@contextmanager
def temporary_file(path, body):
    stream = path.open("xb")
    try:
        with stream:
            stream.write(body)
        yield
    finally:
        path.unlink()


def unit(args):
    if any(c in '"$%\\' or ord(c) < 32 for arg in args for c in arg):
        raise ValueError("Unsupported systemd path")
    command = " ".join(f'"{arg}"' for arg in args)
    return f"[Service]\nExecStart={command}\n[Install]\nWantedBy=default.target\n"


def agent(label, args):
    return plistlib.dumps(dict(Label=label, ProgramArguments=args, RunAtLoad=True))


@contextmanager
def linux(label, args, trust):
    uid = str(os.getuid())
    env = dict(os.environ, XDG_RUNTIME_DIR="/run/user/" + uid)
    service = label + ".service"
    entry = Path.home() / ".config/systemd/user" / service
    entry.parent.mkdir(parents=True, exist_ok=True)

    def control(*cmd):
        return run("systemctl", "--user", *cmd, env=env)

    # Linger is a distinct opt-in for these throwaway hosted Linux accounts.
    # A runner started as a system service may have no logind session yet.
    users = run("loginctl", "list-users", "--no-legend", "--no-pager").splitlines()
    present = any(row.split()[:1] == [uid.encode()] for row in users)
    previous = run("loginctl", "show-user", uid, "-p", "Linger", "--value").strip() if present else b"no"
    if previous not in (b"no", b"yes"):
        raise ValueError("Unknown linger setting")
    try:
        if previous == b"no":
            run("sudo", "-n", "loginctl", "enable-linger", uid)
        if run("loginctl", "show-user", uid, "-p", "Linger", "--value").strip() != b"yes":
            raise ValueError("No user manager linger")
        print("Linux linger checked", "preexisting" if previous == b"yes" else "temporary", flush=True)
        try:
            with temporary_file(entry, unit(args).encode()):
                control("daemon-reload")
                try:
                    trust.validate()
                    control("enable", "--now", service)

                    def inspect():
                        control("is-enabled", service)
                        control("is-active", service)
                        pid = int(control("show", "-p", "MainPID", "--value", service))
                        if (Path("/proc") / str(pid) / "exe").resolve() != Path(args[0]):
                            raise ValueError("Unexpected service executable")
                        return pid

                    yield inspect
                finally:
                    control("disable", "--now", service)
        finally:
            control("daemon-reload")
        if (entry.parent / "default.target.wants" / service).is_symlink():
            raise ValueError("Retained user service link")
    finally:
        if previous == b"no":
            run("sudo", "-n", "loginctl", "disable-linger", uid)


@contextmanager
def mac(label, args, trust):
    domain = f"gui/{os.getuid()}"
    entry = Path.home() / "Library/LaunchAgents" / (label + ".plist")
    entry.parent.mkdir(parents=True, exist_ok=True)
    with temporary_file(entry, agent(label, args)):
        trust.validate()
        registered = False
        try:
            run("launchctl", "bootstrap", domain, entry)
            registered = True

            def inspect():
                state = run("launchctl", "print", domain + "/" + label)
                if b"state = running" not in state or args[0].encode() not in state:
                    raise ValueError("Unexpected login agent")
                return next(int(line.split(b"=")[1]) for line in state.splitlines()
                            if line.strip().startswith(b"pid = "))

            yield inspect
        finally:
            target = domain + "/" + label
            if registered or b"program = " + args[0].encode() in (
                    line.strip() for line in run("launchctl", "print", target).splitlines()):
                run("launchctl", "bootout", target)


def powershell(code, **fields):
    return run("pwsh", "-NoProfile", "-NonInteractive", "-Command",
               "$ErrorActionPreference = 'Stop'\n" + code, env=dict(os.environ, **fields))


def scratch_access(folder):
    """Tag jobs may prepare private scratch ACLs only, never register a service."""
    if os.environ.get("TAGGED_OFFLINE") != "enabled":
        return hosted()
    from tools import bootstrap

    required = dict(GITHUB_ACTIONS="true", RUNNER_ENVIRONMENT="github-hosted",
                    GITHUB_REPOSITORY="yiwocode/yiwocode", GITHUB_EVENT_NAME="push")
    if (any(os.environ.get(k) != value for k, value in required.items())
            or not re.fullmatch(r"refs/tags/v[0-9]+\.[0-9]+\.[0-9]+-rc\.[1-9][0-9]*",
                                os.environ.get("GITHUB_REF", ""))
            or folder.resolve(strict=True) != folder or not folder.is_relative_to(bootstrap.BUILD)
            or folder == bootstrap.BUILD):
        raise ValueError("Expected a temporary tagged build path")
    for part in (folder, *folder.parents):
        bootstrap.reject_links(part)
        if part == bootstrap.BUILD:
            break


def private_windows(folder):
    scratch_access(folder)
    powershell("""
$id = [Security.Principal.WindowsIdentity]::GetCurrent().User
$acl = [Security.AccessControl.DirectorySecurity]::new()
$acl.SetOwner($id)
$acl.SetAccessRuleProtection($true, $false)
$acl.AddAccessRule([Security.AccessControl.FileSystemAccessRule]::new(
    $id, 'FullControl', 'ContainerInherit,ObjectInherit', 'None', 'Allow'))
Set-Acl -LiteralPath $env:TEST_DIR -AclObject $acl
""", TEST_DIR=str(folder))
    check_windows(folder)


def check_windows(folder):
    scratch_access(folder)
    powershell("""
$id = [Security.Principal.WindowsIdentity]::GetCurrent().User
$acl = Get-Acl -LiteralPath $env:TEST_DIR
if ($acl -is [Security.AccessControl.DirectorySecurity] -and $acl.GetOwner($id.GetType()) -ne $id) {
    throw 'Unexpected directory owner'
}
$rules = $acl.GetAccessRules($true,$true,$id.GetType())
if ($rules.Count -ne 1 -or $rules[0].IdentityReference -ne $id -or
    $rules[0].AccessControlType -ne 'Allow' -or $rules[0].FileSystemRights -ne 'FullControl') {
    throw 'Unexpected ACL'
}
""", TEST_DIR=str(folder))


@contextmanager
def windows(label, args, trust):
    fields = dict(TEST_NAME=label, TEST_EXE=args[0], TEST_ARGS=subprocess.list2cmdline(args[1:]))
    trust.validate()
    try:
        powershell("""
$user = [Security.Principal.WindowsIdentity]::GetCurrent().Name
$trigger = New-ScheduledTaskTrigger -AtLogOn -User $user
$action = New-ScheduledTaskAction -Execute $env:TEST_EXE -Argument $env:TEST_ARGS
$principal = New-ScheduledTaskPrincipal -UserId $user -LogonType Interactive -RunLevel Limited
Register-ScheduledTask -TaskName $env:TEST_NAME -Action $action -Trigger $trigger -Principal $principal
""", **fields)
        powershell("Start-ScheduledTask -TaskName $env:TEST_NAME", **fields)

        def inspect():
            return int(powershell("""
$t = @(Get-ScheduledTask -TaskName $env:TEST_NAME)
if ($t.Count -ne 1 -or $t[0].Actions.Count -ne 1 -or $t[0].Triggers.Count -ne 1 -or
    $t[0].Actions[0].Execute -cne $env:TEST_EXE -or $t[0].Actions[0].Arguments -cne $env:TEST_ARGS -or
    $t[0].State -ne 'Running') { throw 'Unexpected login task' }
(Get-Process -Name yiwocoded | Where-Object Path -CEQ $env:TEST_EXE).Id
""", **fields))

        yield inspect
    finally:
        powershell("""
$owned = @(Get-ScheduledTask | Where-Object TaskName -EQ $env:TEST_NAME)
if ($owned.Count -eq 0) { return }
if ($owned.Count -ne 1 -or $owned[0].Actions.Count -ne 1 -or
    $owned[0].Actions[0].Execute -cne $env:TEST_EXE -or
    $owned[0].Actions[0].Arguments -cne $env:TEST_ARGS) { throw 'Unrecognized task' }
try { Stop-ScheduledTask -TaskName $env:TEST_NAME }
finally { Unregister-ScheduledTask -TaskName $env:TEST_NAME -Confirm:$false }
if (Get-ScheduledTask | Where-Object TaskName -EQ $env:TEST_NAME) { throw 'Retained login task' }
""", **fields)


@contextmanager
def register(server, data, trust):
    hosted()
    manager = {"linux": linux, "darwin": mac, "win32": windows}[sys.platform]
    args = [str(server), "--data-dir", str(data), "--listen", "127.0.0.1:0", "--mock-runtime", "paused"]
    with manager("com.yiwocode.test." + secrets.token_hex(10), args, trust) as inspect:
        yield inspect
