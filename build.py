"""Local and CI entry point for the YiwoCode workspace."""

import argparse
import hashlib
import json
import os
import re
from pathlib import Path
import shutil
import subprocess
import sys
import tempfile
import time

if sys.version_info < (3, 9):
    sys.exit("Python 3.9 or newer is required to run build.py")

sys.dont_write_bytecode = True
from tools import bootstrap, packages, web
from tools.bootstrap import BUILD, ROOT


def execute(env, *args, capture=False):
    result = subprocess.run(args, cwd=ROOT, env=env, check=True, timeout=900,
                            stdout=subprocess.PIPE if capture else None)
    return result.stdout


def layout(env):
    def git(*args):
        return execute(env, "git", *args, capture=True)

    ignore = git("check-ignore", "-v", "build/tools/probe")
    if b":/build/\t" not in ignore or git("ls-files", "--", "build/"):
        raise ValueError("Root build/ must be ignored and untracked")
    files = git("ls-files", "-z", "--cached", "--others", "--exclude-standard")
    for path in files.split(b"\0"):
        if path.split(b"/")[-1] == b"mod.rs" and not path.startswith(b"vendor/"):
            raise ValueError(f"Forbidden module layout: {os.fsdecode(path)}")
    license_text = (ROOT / "LICENSE").read_text(encoding="utf-8")
    if hashlib.sha256(license_text.encode()).hexdigest() != (
            "cfc7749b96f63bd31c3c42b5c471bf756814053e847c10f3eb003417bc523d30"):
        raise ValueError("Expected the Apache-2.0 license")
    return git("status", "--porcelain", "-z", "--untracked-files=all")


def host_state():
    """Detect installs and configuration changes in common user tool locations."""
    home = Path.home()
    cargo = Path(os.environ.get("CARGO_HOME", home / ".cargo"))
    rustup = Path(os.environ.get("RUSTUP_HOME", home / ".rustup"))
    paths = [home / name for name in (".profile", ".bashrc", ".zshrc", ".gitconfig")]
    paths.extend(home / name for name in (".npm", ".npmrc", ".pnpm-store",
                                          ".cache/pnpm", ".local/share/pnpm",
                                          ".cache/ms-playwright", ".config/pnpm"))
    paths.extend([cargo, cargo / "config.toml", cargo / "registry", rustup,
                  rustup / "settings.toml", home / ".cargo", home / ".rustup"])
    for folder in (cargo / "bin", rustup / "toolchains", home / ".local/bin"):
        if folder.is_dir():
            paths.extend(folder.iterdir())
    return {p: (p.lstat().st_size, p.lstat().st_mtime_ns) for p in paths if p.exists()}


