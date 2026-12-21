"""Release jobs for .github/workflows/release.yml. Only the publish job writes to GitHub."""

import hashlib
import json
import os
from pathlib import Path
import re
import subprocess
import sys
import tempfile
import tomllib

PLATFORMS = ("macos-arm64", "linux-x86_64")
ARCHIVES = [f"onto-{platform}.tar.gz" for platform in PLATFORMS]


def gh(*args):
    return subprocess.check_output(["gh", *args], text=True)


def api(path):
    return json.loads(gh("api", f"repos/{os.environ['GITHUB_REPOSITORY']}/{path}"))


def version(tag):
    if not re.fullmatch(r"v[0-9]+\.[0-9]+\.[0-9]+", tag):
        raise ValueError(f"Expected a stable version tag, got {tag!r}")
    return tuple(map(int, tag[1:].split(".")))


def lookup(sha):
    runs = api(f"actions/workflows/ci.yml/runs?branch=main&event=push&head_sha={sha}")["workflow_runs"]
    for run in runs:
        if (run["head_branch"], run["event"], run["head_sha"]) != ("main", "push", sha):
            continue
        run_id = str(run["id"])
        if run["status"] != "completed":
            subprocess.run(["gh", "run", "watch", run_id, "--interval", "30", "--compact"], check=True)
            run = api(f"actions/runs/{run_id}")
        if run["conclusion"] != "success":
            raise RuntimeError(f"Main CI run {run_id} ended with {run['conclusion']}. Resolve it before retrying Release.")
        artifacts = api(f"actions/runs/{run_id}/artifacts")["artifacts"]
        available = {a["name"] for a in artifacts if not a["expired"]}
        if all(f"onto-{p}" in available for p in PLATFORMS):
            return run_id
    return ""


def digest(path):
    with path.open("rb") as f:
        return hashlib.file_digest(f, "sha256").hexdigest()


def verify(directory):
    files = {}
    for name in ARCHIVES:
        archive = directory / name
        checksum = directory / (name + ".sha256")
        value = digest(archive)
        if checksum.read_text().split() != [value, name]:
            raise ValueError(f"Bad checksum for {name}")
        files[name] = "sha256:" + value
        files[checksum.name] = "sha256:" + digest(checksum)
    return files


def published(tag):
    return json.loads(gh("release", "view", tag, "--json", "tagName,isDraft,assets"))


def publish(tag, run_id, directory):
    for platform in PLATFORMS:
        gh("run", "download", run_id, "--name", f"onto-{platform}", "--dir", str(directory))
    expected = verify(directory)
    # Resume an interrupted draft without overwriting any existing asset.
    if not any(r["tag_name"] == tag for r in api("releases?per_page=100")):
        url = f"https://github.com/{os.environ['GITHUB_REPOSITORY']}/blob/{tag}/README.md"
        gh(
            "release",
            "create",
            tag,
            "--verify-tag",
            "--draft",
            "--title",
            f"Onto {tag}",
            "--generate-notes",
            "--notes",
            f"[Install and upgrade instructions]({url})",
        )
    release = published(tag)
    missing = expected.keys() - {asset["name"] for asset in release["assets"]}
    if missing and release["isDraft"]:
        gh("release", "upload", tag, *[str(directory / name) for name in sorted(missing)])
        release = published(tag)
    if {a["name"]: a["digest"] for a in release["assets"]} != expected:
        raise ValueError("Uploaded release does not match the verified files")
    if release["isDraft"]:
        gh("release", "edit", tag, "--draft=false")
    if published(tag)["isDraft"]:
        raise RuntimeError("Release is still a draft")


def formula(text, tag, release):
    if release["isDraft"] or release["tagName"] != tag:
        raise ValueError("Expected the published release for this tag")
    assets = {a["name"]: a["digest"] for a in release["assets"]}
    for name in ARCHIVES:
        checksum = assets[name]
        if not re.fullmatch(r"sha256:[0-9a-f]{64}", checksum):
            raise ValueError(f"Invalid digest for {name}")
        prefix = "https://github.com/datashaman/onto/releases/download/"
        pattern = rf'url "{re.escape(prefix)}([^/]+)/{re.escape(name)}"\n    sha256 "[0-9a-f]{{64}}"'
        (old,) = re.findall(pattern, text)
        if version(old) > version(tag):
            raise ValueError("Refusing to downgrade the Homebrew tap")
        text = re.sub(pattern, f'url "{prefix}{tag}/{name}"\n    sha256 "{checksum[7:]}"', text)
    return text


if __name__ == "__main__":
    tag = os.environ["GITHUB_REF_NAME"]
    version(tag)
    if tag != "v" + tomllib.loads(Path("Cargo.toml").read_text())["package"]["version"]:
        sys.exit("Tag does not match Cargo.toml")
    match sys.argv[1]:
        case "lookup":
            run = lookup(os.environ["GITHUB_SHA"])
            print(f"Reusing main run {run}" if run else "Building both platforms from the tag")
            with open(os.environ["GITHUB_OUTPUT"], "a") as output:
                print(f"run={run}", file=output)
        case "publish":
            with tempfile.TemporaryDirectory() as tmp:
                publish(tag, os.environ["BUILD_RUN"], Path(tmp))
        case "tap":
            path = Path("tap/Formula/onto.rb")
            path.write_text(formula(path.read_text(), tag, published(tag)))
        case _:
            sys.exit("Expected lookup, publish or tap")
