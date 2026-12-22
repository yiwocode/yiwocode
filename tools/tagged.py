"""Check the release tag before building or choosing artifact paths."""

import json
import os
from pathlib import Path
import re
import subprocess
import tomllib

from tools import bootstrap, bundle, packages, verification


def validate(ref, rust, web):
    number = r"(?:0|[1-9][0-9]{0,8})"
    if (not re.fullmatch(rf"{number}\.{number}\.{number}(?:-rc\.[1-9][0-9]{{0,8}})?", rust)
            or ref != "refs/tags/v" + rust or web != rust):
        raise ValueError("Expected a version tag matching both Rust and Web sources")
    return rust


def inspect(directory, version, target, tree):
    data = json.loads(verification.read(directory / "packages.json", 65536))
    if (data["version"], data["target"], data["tree"]) != (version, target, tree):
        raise ValueError("Wrong tagged package inventory")
    names = {f"{name}-{version}-{target}.zip": name for name in ("yiwo", "yiwocoded")}
    files = {k: verification.read(directory / k, verification.MAX_PACKAGE) for k in names}
    if (set(p.name for p in directory.iterdir()) != {*names, "packages.json"}
            or data.pop("packages") != {k: packages.identity(v) for k, v in files.items()}):
        raise ValueError("Unexpected tag package set")
    return data, {names[k]: v for k, v in files.items()}


def main():
    def git(*args):
        return subprocess.check_output(["git", *args], timeout=30).decode("ascii").strip()

    if git("status", "--porcelain") or git("rev-parse", "HEAD") != os.environ["GITHUB_SHA"]:
        raise ValueError("Expected a clean checkout at the tagged commit")
    tree = git("rev-parse", "HEAD^{tree}")
    rust = tomllib.loads(Path("Cargo.toml").read_text(encoding="utf-8"))["workspace"]["package"]
    web = json.loads(Path("clients/web/package.json").read_bytes())
    version = validate(os.environ["GITHUB_REF"], rust["version"], web["version"])
    target = bootstrap.host()
    directory = Path("build/dist") / target / version / tree
    if os.environ["TAG_STAGE"] == "retain":
        info, files = inspect(directory, version, target, tree)
        filename, payload = bundle.combine(info, files, os.environ["GITHUB_SHA"])
        output = Path("build") / "bundles" / tree / filename
        output.parent.mkdir(parents=True, exist_ok=True)
        with output.open("xb") as dest:
            dest.write(payload)
        print("Distribution", filename, packages.identity(payload))
        with open(os.environ["GITHUB_OUTPUT"], "a", encoding="utf-8") as handle:
            print("archive=" + output.as_posix(), file=handle)
    else:
        with open(os.environ["GITHUB_OUTPUT"], "a", encoding="utf-8") as handle:
            print("rc=" + str("-rc." in version).lower(), file=handle)
    print("Tag source verified", version, target, tree)


if __name__ == "__main__":
    main()
