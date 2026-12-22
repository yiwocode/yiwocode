"""Host detection and private, checksum-verified build tools."""

import hashlib
import json
import os
from pathlib import Path
import platform
import shutil
import stat
import subprocess
import tarfile
import tempfile
import time
import urllib.request
import zipfile

ROOT = Path(__file__).resolve().parents[1]
BUILD = ROOT / "build"
PINS = json.loads(Path(__file__).with_name("versions.json").read_text())
EXE = ".exe" if os.name == "nt" else ""


def host():
    system, cpu = platform.system(), platform.machine().lower()
    cpu = {"arm64": "aarch64", "amd64": "x86_64"}.get(cpu, cpu)
    suffix = {"Linux": "unknown-linux-gnu", "Darwin": "apple-darwin",
              "Windows": "pc-windows-msvc"}.get(system)
    triple = f"{cpu}-{suffix}"
    if triple not in PINS:
        raise ValueError(f"No tool pins for {system} {cpu}")
    return triple


def reject_links(path):
    if path.is_symlink() or (path.exists() and getattr(
            path.lstat(), "st_file_attributes", 0) & stat.FILE_ATTRIBUTE_REPARSE_POINT):
        raise ValueError(f"Refusing build link or junction: {path}")


def environment(base):
    reject_links(base)
    for root, dirs, files in os.walk(base):
        for name in dirs + files:
            reject_links(Path(root) / name)

    env = {key: val for key, val in os.environ.items() if not key.upper().startswith(
        ("CARGO", "RUST", "GIT_", "SCCACHE", "CCACHE", "XDG_", "CLIPPY"))}
    paths = {
        "HOME": "home", "USERPROFILE": "home", "APPDATA": "home/roaming",
        "LOCALAPPDATA": "home/local", "XDG_CACHE_HOME": "cache",
        "XDG_CONFIG_HOME": "home/config", "XDG_DATA_HOME": "home/data",
        "CARGO_HOME": "cache/cargo", "RUSTUP_HOME": "tools/rustup",
        "CARGO_TARGET_DIR": "target", "CARGO_BUILD_BUILD_DIR": "target",
        "TMPDIR": "tmp", "TEMP": "tmp", "TMP": "tmp",
    }
    for key, relative in paths.items():
        path = base / relative
        path.mkdir(parents=True, exist_ok=True)
        env[key] = str(path)
    # Cargo also reads ancestor configuration even with a private CARGO_HOME.
    env.update(RUSTC_WRAPPER="", RUSTC_WORKSPACE_WRAPPER="", CARGO_BUILD_TARGET=host(),
               GIT_TERMINAL_PROMPT="0", GIT_OPTIONAL_LOCKS="0",
               GIT_CONFIG_NOSYSTEM="1", CARGO_INCREMENTAL="0" if env.get("CI") else "1")
    return env


def cargo_environment(triple, env):
    """Keep non-ASCII Windows paths out of the ANSI-only NASM command."""
    name = "AWS_LC_SYS_PREBUILT_NASM"
    if (triple != "x86_64-pc-windows-msvc" or str(ROOT).isascii()
            or any(key.upper() in (name, name + "_X86_64_PC_WINDOWS_MSVC") for key in env)):
        return env
    # aws-lc-sys prefers an installed NASM even when bundled objects are
    # allowed. Limit the lookup change to Cargo and its build scripts.
    paths = [entry for entry in env["PATH"].split(os.pathsep)
             if entry and not (Path(entry.strip('"')) / "nasm.exe").is_file()]
    return {**env, "PATH": os.pathsep.join(paths)}


def download(url, expected, directory):
    print("Fetching", url, flush=True)
    with tempfile.NamedTemporaryFile(dir=directory, delete=False) as out:
        archive = Path(out.name)
        digest = hashlib.sha256()
        try:
            with urllib.request.urlopen(url, timeout=60) as response:
                while chunk := response.read(1024 * 1024):
                    digest.update(chunk)
                    out.write(chunk)
            if digest.hexdigest() != expected:
                raise ValueError(f"SHA-256 mismatch for {url}")
        except BaseException:
            out.close()
            archive.unlink(missing_ok=True)
            raise
    return archive


def unpack(archive, prefix, binary=None):
    # Copy only regular payload files. Never run an installer or restore links.
    if zipfile.is_zipfile(archive):
        with zipfile.ZipFile(archive) as package:
            item, = [x for x in package.namelist() if Path(x).name == binary]
            (prefix / binary).write_bytes(package.read(item))
        return
    with tarfile.open(archive, "r|*") as package:
        for item in package:
            if not item.isfile():
                continue
            parts = Path(item.name).parts
            if binary:
                if parts[-1] != binary:
                    continue
                dest = prefix / binary
            else:
                # Rust dist archives have a release and a component directory.
                if len(parts) < 4 or parts[2] not in ("bin", "lib", "libexec", "share", "etc"):
                    continue
                dest = prefix.joinpath(*parts[2:])
            if not dest.resolve().is_relative_to(prefix):
                raise ValueError("Archive path escapes tool directory")
            dest.parent.mkdir(parents=True, exist_ok=True)
            with package.extractfile(item) as src, dest.open("wb") as out:
                shutil.copyfileobj(src, out)
            if item.mode & 0o111 or binary:
                dest.chmod(0o755)


