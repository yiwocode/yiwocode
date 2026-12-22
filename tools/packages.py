"""Reconstruct the exact unsigned, host-specific archives from a reviewed source tree."""

import hashlib
import io
import json
from pathlib import Path
import re
import tempfile
import zipfile

from tools import bootstrap as boot, web

PRIVATE = re.compile(
    rb"-----BEGIN [A-Z0-9 ]*PRIVATE KEY-----|gh[pousr]_[A-Za-z0-9]{36}|"
    rb"sk-[A-Za-z0-9_-]{20,}|AIza[A-Za-z0-9_-]{35}|github_pat_[A-Za-z0-9_]{40,}|"
    rb'(?i:"(?:access_?token|refresh_?token|setup_?token|api_?key|password)"\s*:\s*"[^"]{8,}")'
)


def identity(data):
    return {"bytes": len(data), "sha256": hashlib.sha256(data).hexdigest()}


def encode(value):
    return (json.dumps(value, sort_keys=True, indent=2) + "\n").encode()


def archive(name, binary, license_text, notices, provenance):
    if name not in {"yiwo", "yiwocoded", "yiwo.exe", "yiwocoded.exe"}:
        raise ValueError("Unexpected product executable")
    files = {name: binary, "LICENSE": license_text, "THIRD-PARTY.txt": notices}
    files["inventory.json"] = encode(dict(provenance, files={
        path: identity(data) for path, data in files.items()
    }))
    out = io.BytesIO()
    with zipfile.ZipFile(out, "w") as package:
        for path, data in sorted(files.items()):
            if not data or PRIVATE.search(data):
                raise ValueError("Empty payload or suspected credential material")
            entry = zipfile.ZipInfo(path)
            entry.create_system = 3
            entry.external_attr = (0o100755 if path == name else 0o100644) << 16
            package.writestr(entry, data)
    return out.getvalue()


def verify(actual, expected):
    # Compare to the complete canonical archive, including headers, modes and order.
    # Do not extract or trust an inventory supplied by an archive under test.
    if actual != expected:
        raise ValueError("Package does not match the trusted build")


def notice(label, terms, files):
    if not terms or not files:
        raise ValueError(f"Missing license or notice for {label}")
    parts = [f"\n=== {label} ({terms}) ===\n".encode()]
    for name, path in sorted(files.items()):
        boot.reject_links(path)
        data = path.read_bytes()
        if not data.strip():
            raise ValueError(f"Empty notice for {label}")
        parts.extend([f"\n--- {name} ---\n".encode(), data, b"\n"])
    return b"".join(parts)


def rust_notices(metadata):
    # Both binaries use the server crate. Include build dependencies conservatively.
    graph = {node["id"]: node["deps"] for node in metadata["resolve"]["nodes"]}
    packages = {p["id"]: p for p in metadata["packages"]}
    seen, records = set(), {}
    todo = [p["id"] for p in packages.values() if p["name"] == "yiwocode-server"]
    while todo:
        key = todo.pop()
        if key in seen:
            continue
        seen.add(key)
        todo.extend(d["pkg"] for d in graph[key]
                    if any(k["kind"] != "dev" for k in d["dep_kinds"]))
        p = packages[key]
        if key in metadata["workspace_members"]:
            continue
        root = Path(p["manifest_path"]).parent
        if not root.resolve().is_relative_to(boot.BUILD / "cache/cargo/registry/src"):
            raise ValueError("Unexpected third-party source")
        files = {f.name: f for f in root.iterdir() if f.is_file() and
                 f.name.lower().startswith(("license", "licence", "notice", "copying", "copyright"))}
        for f in (root / "LICENSES").glob("*.txt"):
            files[f.relative_to(root).as_posix()] = f
        bundled = {
            "aws-lc-sys": ("aws-lc/LICENSE", "aws-lc/third_party/fiat/LICENSE"),
            "ring": ("third_party/fiat/LICENSE", "src/polyfill/once_cell/LICENSE-APACHE",
                     "src/polyfill/once_cell/LICENSE-MIT"),
            "tracing-core": ("src/spin/LICENSE",),
        }
        for path in bundled.get(p["name"], ()):
            files[path] = root / path
        if (p["name"], p["version"], p["license"]) == ("windows-permissions", "0.2.4", "MIT"):
            files["MIT"] = Path(__file__).with_name("windows-permissions-0.2.4.txt")
        # The impl subcrate omits the workspace license from its published archive.
        # Upstream rusticata/asn1-rs at a20e5f7319c896737ad0f2557037817b91ad854f, LICENSE-MIT.
        if (p["name"], p["version"], p["license"]) == ("asn1-rs-impl", "0.2.0", "MIT/Apache-2.0"):
            files["MIT"] = Path(__file__).with_name("asn1-rs-impl-0.2.0.txt")
        label = f"Rust {p['name']} {p['version']}"
        records[label] = notice(label, p["license"], files)
    if not records:
        raise ValueError("Missing Rust notices")
    return b"".join(records[k] for k in sorted(records))


