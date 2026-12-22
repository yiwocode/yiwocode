"""Publish the exact four raw archives from a successful official RC tag build."""

import hashlib
import json
import os
from pathlib import Path
import re
import subprocess
import tempfile

REPO = "yiwocode/yiwocode"


def require(condition):
    if not condition:
        raise ValueError("RC publication stopped on a source, inventory or release conflict")


def digest(data):
    return hashlib.sha256(data).hexdigest()


def gh(*args):
    return subprocess.check_output(["gh", *args], timeout=240)


def api(path, *args):
    return json.loads(gh("api", f"repos/{REPO}/{path}", *args))


def names(tag):
    return {f"yiwocode-{tag[1:]}-{suffix}" for suffix in (
        "linux-x64.tar.gz", "linux-arm64.tar.gz", "macos-arm64.tar.gz", "windows-x64.zip")}


def source(run, run_id):
    tag = run["head_branch"]
    sha = run["head_sha"]
    number = r"(?:0|[1-9][0-9]{0,8})"
    require(run["id"] == run_id and run["event"] == "push"
            and run["head_repository"]["full_name"] == run["repository"]["full_name"] == REPO
            and run["path"] == ".github/workflows/tag.yml"
            and run["status"] == "completed" and run["conclusion"] == "success"
            and re.fullmatch(rf"v{number}\.{number}\.{number}-rc\.[1-9][0-9]{{0,8}}", tag)
            and re.fullmatch("[a-f0-9]{40}", sha))
    return tag, sha


def check_tag(tag, sha):
    ref = api(f"git/ref/tags/{tag}")["object"]
    require(ref["type"] == "commit" and ref["sha"] == sha)


def inventory(tag, sha, run_id, records):
    require(len(records) == 4 and {a["name"] for a in records} == names(tag))
    expected = {}
    for asset in records:
        require(not asset["expired"] and asset["workflow_run"]["id"] == run_id
                and asset["workflow_run"]["head_sha"] == sha and type(asset["id"]) is int
                and 0 < asset["size_in_bytes"] <= 128 * 1024 * 1024
                and re.fullmatch("sha256:[a-f0-9]{64}", asset["digest"]))
        expected[asset["name"]] = (asset["size_in_bytes"], asset["digest"])
    return expected


def collect(run_id, directory):
    path = f"actions/runs/{run_id}"
    tag, sha = source(api(path), run_id)
    check_tag(tag, sha)
    require(api(f"compare/{sha}...main?per_page=1")["status"] in ("ahead", "identical"))
    jobs = api(path + "/jobs")
    require(jobs["total_count"] == 4 and all(j["conclusion"] == "success" for j in jobs["jobs"])
            and {j["name"] for j in jobs["jobs"]} == {
                f"build ({os_name})" for os_name in ("ubuntu-24.04", "ubuntu-24.04-arm", "macos-15", "windows-2025")})
    assets = api(path + "/artifacts")
    require(assets["total_count"] == 4)
    expected = inventory(tag, sha, run_id, assets["artifacts"])
    for item in assets["artifacts"]:
        # The zip API returns the original bytes for archive:false. Never unpack or run them.
        data = gh("api", f'repos/{REPO}/actions/artifacts/{item["id"]}/zip')
        name = item["name"]
        require((len(data), "sha256:" + digest(data)) == expected[name])
        (directory / name).write_bytes(data)
        print("Verified", name, *expected[name], flush=True)
    return tag, sha, expected


def lookup(tag):
    releases = api("releases?per_page=100", "--paginate", "--slurp")
    matches = [r for page in releases for r in page if r["tag_name"] == tag]
    require(len(matches) <= 1)
    return matches[0] if matches else None


def verify(release, tag, expected, *, draft):
    require(release and release["tag_name"] == tag and release["prerelease"] and release["draft"] == draft)
    assets = release["assets"]
    require(len(assets) == 4 and all(a["state"] == "uploaded" for a in assets)
            and {a["name"]: (a["size"], a["digest"]) for a in assets} == expected)


