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


def migrate_rc1(release, tag, sha, expected):
    # One-time, operator-dispatched retirement of the old site dependencies after site verification.
    require(os.environ["GITHUB_EVENT_NAME"] == "workflow_dispatch"
            and tag == "v0.1.0-rc.1" and sha == "252d61c135e8e23450620e7c2a657c8d08cefdcb"
            and release["id"] == 492245438 and not release["immutable"])
    retired = {
        "install-test.py": (919501721, "481859ac0dc15f5b873bedb664c9671afe738f95fdbea2571defe30f821dc82a"),
        "manifest.json": (919501726, "f1e87e350e27e0346d5d110bab63dbd1238773484be5e4339fea65ed9da4c2fe"),
        "manifest.json.sig": (919501722, "3a3b4f333fcf687b545e0c08d45f17e71d2ef26b95f6c615988da8a8d1ac20ee"),
        "test-key.der": (919501719, "6be240ca77606ca43e5393b7db4a0e9a3ce580b4fc2e771a74544b5cbe83f714"),
    }
    archives = [a for a in release["assets"] if a["name"] in expected]
    verify(release | dict(assets=archives), tag, expected, draft=False)
    obsolete = [a for a in release["assets"] if a["name"] not in expected]
    for item in obsolete:
        identifier, checksum = retired[item["name"]]
        require(item["id"] == identifier and item["digest"] == "sha256:" + checksum)
    notes = Path(".github/releases/v0.1.0-rc.1.md").read_text().strip()
    current = release["body"].replace("\r", "").strip()
    if current != notes:
        require(digest(current.encode()) == "459fa44aafc3378c467e9d4a93d5857141b1c9dfd23fc7494cabcc1a5113d78d")
        updated = api("releases/492245438", "-X", "PATCH", "-f", "body=" + notes)
        require(updated["body"].replace("\r", "").strip() == notes)
    for item in obsolete:
        gh("api", "-X", "DELETE", f'repos/{REPO}/releases/assets/{item["id"]}')
        print("Retired", item["name"])
    final = lookup(tag)
    verify(final, tag, expected, draft=False)
    require(final["id"] == release["id"] and final["body"].replace("\r", "").strip() == notes)


def publish(tag, sha, run_id, expected, directory):
    check_tag(tag, sha)
    release = lookup(tag)
    if tag == "v0.1.0-rc.1":
        require(run_id == 50969776923 and release is not None)
        migrate_rc1(release, tag, sha, expected)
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