def web_notices(work):
    # Resolve production dependencies in the frozen pnpm workspace before cleanup.
    records = {}
    todo = [(work, dep) for dep in json.loads((work / "package.json").read_bytes())["dependencies"]]
    while todo:
        parent, dep = todo.pop()
        root = (parent / dep if parent != work else work / "node_modules" / dep).resolve()
        if not root.is_relative_to(work / "node_modules"):
            raise ValueError("Unexpected Web dependency source")
        info = json.loads((root / "package.json").read_bytes())
        if info["name"] != dep:
            raise ValueError("Unexpected Web dependency name")
        label = f"Web {dep} {info['version']}"
        if label in records:
            continue
        records[label] = notice(label, info["license"], {"LICENSE": root / "LICENSE"})
        todo.extend((root.parent, child) for child in info.get("dependencies", {}))
    if not records:
        raise ValueError("Missing Web notices")
    # Generated helpers (including the module preload polyfill) ship in app.js.
    vite = (work / "node_modules/vite").resolve()
    for root, filename in ((vite, "LICENSE.md"), (vite.parent / "rolldown", "LICENSE")):
        if not root.resolve().is_relative_to(work / "node_modules"):
            raise ValueError("Unexpected bundler source")
        info = json.loads((root / "package.json").read_bytes())
        label = f"Web {info['name']} {info['version']}"
        records[label] = notice(label, info["license"], {filename: root / filename})
    return b"".join(records[k] for k in sorted(records))


def package(triple, tree, metadata, browser):
    versions = {p["version"] for p in metadata["packages"]
                if p["id"] in metadata["workspace_members"]}
    version, = versions
    dist = boot.BUILD / "web/dist"
    assets = web.inventory(dist, version, sealed=True)
    if (dist / "inventory.txt").read_bytes() != assets.encode("ascii"):
        raise ValueError("Web inventory changed")
    locks = ("Cargo.lock", "clients/web/pnpm-lock.yaml", "tools/versions.json", "tools/web-pins.json")
    inputs = dict(version=version, target=triple, tree=tree, rust=boot.PINS["rust"],
                  profile="release", embeddedWeb=True, web=assets.splitlines(),
                  locks={p: identity((boot.ROOT / p).read_bytes()) for p in locks})
    license_text = (boot.ROOT / "LICENSE").read_bytes()
    # The CLI also links server code for local maintenance.
    if not browser:
        raise ValueError("Missing browser notices")
    notices = rust_notices(metadata) + browser
    folder = boot.BUILD / "dist" / triple / version
    folder.mkdir(parents=True, exist_ok=True)
    output = folder / tree
    with tempfile.TemporaryDirectory(dir=folder) as tmp:
        stage = Path(tmp) / "candidate"
        stage.mkdir()
        entries = {}
        for product in ("yiwo", "yiwocoded"):
            name = product + boot.EXE
            binary = boot.BUILD / "target" / triple / "release" / name
            boot.reject_links(binary)
            data = archive(name, binary.read_bytes(), license_text, notices, inputs)
            filename = f"{product}-{version}-{triple}.zip"
            (stage / filename).write_bytes(data)
            verify((stage / filename).read_bytes(), data)
            entries[filename] = identity(data)
        (stage / "packages.json").write_bytes(encode(dict(inputs, packages=entries)))
        if output.exists():
            if sorted(p.name for p in output.iterdir()) != sorted(p.name for p in stage.iterdir()):
                raise ValueError("Unexpected candidate files")
            for path in stage.iterdir():
                verify((output / path.name).read_bytes(), path.read_bytes())
        else:
            stage.rename(output)
    print("Verified unsigned packages", output.relative_to(boot.ROOT), flush=True)
