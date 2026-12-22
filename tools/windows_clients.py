"""Run the fixed client suites as the current hosted user's limited principal."""

from contextlib import contextmanager, redirect_stdout
from dataclasses import asdict
import hashlib
import io
import json
import os
from pathlib import Path
import re
import secrets
import subprocess
import sys
import time

from tools import bootstrap, install, native, native_managers as managers, verification


@contextmanager
def job(folder, digest):
    managers.hosted()
    fields = dict(TEST_NAME="YiwoCode-client-" + secrets.token_hex(10), TEST_EXE=sys.executable,
                  TEST_CWD=str(bootstrap.ROOT),
                  TEST_ARGS=subprocess.list2cmdline(["-B", "-m", "tools.windows_clients", str(folder), digest]))
    try:
        managers.powershell("""
$user = [Security.Principal.WindowsIdentity]::GetCurrent().Name
$principal = New-ScheduledTaskPrincipal -UserId $user -LogonType Interactive -RunLevel Limited
$action = New-ScheduledTaskAction -Execute $env:TEST_EXE -Argument $env:TEST_ARGS -WorkingDirectory $env:TEST_CWD
$settings = New-ScheduledTaskSettingsSet -ExecutionTimeLimit (New-TimeSpan -Minutes 20)
Register-ScheduledTask -TaskName $env:TEST_NAME -Action $action -Principal $principal -Settings $settings
Start-ScheduledTask -TaskName $env:TEST_NAME
""", **fields)
        yield fields["TEST_NAME"]
    finally:
        managers.powershell("""
$tasks = @(Get-ScheduledTask | Where-Object TaskName -EQ $env:TEST_NAME)
if ($tasks.Count -eq 0) { return }
$t = $tasks[0]
if ($tasks.Count -ne 1 -or $t.Actions.Count -ne 1 -or $t.Actions[0].Execute -cne $env:TEST_EXE -or
    $t.Actions[0].Arguments -cne $env:TEST_ARGS -or $t.Actions[0].WorkingDirectory -cne $env:TEST_CWD) {
    throw 'Unexpected client test action'
}
try { Stop-ScheduledTask -InputObject $t }
finally { Unregister-ScheduledTask -InputObject $t -Confirm:$false }
if (Get-ScheduledTask | Where-Object TaskName -EQ $env:TEST_NAME) { throw 'Retained test action' }
""", **fields)


def run(home, selected, key):
    managers.hosted()
    receipt = install.inspect(home / install.DIRECTORY / selected.version, selected)
    # Only public test metadata crosses the job boundary. Never copy the runner
    # environment, signing inputs, or credentials to a scheduled command.
    trust = dict(asdict(key), public_key=key.public_key.hex())
    payload = json.dumps(dict(selection=asdict(selected), trust=trust,
                              receipt=hashlib.sha256(receipt).hexdigest())).encode()
    folder = home.parent
    install.write_file(folder / "control.json", payload)
    report = folder / "report.json"
    if report.exists():
        raise ValueError("Unexpected preexisting fixture report")
    key.validate()
    with job(folder, hashlib.sha256(payload).hexdigest()) as name:
        deadline = time.monotonic() + 1200
        check = time.monotonic() + 30
        while not report.exists():
            if time.monotonic() >= deadline:
                raise TimeoutError("No client test result")
            if time.monotonic() >= check:
                state = managers.powershell(
                    "(Get-ScheduledTask -TaskName $env:TEST_NAME).State.ToString()", TEST_NAME=name)
                if state.strip() != b"Running" and not report.exists():
                    raise RuntimeError("Client action ended without a report")
                check = time.monotonic() + 30
            time.sleep(1)
        result = json.loads(verification.read(report, 32768))
        for line in result["summary"].splitlines():
            if safe_line(line):
                print(line, flush=True)
        native.require(result["passed"] is True)


def safe_line(line):
    return re.fullmatch(
        r"Checking limited account file ownership|Current account owns new directory and file|"
        r"test_(?:cli_auth|scripts|terminal|browser) exit -?[0-9]+ unittest cases (?:[0-9]+|unknown) "
        r"unittest skipped [0-9]+|Playwright passed [0-9]+ skipped [0-9]+|"
        r"Windows lacks the Unix PTY contention case|Nested Playwright counts unverified|"
        r"Failed case test_[a-z0-9_]{1,100}|Test locations(?: test_[a-z_]+\.py:[0-9]{1,5}){0,12}", line)



def worker(folder, digest):
    if os.name != "nt" or not folder.is_absolute() or folder.parent != bootstrap.BUILD:
        raise ValueError("Unexpected client test root")
    bootstrap.reject_links(folder)
    payload = verification.read(folder / "control.json", 8192)
    native.require(hashlib.sha256(payload).hexdigest() == digest)
    summary = io.StringIO()
    passed = False
    try:
        data = json.loads(payload)
        selected = verification.Selection(**data["selection"])
        selected.names()
        native.require(selected.target == bootstrap.host())
        record = data["trust"]
        record["public_key"] = bytes.fromhex(record["public_key"])
        key = verification.Trust(**record)
        key.validate()
        pair = folder / "Test 用户" / install.DIRECTORY / selected.version
        stamp = install.inspect(pair, selected)
        native.require(hashlib.sha256(stamp).hexdigest() == data["receipt"])
        with redirect_stdout(summary), native.client_workspace(True) as env:
            print("Checking limited account file ownership", flush=True)
            managers.powershell("""
$id = [Security.Principal.WindowsIdentity]::GetCurrent().User
$sample = New-Item -Path (Join-Path $env:TEST_DIR 'sample') -ItemType File
foreach ($path in @($env:TEST_DIR, $sample.FullName)) {
    if ((Get-Acl -LiteralPath $path).GetOwner($id.GetType()) -ne $id) { throw 'Owner mismatch' }
}
""", TEST_DIR=env["TMP"])
            print("Current account owns new directory and file", flush=True)
            native.clients(pair / install.PROGRAMS[1], key, env)
        passed = True
    finally:
        body = json.dumps(dict(passed=passed, summary=summary.getvalue())).encode()
        output = folder / "partial.json"
        install.write_file(output, body)
        output.rename(folder / "report.json")


if __name__ == "__main__":
    worker(Path(sys.argv[1]), sys.argv[2])