def disk():
    totals = {}
    seen = set()
    for root, _, files in os.walk(BUILD):
        for name in files:
            path = Path(root) / name
            info = path.lstat()
            key = (info.st_dev, info.st_ino)
            if key not in seen:
                seen.add(key)
                group = path.relative_to(BUILD).parts[0]
                totals[group] = totals.get(group, 0) + getattr(
                    info, "st_blocks", (info.st_size + 511) // 512) * 512
    return totals


def source_tree(env):
    # Include reviewed index changes for pre-commit verification. Never label
    # untracked or unstaged source as belonging to the index.
    execute(env, "git", "diff", "--quiet", "--")
    if execute(env, "git", "ls-files", "--others", "--exclude=/build/", "--exclude=/docs/",
               "--exclude=/pages/", capture=True):
        raise ValueError("Untracked files in package source")
    return execute(env, "git", "write-tree", capture=True).decode("ascii").strip()


def summarize(task, command, reports):
    """Keep verbose local checks available without streaming private tool output."""
    bootstrap.reject_links(reports.parent)
    bootstrap.reject_links(reports)
    reports.mkdir(parents=True, exist_ok=True)
    with tempfile.NamedTemporaryFile(dir=reports, prefix=task + "-", suffix=".log",
                                     delete=False) as log:
        print(f"Running {task}. Local output in {log.name}", flush=True)
        result = subprocess.run(command, stdout=log, stderr=subprocess.STDOUT)
    if result.returncode:
        # Show only test locations from known formats, never arbitrary diagnostic lines.
        locations = set()
        with open(log.name, "rb") as stream:
            while chunk := stream.readline(8192):
                match = re.match(rb" *(?:[0-9]+\) )?((?:e2e|src|integration)/[\w./-]+:[0-9]+:[0-9]+)", chunk)
                if match:
                    locations.add(match[1].decode("ascii"))
                    if len(locations) == 8:
                        break
        if locations:
            print("Check locations", *sorted(locations))
        print(f"{task} failed (exit {result.returncode}). Inspect {log.name} or rerun with --verbose.")
    else:
        print(f"{task} passed.")
    return result.returncode


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("task", choices=("web", "rpi-probe", "build", "check", "package", "ci", "perf", "sign-test"))
    parser.add_argument("--provision", action="store_true",
                        help="Use only project-local build and check tools")
    parser.add_argument("--release-version")
    parser.add_argument("--product-commit")
    parser.add_argument("--inventory-sha256")
    parser.add_argument("--verbose", action="store_true", help="Stream local check and web output")
    args = parser.parse_args()
    if args.task != "sign-test" and any((args.release_version, args.product_commit, args.inventory_sha256)):
        parser.error("Release selection is only supported by sign-test")
    if args.task in ("web", "check") and not args.verbose and not os.environ.get("CI"):
        command = [sys.executable, "-B", str(Path(__file__).resolve()), *sys.argv[1:], "--verbose"]
        sys.exit(summarize(args.task, command, BUILD / "reports"))
    triple = bootstrap.host()
    print(f"Building for {triple}", flush=True)
    start = time.monotonic()
    external = host_state()
    env = bootstrap.environment(BUILD)
    if args.task == "sign-test":
        from tools import signing
        before = layout(env)
        signing.rehearse(env, execute, args.release_version, args.product_commit, args.inventory_sha256)
        if layout(env) != before or host_state() != external:
            raise ValueError("Test signing changed the checkout or host settings")
        return
    previous = disk()
    if args.task != "web" and os.name != "nt" and not shutil.which("cc"):
        raise ValueError(f"Missing host C linker (cc) for {triple}, no local SDK available")
    before = layout(env)
    report = BUILD / "reports"
    report.mkdir(exist_ok=True)

    def record(phase):
        nonlocal start, previous
        elapsed = time.monotonic() - start
        sizes = disk()
        sample = dict(phase=phase, host=triple, seconds=round(elapsed, 3),
                      bytes=sizes, delta=sum(sizes.values()) - sum(previous.values()),
                      free=shutil.disk_usage(BUILD).free)
        line = json.dumps(sample)
        print(line, flush=True)
        with (report / "disk.jsonl").open("a", encoding="utf-8") as stream:
            print(line, file=stream)
        previous, start = sizes, time.monotonic()

    packaging = args.task in ("package", "ci")
    if packaging:
        tree = source_tree(env)
    notices = web.build(triple, env, args.provision, checks=args.task in ("web", "check", "ci"),
                        collect=packages.web_notices if packaging else None)
    record("web")
    if host_state() != external or layout(env) != before:
        raise ValueError("Web build changed the checkout or host settings")
    if args.task == "web":
        return
    env["YIWOCODE_EMBED_WEB"] = "1"
    tools = bootstrap.rust(triple, env, args.provision)
    env["PATH"] = str(tools) + os.pathsep + env["PATH"]
    env["RUSTC"] = str(tools / ("rustc" + bootstrap.EXE))
    env["RUSTDOC"] = str(tools / ("rustdoc" + bootstrap.EXE))
    origin = "project" if tools.is_relative_to(BUILD) else "host"
    print("Rust", bootstrap.PINS["rust"], origin, flush=True)

    def cargo(*cmd, capture=False):
        cargo_env = bootstrap.cargo_environment(triple, env)
        return execute(cargo_env, tools / ("cargo" + bootstrap.EXE), *cmd, capture=capture)

    metadata = json.loads(cargo("metadata", "--locked", "--format-version", "1",
                                "--no-deps", capture=True))
    for key in ("target_directory", "build_directory"):
        if Path(metadata[key]).resolve() != BUILD / "target":
            raise ValueError(f"Unexpected Cargo {key}")
    if any(p["license"] != "Apache-2.0" or p["edition"] != "2024"
           for p in metadata["packages"]):
        raise ValueError("Check workspace licenses and editions")
    cargo("fetch", "--locked", "--target", triple)
    record("bootstrap")
    if args.task == "rpi-probe":
        if not sys.platform.startswith("linux"):
            raise ValueError("The isolated RPi test peer requires Linux")
        output = BUILD / "target" / "rpi-acceptance"
        options = ("--locked", "--workspace", "--target", triple, "--target-dir", output,
                   "--features", "yiwocode-server/rpi-acceptance")
        cargo("clippy", *options, "--all-targets", "--", "-D", "warnings")
        cargo("build", *options, "--release")
        execute(env, sys.executable, "-B", "tools/test_probe.py", output / triple / "release" / "yiwocoded")
        execute(env, sys.executable,"-B","-m","tools.test_probe_handoff",output / triple / "release" / "yiwocoded")
        record("rpi-probe")
    if args.task in ("build", "ci"):
        cargo("build", "--locked", "--workspace", "--target", triple)
        record("build")
    if args.task == "ci":
        cargo("build", "--locked", "--workspace", "--target", triple)
        record("rebuild")
    if args.task in ("check", "ci"):
        execute(env, sys.executable, "-B", "-m", "unittest", "tools.test_builder",
                "tools.test_performance", "tools.test_packages", "tools.test_signing",
                "tools.test_install", "tools.test_upgrade")
        cargo("fmt", "--all", "--", "--check")
        cargo("clippy", "--locked", "--workspace", "--all-targets",
              "--target", triple, "--", "-D", "warnings")
        record("lint")
        cargo("test", "--locked", "--workspace", "--target", triple)
        if args.task == "check":
            cargo("build", "--locked", "--bins", "--target", triple)
        server = BUILD / "target" / triple / "debug" / ("yiwocoded" + bootstrap.EXE)
        # PTY fixtures use literal English keys unless a case selects a locale.
        env.update(YIWO_LOCALE="en", YIWO_THEME="system")
        execute(env, sys.executable, "-B", "tools/test_server.py", server)
        execute(env, sys.executable, "-B", "tools/test_http.py", server)
        # Windows can create compatibility junctions in the earlier test profile.
        browser_args = ["--fresh-workspace"] if os.name == "nt" else []
        if os.name == "nt" or sys.platform == "darwin":
            # Exercise login independently of Git and other integration fixtures.
            execute(env, sys.executable, "-B", "-m", "tools.test_browser", *browser_args, server,
                    "BrowserTests.sign_in")
        execute(env, sys.executable, "-B", "tools/test_cli_auth.py", server)
        execute(env, sys.executable, "-B", "tools/test_connections.py", server.with_name("yiwo" + bootstrap.EXE))
        try:
            execute(env, sys.executable, "-B", "-m", "tools.test_browser", *browser_args, server)
        except subprocess.CalledProcessError:
            if os.name == "nt":
                execute(env, sys.executable, "-B", "tools/test_projects.py", server,
                        "ProjectTests.test_git_index_selection", "ProjectTests.test_git_guarded_commit")
            raise
        execute(env, sys.executable, "-B", "tools/test_projects.py", server)
        execute(env, sys.executable, "-B", "tools/test_socket.py", server)
        execute(env, sys.executable, "-B", "tools/test_subscriptions.py", server)
        execute(env, sys.executable, "-B", "tools/test_backup.py", server)
        execute(env, sys.executable, "-B", "tools/test_restore.py", server)
        execute(env, sys.executable, "-B", "tools/test_operations.py", server)
        execute(env, sys.executable, "-B", "tools/test_retention.py", server)
        execute(env, sys.executable, "-B", "tools/test_administration.py", server)
        execute(env, sys.executable, "-B", "tools/test_mock.py", server)
        execute(env, sys.executable, "-B", "tools/test_admin.py", server.with_name("yiwo" + bootstrap.EXE))
        execute(env, sys.executable, "-B", "tools/test_session_client.py", server)
        execute(env, sys.executable, "-B", "tools/test_scripts.py", server)
        execute(env, sys.executable, "-B", "tools/test_terminal.py", server)
        execute(env, sys.executable, "-B", "-m", "tools.test_continuity", server)
        record("test")
        cargo("tree", "--locked", "-d")
        cargo("tree", "--locked", "-e", "features")
        deny = bootstrap.checker("deny", triple, env, args.provision)
        audit = bootstrap.checker("audit", triple, env, args.provision)
        execute(env, deny, "--locked", "check", "bans", "licenses", "sources")
        execute(env, audit, "audit", "--db", BUILD / "cache/advisory-db")
        record("dependencies")
    if args.task in ("package", "ci", "perf"):
        if packaging:
            env["CARGO_ENCODED_RUSTFLAGS"] = f"--remap-path-prefix={ROOT}=/yiwocode"
        cargo("build", "--release", "--locked", "--workspace", "--target", triple)
        if packaging:
            resolved = json.loads(cargo("metadata", "--locked", "--format-version", "1",
                                        "--filter-platform", triple, capture=True))
            if source_tree(env) != tree:
                raise ValueError("Package source changed during the build")
            packages.package(triple, tree, resolved, notices)
        record("release" if args.task == "perf" else "package")
    if args.task in ("ci", "perf"):
        mode = "smoke" if args.task == "ci" else "baseline"
        monitor = bootstrap.monitor(triple, env, args.provision)
        revision = execute(env, "git", "rev-parse", "HEAD", capture=True).decode().strip()
        subprocess.run([sys.executable, "-I", "-B", "tools/performance.py", monitor, mode,
                        triple, bootstrap.PINS["rust"], revision + ("-dirty" if before else "")],
                       env=env, cwd=ROOT, check=True)
        record(mode)
    if host_state() != external:
        raise ValueError("Host tools or configuration changed during the build")
    if layout(env) != before:
        raise ValueError("Source checkout changed during the build")


if __name__ == "__main__":
    try:
        main()
    except (ValueError, OSError, subprocess.SubprocessError) as error:
        sys.exit(f"Build failed on {sys.platform}: {error}")