def matches(path, version, env=None):
    try:
        result = subprocess.check_output([path, "--version"], env=env, text=True,
                                         stderr=subprocess.DEVNULL, timeout=15)
    except (OSError, subprocess.SubprocessError):
        return False
    return result.split()[:2] == version.split()


def install_tool(stage, target):
    # Windows can briefly keep a validated executable open after the version probe.
    for delay in (0.1, 0.2, 0.4, 0.8, 1.6):
        try:
            return stage.rename(target)
        except OSError as error:
            if getattr(error, "winerror", None) not in (5, 32, 33) or target.exists():
                raise
            time.sleep(delay)
    return stage.rename(target)


def provision(name, urls, valid, binary=None):
    target = BUILD / "tools" / name
    if target.exists():
        if not valid(target):
            raise ValueError(f"Invalid local tool directory: {target}")
        return target
    with tempfile.TemporaryDirectory(dir=BUILD / "tmp") as tmp:
        stage = Path(tmp) / "tool"
        stage.mkdir()
        for url, digest in urls:
            archive = download(url, digest, tmp)
            unpack(archive, stage, binary)
            archive.unlink()
        if not valid(stage):
            raise ValueError(f"Incomplete or incompatible tools: {name}")
        install_tool(stage, target)
    return target


def rust(triple, env, force):
    version = PINS["rust"]

    def valid(prefix):
        tools = prefix / "bin"
        return (matches(tools / ("rustc" + EXE), "rustc " + version, env)
                and matches(tools / ("cargo" + EXE), "cargo " + version, env)
                and matches(tools / ("rustfmt" + EXE), "rustfmt " + PINS["rustfmt"], env)
                and matches(tools / ("clippy-driver" + EXE), "clippy " + PINS["clippy"], env)
                and all((tools / (tool + EXE)).is_file()
                        for tool in ("cargo-fmt", "cargo-clippy", "rustdoc"))
                and any((prefix / "lib/rustlib" / triple / "lib").glob("libstd-*.rlib")))

    if not force:
        home = Path(os.environ.get("RUSTUP_HOME", Path.home() / ".rustup"))
        candidates = [home / "toolchains" / f"{v}-{triple}" for v in (version, "stable")]
        compiler = shutil.which("rustc")
        if compiler:
            # Skip rustup proxies. Invoking them can update the user's toolchain.
            direct = Path(compiler).absolute().parent
            if not (direct / ("rustup" + EXE)).exists():
                candidates.append(direct.parent)
        for prefix in candidates:
            if valid(prefix):
                return prefix / "bin"

    base = f"https://static.rust-lang.org/dist/{PINS['date']}"
    urls = [(f"{base}/{key}-{version}-{triple}.tar.xz", PINS[triple][key])
            for key in ("rustc", "rust-std", "cargo", "clippy", "rustfmt")]
    return provision(f"rust-{version}-{triple}", urls, valid) / "bin"


def checker(key, triple, env, force):
    version = PINS[key]
    name = f"cargo-{key}"
    binary = name + EXE
    expected = f"{name} {version}"
    installed = shutil.which(binary)
    if not force and installed and matches(installed, expected, env):
        return Path(installed).absolute()
    if key == "deny":
        target = triple.replace("gnu", "musl")
        url = (f"https://github.com/EmbarkStudios/cargo-deny/releases/download/"
               f"{version}/{name}-{version}-{target}.tar.gz")
    else:
        ext = "zip" if EXE else "tgz"
        url = (f"https://github.com/rustsec/rustsec/releases/download/"
               f"{name}/v{version}/{name}-{triple}-v{version}.{ext}")
    folder = provision(f"{name}-{version}-{triple}", [(url, PINS[triple][key])],
                       lambda path: matches(path / binary, expected, env), binary)
    return folder / binary


def monitor(triple, env, force):
    """Locate a matching isolated psutil or stage the pinned native wheel."""
    import sys
    version = PINS["psutil"]

    def valid(prefix):
        probe = ("import sys; "
                 "sys.path[:0] = sys.argv[2:]; "
                 "import psutil; "
                 "sys.exit(psutil.__version__ != sys.argv[1])")
        return subprocess.run([sys.executable, "-I", "-B", "-c", probe, version,
                               *([prefix] if prefix else [])], env=env, timeout=15,
                              stderr=subprocess.DEVNULL).returncode == 0

    if not force and valid(None):
        return ""
    name = f"psutil-{version}-{triple}"
    target = BUILD / "tools" / name
    if not target.exists():
        with tempfile.TemporaryDirectory(dir=BUILD / "tmp") as tmp:
            archive = download(*PINS[triple]["psutil"], tmp)
            stage = Path(tmp) / "wheel"
            with zipfile.ZipFile(archive) as wheel:
                wheel.extractall(stage)
            if not (stage / "psutil/__init__.py").is_file() or not valid(stage):
                raise ValueError(f"Incompatible {name} wheel. Use standard CPython")
            install_tool(stage, target)
    if not (target / "psutil/__init__.py").is_file() or not valid(target):
        raise ValueError(f"Invalid local tool directory: {target}")
    return str(target)
