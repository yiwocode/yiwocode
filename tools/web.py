"""Build a locked browser client in an ephemeral copy under build/web."""

import hashlib
import json
import os
from pathlib import Path
import shutil
import subprocess
import tempfile
import zipfile

from tools import bootstrap as boot

PINS = json.loads(Path(__file__).with_name("web-pins.json").read_text())
SOURCE = boot.ROOT / "clients/web"


def environment(triple, base, force):
    env = {k: v for k, v in base.items() if k.upper() in {
        "HOME", "USERPROFILE", "PATH", "PATHEXT", "WINDIR", "SYSTEMROOT", "COMSPEC",
        "XDG_DATA_HOME", "XDG_CONFIG_HOME", "XDG_CACHE_HOME", "LOCALAPPDATA", "APPDATA",
        "TMP", "TEMP", "TMPDIR", "LANG", "LC_ALL", "SSL_CERT_FILE", "SSL_CERT_DIR",
    }}
    env.update(CI="true", PNPM_HOME=str(boot.BUILD / "tools/pnpm-home"),
               PLAYWRIGHT_BROWSERS_PATH=str(boot.BUILD / "cache/browsers"))

    def binary(tool, url):
        name = tool + boot.EXE
        version = PINS[tool]
        installed = shutil.which(name, path=env["PATH"])
        if not force and installed and boot.matches(installed, version, env):
            return Path(installed)
        folder = boot.provision(f"{tool}-{version}-{triple}", [url],
                                lambda stage: boot.matches(stage / name, version, env), name)
        return folder / name

    archive, digest = PINS["hosts"][triple]
    node = binary("node", (f"https://nodejs.org/dist/{PINS['node']}/{archive}", digest))
    env["PATH"] = str(node.parent) + os.pathsep + env["PATH"]
    pnpm = binary("pnpm", PINS["packages"][triple])
    print("Node", PINS["node"], "pnpm", PINS["pnpm"], flush=True)
    return env, node, pnpm


def install(env, pnpm, work):
    store = boot.BUILD / "cache/pnpm"
    try:
        subprocess.run([pnpm, "install", "--frozen-lockfile", "--ignore-scripts",
                        "--store-dir", store], cwd=work, env=env, timeout=600, check=True)
    finally:
        # pnpm records the temporary project by linking to it. Remove just
        # that registration before the builder checks for persistent links.
        for entry in store.glob("v*/projects/*"):
            if entry.exists() and entry.samefile(work):
                if entry.is_symlink():
                    entry.unlink()
                elif os.name == "nt":
                    entry.rmdir()


def browser(triple, cache, scratch):
    """Check cached and new archives before unpacking into a fresh directory."""
    url, expected = PINS["browsers"][triple]
    archive = cache / f"{expected}.zip"
    if not archive.exists():
        boot.download(url, expected, scratch).rename(archive)
    digest = hashlib.sha256()
    with archive.open("rb") as stream:
        while chunk := stream.read(1024 * 1024):
            digest.update(chunk)
        if digest.hexdigest() != expected:
            raise ValueError("Chromium archive SHA-256 mismatch")
        with zipfile.ZipFile(stream) as package:
            for item in package.infolist():
                if not (scratch / item.filename).resolve().is_relative_to(scratch):
                    raise ValueError("Unexpected Chromium archive path")
                package.extract(item, scratch)
    name = "chrome-headless-shell" + boot.EXE
    executable = scratch / Path(url).stem / name
    executable.chmod(0o755)
    return executable


def build(triple, base, force):
    for path in (SOURCE, *SOURCE.rglob("*")):
        boot.reject_links(path)
        if path.name in ("node_modules", "dist", ".npmrc", ".pnpmfile.cjs"):
            raise ValueError("Unexpected local Web state")
    if not (SOURCE / "pnpm-lock.yaml").is_file():
        raise ValueError("Missing Web lockfile")
    manifest = json.loads((SOURCE / "package.json").read_text(encoding="utf-8"))
    if manifest.get("packageManager") != "pnpm@" + PINS["pnpm"]:
        raise ValueError("Mismatched Web package manager")
    env, node, pnpm = environment(triple, base, force)
    output = boot.BUILD / "web"
    output.mkdir(exist_ok=True)
    with tempfile.TemporaryDirectory(dir=output) as temp:
        work = Path(temp)
        shutil.copytree(SOURCE, work, dirs_exist_ok=True)
        scratch = work / ".tmp"
        scratch.mkdir()
        env.update(TMP=str(scratch), TEMP=str(scratch), TMPDIR=str(scratch),
                   NODE_DISABLE_COMPILE_CACHE="1")
        install(env, pnpm, work)

        def run(script, *args):
            print("Checking", script, *args, flush=True)
            subprocess.run([node, work / "node_modules" / script, *args],
                           cwd=work, env=env, timeout=300, check=True)

        run("prettier/bin/prettier.cjs", "--check", "src", "e2e", "*.json", "*.js", "*.ts", "index.html")
        run("typescript-compiler/bin/tsc", "--project", "tsconfig.json")
        run("eslint/bin/eslint.js", "src", "e2e", "playwright.config.ts", "--max-warnings=0")
        run("vitest/vitest.mjs", "run", "src")
        run("vite/bin/vite.js", "build")
        env["YIWO_CHROMIUM"] = str(browser(triple, boot.BUILD / "cache", scratch))
        env["YIWO_CHROMIUM_VERSION"] = PINS["chromium"]
        run("@playwright/test/cli.js", "test", "e2e", "--workers=1", "--reporter=line")
        dist = output / "dist"
        if dist.exists():
            shutil.rmtree(dist)
        (work / "dist").rename(dist)