def refresh_rc1(release, tag, sha, run_id, expected, directory):
    # One authorized refresh. Accept only the four audited prior assets or bytes
    # from this exact build. Never clear a release or clobber a name on conflict.
    old = {
        "linux-arm64.tar.gz": (919501720, "3173902c9570ee45bce9c5e605f3e1ed0f3c4407dff1eaaaced1625c2892e24c"),
        "linux-x64.tar.gz": (919501785, "103d64349730b0f5618ece5e043c66c5b2891c873a0a79a5cdf4c8154205f498"),
        "macos-arm64.tar.gz": (919501792, "6fe89d11be4195127957b5a56dc827f7a5f777816960db8de3e6f28f028fa02b"),
        "windows-x64.zip": (919501802, "800147b5f2f59a431a1d31893f16c5cb35656897af55d057735a6e303464c106"),
    }
    prior = {"yiwocode-0.1.0-rc.1-" + name: (identifier, "sha256:" + checksum)
             for name, (identifier, checksum) in old.items()}
    # The publisher repair follows the successfully built, frozen package commit.
    require(tag == "v0.1.0-rc.1" and run_id == 51015792882
            and sha == "1931350606a51fbe636eb0b0b4463405ba4db9aa"
            and set(expected) == set(prior))
    header = f"RC1 refresh from {sha} via [Tagged packages {run_id}](https://github.com/{REPO}/actions/runs/{run_id})."
    pending = header + "\n\nInstallation paused while the four test archives are being replaced."
    notes = header + "\n\n" + Path(".github/releases/v0.1.0-rc.1.md").read_text(encoding="utf-8").strip()

    def inspect(current):
        require(current and current["id"] == 492245438 and current["tag_name"] == tag
                and not current["immutable"] and current["prerelease"])
        body = current["body"].replace("\r", "").strip()
        assets = {item["name"]: item for item in current["assets"]}
        require(len(assets) == len(current["assets"]) and assets.keys() <= prior.keys())
        require(current["draft"] is (body != notes))
        if body == notes:
            verify(current, tag, expected, draft=False)
        elif body != pending:
            require(digest(body.encode()) == "9847dcd174d629cff610f6006e52c2e028cf4a25a476c9bda1e2be8db9c1b6c0"
                    and assets.keys() == prior.keys())
        for name, item in assets.items():
            require(item["state"] == "uploaded" and (
                (item["id"], item["digest"]) == prior[name]
                or (body in (pending, notes) and (item["size"], item["digest"]) == expected[name])))
        return body, assets

    def update(body):
        flags = ["-F", "draft=false", "-F", "prerelease=true", "-f", "make_latest=false"] if body == notes else []
        return api("releases/492245438", "-X", "PATCH", "-f", "tag_name=" + tag,
                   *flags, "-f", "body=" + body)

    if release is None:
        # GitHub detached this draft on the initial notes update after retagging.
        # Only restore its association before any attachment has been replaced.
        draft = api("releases/492245438")
        require(draft["tag_name"] == "untagged-fa5989cdc9529481e4e8"
                and draft["body"].replace("\r", "").strip() == pending)
        _, assets = inspect(draft | {"tag_name": tag})
        require({n: (a["id"], a["digest"]) for n, a in assets.items()} == prior)
        check_tag(tag, sha)
        require(inspect(update(pending))[0] == pending)
        release = lookup(tag)
    body, _ = inspect(release)
    if body == notes:
        return
    check_tag(tag, sha)
    if body != pending:
        require(inspect(update(pending))[0] == pending)
    for name in sorted(expected):
        check_tag(tag, sha)
        body, assets = inspect(lookup(tag))
        require(body == pending)
        if name in assets:
            if (assets[name]["size"], assets[name]["digest"]) == expected[name]:
                continue
            identifier = prior[name][0]
            gh("api", "-X", "DELETE", f"repos/{REPO}/releases/assets/{identifier}")
        gh("release", "upload", tag, directory / name, "--repo", REPO)
        print("Uploaded", name, expected[name][1])
    check_tag(tag, sha)
    current = lookup(tag)
    require(inspect(current)[0] == pending)
    verify(current, tag, expected, draft=True)
    check_tag(tag, sha)
    require(inspect(update(notes))[0] == notes)
    require(inspect(lookup(tag))[0] == notes)


def publish(tag, sha, run_id, expected, directory):
    check_tag(tag, sha)
    release = lookup(tag)
    if tag == "v0.1.0-rc.1":
        refresh_rc1(release, tag, sha, run_id, expected, directory)
    elif release is None:
        notes = (f"Controlled test build from {sha}. "
                 f"[Four-platform build](https://github.com/{REPO}/actions/runs/{run_id}). "
                 "Use only after the [website](https://yiwocode.com/releases/) lists this version "
                 "and the coordinator independently confirms the signed inventory and installer. "
                 "No stable promotion or production qualification.")
        gh("release", "create", tag, *[directory / n for n in sorted(expected)],
           "--repo", REPO, "--verify-tag", "--draft", "--prerelease", "--title", f"YiwoCode {tag[1:]}",
           "--notes", notes)
        verify(lookup(tag), tag, expected, draft=True)
        check_tag(tag, sha)
        gh("release", "edit", tag, "--repo", REPO, "--draft=false", "--prerelease", "--latest=false")
        verify(lookup(tag), tag, expected, draft=False)
    else:
        verify(release, tag, expected, draft=False)
        print("All four published archives already match")
        return
    print("Verified prerelease", tag, sha, run_id)


if __name__ == "__main__":
    require(os.environ["GITHUB_REPOSITORY"] == REPO and os.environ["GITHUB_REF"] == "refs/heads/main"
            and os.environ["GITHUB_EVENT_NAME"] in ("workflow_run", "workflow_dispatch"))
    Path("build").mkdir(exist_ok=True)
    with tempfile.TemporaryDirectory(dir="build") as temp:
        run = int(os.environ["PACKAGE_RUN"])
        version, commit, files = collect(run, Path(temp))
        publish(version, commit, run, files, Path(temp))
