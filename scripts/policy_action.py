"""Trusted action entry point. The two Git blobs are the only project input."""

import hashlib
import html
import json
import os
from pathlib import Path
import platform
import re
import subprocess
import sys
import tarfile
import tempfile

URL = "https://github.com/datashaman/onto/releases/download/v1.21.0/onto-linux-x86_64.tar.gz"


def download(directory):
    expected = os.environ["ONTO_SHA256"]
    if not re.fullmatch("[a-f0-9]{64}", expected) or (sys.platform, platform.machine()) != ("linux", "x86_64"):
        raise ValueError
    archive = directory / "release.tar.gz"
    subprocess.run(
        ["curl", "-q", "-fsSL", "--proto", "=https", "--max-time", "120", "-o", archive, URL],
        cwd=directory,
        check=True,
    )
    with archive.open("rb") as f:
        if hashlib.file_digest(f, "sha256").hexdigest() != expected:
            raise ValueError
    binary = directory / "onto"
    with tarfile.open(archive) as tar:
        entry = tar.getmember("onto")
        if not entry.isfile():
            raise ValueError
        binary.write_bytes(tar.extractfile(entry).read())
    binary.chmod(0o700)
    return binary


def blob(commit, path):
    if not re.fullmatch("[0-9a-f]{40}", commit):
        raise ValueError

    def git(*args):
        return subprocess.check_output(
            ["git", "--no-replace-objects", "--literal-pathspecs", *args],
            env={"PATH": os.environ["PATH"], "GIT_NO_LAZY_FETCH": "1"},
            stderr=subprocess.DEVNULL,
        )

    if git("cat-file", "-t", commit) != b"commit\n":
        raise ValueError
    entry = git("ls-tree", "-z", commit, "--", path)
    if not entry.startswith((b"100644 blob ", b"100755 blob ")):
        raise ValueError
    return git("cat-file", "blob", commit + ":" + path)


def compare(binary, directory, summary, outputs):
    project = os.environ["ONTO_PROJECT"]
    base, candidate = os.environ["ONTO_BASE"], os.environ["ONTO_CANDIDATE"]
    if (
        not re.fullmatch(r"[\w./-]+", project, re.ASCII)
        or Path(project).is_absolute()
        or ".." in Path(project).parts
    ):
        raise ValueError
    path = str(Path(project) / "ontology.yaml")
    (directory / "base.yaml").write_bytes(blob(base, path))
    (directory / "ontology.yaml").write_bytes(blob(candidate, path))
    print(
        f"Base {base} → candidate {candidate}\n\nAt candidate checkout run `ONTO_DIR={project} onto diff {base} --check`",
        file=summary,
    )
    run = subprocess.run(
        [binary, "diff", "--from", "base.yaml", "--json", "--check"],
        cwd=directory,
        env={"PATH": os.environ["PATH"]},
        capture_output=True,
        timeout=120,
    )
    if run.returncode not in (0, 1) or not run.stdout:
        raise ValueError
    data = json.loads(run.stdout)
    print("\n**Review required**" if run.returncode else "\n**Comparison complete**", file=summary)
    for key in ("expand", "reduce", "uncertain"):
        count = int(data["summary"][key])
        print(f"{key}={count}", file=outputs)
        print(f"- {key} {count}", file=summary)
    lines = [
        "  ".join(
            str(v)
            for v in (r["severity"], r["purpose"], r["target"], r["kind"], r["before"], r["after"])
            if v is not None
        )
        for r in data["changes"]
    ]
    body = html.escape("\n".join(lines + data["notices"]))
    print("<pre>" + body[:32000] + ("\n… truncated" if len(body) > 32000 else "") + "</pre>", file=summary)
    return run.returncode


def main(install=download):
    with tempfile.TemporaryDirectory() as tmp, open(os.environ["GITHUB_STEP_SUMMARY"], "a") as summary:
        directory = Path(tmp)
        try:
            with open(os.environ["GITHUB_OUTPUT"], "a") as outputs:
                return compare(install(directory), directory, summary, outputs)
        except (OSError, KeyError, ValueError, subprocess.SubprocessError, tarfile.TarError):
            print(
                "Comparison unavailable. Check the pinned release digest, fetch both commits (fetch-depth: 0) and validate both ontology files.",
                file=summary,
            )
            return 2


if __name__ == "__main__":
    sys.exit(main())
