"""Turn a checked pair into one portable archive with a versioned root."""

import gzip
import io
import re
import tarfile
import zipfile

from tools import packages

TARGETS = {
    "x86_64-unknown-linux-gnu": "linux-x64",
    "aarch64-unknown-linux-gnu": "linux-arm64",
    "aarch64-apple-darwin": "macos-arm64",
    "x86_64-pc-windows-msvc": "windows-x64",
}


def combine(info, pair, commit):
    """Use the original binaries verbatim. Rebuild and compare every input ZIP."""
    version = info["version"]
    if (not re.fullmatch(r"[0-9]+\.[0-9]+\.[0-9]+(?:-rc\.[0-9]+)?", version)
            or not re.fullmatch("[a-f0-9]{40}", commit) or info["embeddedWeb"] is not True
            or set(pair) != {"yiwo", "yiwocoded"}):
        raise ValueError("Unexpected distribution inputs")
    platform = TARGETS[info["target"]]
    windows = platform == "windows-x64"
    folder = f"yiwocode-{version}-{platform}"
    files = {}
    for name, payload in pair.items():
        program = name + (".exe" if windows else "")
        with zipfile.ZipFile(io.BytesIO(payload)) as source:
            if (len(source.filelist) != 4 or any(e.compress_type != zipfile.ZIP_STORED
                    or e.file_size > len(payload) for e in source.infolist())):
                raise ValueError("Unexpected build archive")
            files[program] = source.read(program)
            for key in ("LICENSE", "THIRD-PARTY.txt"):
                data = source.read(key)
                if files.setdefault(key, data) != data:
                    raise ValueError("Mismatched package notices")
        packages.verify(payload, packages.archive(program, files[program], files["LICENSE"],
                                                   files["THIRD-PARTY.txt"], info))
    files["inventory.json"] = packages.encode(dict(info, commit=commit, files={
        k: packages.identity(v) for k, v in files.items()}))
    out = io.BytesIO()
    if windows:
        with zipfile.ZipFile(out, "w") as dest:
            for key, value in sorted(files.items()):
                entry = zipfile.ZipInfo(folder + "/" + key)
                entry.create_system = 3
                entry.external_attr = 0o100644 << 16
                dest.writestr(entry, value, compress_type=zipfile.ZIP_DEFLATED, compresslevel=6)
        return folder + ".zip", out.getvalue()
    with gzip.GzipFile(fileobj=out, mode="wb", mtime=0, compresslevel=6) as stream:
        with tarfile.open(fileobj=stream, mode="w", format=tarfile.USTAR_FORMAT) as dest:
            for key, value in sorted(files.items()):
                entry = tarfile.TarInfo(folder + "/" + key)
                entry.mode = 0o755 if key in pair else 0o644
                entry.size = len(value)
                dest.addfile(entry, io.BytesIO(value))
    return folder + ".tar.gz", out.getvalue()
