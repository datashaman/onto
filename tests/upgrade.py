"""Rehearse a stopped upgrade with two explicitly supplied binaries and disposable data."""
import argparse
import hashlib
import json
import os
from pathlib import Path
import shutil
import subprocess
import sys
import tempfile

import local
import shared

parser = argparse.ArgumentParser(description=__doc__)
parser.add_argument("baseline", type=Path)
parser.add_argument("candidate", type=Path)
parser.add_argument("--postgres", action="store_true")
args = parser.parse_args()
old, new = args.baseline.resolve(), args.candidate.resolve()
for binary, flags in [(old, ["--baseline"]), (new, [])]:
    with binary.open("rb") as f:
        print(hashlib.file_digest(f, "sha256").hexdigest(), flush=True)
    subprocess.run([sys.executable, "-B", local.ROOT / "tests/release.py", binary, "--contract", *flags], check=True)


def rehearse(project, version, cursor, store):
    def cli(binary, *cmd, code=0):
        result = subprocess.run([binary, *cmd], env=dict(PATH=os.environ["PATH"], **store),
                                cwd=project, text=True, capture_output=True, timeout=30)
        assert result.returncode == code, (cmd, result.stderr)
        return result.stdout

    def state(binary):
        cli(binary, "test")
        values = []
        for key in ("1", "2", "3"):
            for at in ([], ["--at", version]):
                values.append(json.loads(cli(binary, "get", "local", "Listing", key, *at)))
            values.append(json.loads(cli(binary, "history", "Listing", key)))
        for command in (["events"], ["snapshot", "list"]):
            values.append([json.loads(row) for row in cli(binary, *command).splitlines()])
        assert not cli(binary, "events", "--after", cursor)
        return values

    expected = state(old)
    original = json.loads(cli(old, "get", "local", "Listing", "1", "--at", version))
    backup = project.parent / "backup"
    shutil.copytree(project, backup)
    database = store.get("DATABASE_URL")
    dump = project.parent / "backup.dump"
    if database:
        subprocess.run(["pg_dump", "-Fc", "-f", dump, database], check=True)
    for _ in range(2):
        assert state(new) == expected
    cli(new, "act", "local", "CorrectPrice", "1", '{"price":"166000"}', "after upgrade")
    event = json.loads(cli(new, "events", "--after", cursor))
    history = json.loads(cli(new, "history", "Listing", "1"))
    assert len(history) == 4 and history[-1]["after"]["price"] == "166000"
    assert event["cursor"] == event["event_id"] and not cli(new, "events", "--after", event["cursor"])
    current = cli(new, "snapshot", "create").strip()
    assert current != version
    for snapshot, price in ((version, original["price"]), (current, "166000")):
        assert json.loads(cli(new, "get", "local", "Listing", "1", "--at", snapshot))["price"] == price
    project.rename(project.parent / "upgraded")
    shutil.copytree(backup, project)
    if database:
        shared.sql("CREATE DATABASE restored", "postgres")
        store["DATABASE_URL"] = database.replace("/edits?", "/restored?")
        subprocess.run(["pg_restore", "--exit-on-error", "-d", store["DATABASE_URL"], dump], check=True)
    assert state(old) == expected
    print("Snapshot, source decision, cursor and backup recovery passed")


def exercise(**store):
    with tempfile.TemporaryDirectory() as tmp:
        project = Path(tmp) / "project"
        project.mkdir()
        local.exercise(old, project, reconcile=True, upgrade=rehearse, **store)
    command = [sys.executable, "-B", local.ROOT / "tests/identities.py", old, "--upgrade-to", new]
    env = dict(PATH=os.environ["PATH"])
    if store:
        shared.sql("CREATE DATABASE identities", "postgres")
        env["TEST_DATABASE_URL"] = store["DATABASE_URL"].replace("/edits?", "/identities?")
        command.append("--postgres")
    subprocess.run(command, check=True, env=env)


exercise()
if args.postgres:
    with tempfile.TemporaryDirectory() as tmp, shared.fixture(old, tmp):
        shared.sql("CREATE DATABASE edits", "postgres")
        exercise(DATABASE_URL=shared.env["DATABASE_URL"].replace("/log?", "/edits?"))
